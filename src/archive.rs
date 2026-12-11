use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, RwLockReadGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use duckdb::{Connection, params};
use tokio::sync::oneshot;

use crate::{
    catalog_checkpoint::CatalogCheckpoint,
    config::{
        ARCHIVE_BATCH_SIZE, ArchiveConfig, COMPACTION_TARGET_FILE_SIZE, DUCKDB_EXTENSIONS_DIR,
        DUCKLAKE_CATALOG_FILE, MAX_COMPACTION_FILES, UTC_DAY_SECONDS,
    },
    model::{Sequence, UnixSecond},
    reporting::metric_sql,
    spool,
};

pub struct Archive {
    data_dir: PathBuf,
    config: ArchiveConfig,
    root: Mutex<Option<Connection>>,
    retention_commit: RwLock<()>,
}

impl Archive {
    #[cfg(test)]
    pub(crate) fn for_test(root: Option<Connection>) -> Result<Self> {
        Ok(Self {
            data_dir: PathBuf::new(),
            config: ArchiveConfig {
                data_path: url::Url::parse("s3://test/events/")?,
                endpoint: url::Url::parse("http://localhost:9000")?,
                url_style: "path",
                interval: Duration::from_secs(30),
                compaction_interval: None,
                retention_days: 0,
                history_retention_days: 0,
            },
            root: Mutex::new(root),
            retention_commit: RwLock::new(()),
        })
    }

    pub fn connection(&self) -> Result<Connection> {
        let mut root = self
            .root
            .lock()
            .map_err(|_| anyhow::anyhow!("archive connection lock poisoned"))?;
        if root.is_none() {
            *root = Some(connect(&self.data_dir, &self.config)?);
        }
        Ok(root
            .as_ref()
            .context("archive connection is not initialized")?
            .try_clone()?)
    }

    /// Pins report snapshots against retention commits; fails if the lock is poisoned.
    pub fn pin_retention(&self) -> Result<RwLockReadGuard<'_, ()>> {
        self.retention_commit
            .read()
            .map_err(|_| anyhow::anyhow!("retention lock poisoned"))
    }
}

pub fn start(
    data_dir: PathBuf,
    spool_path: PathBuf,
    config: ArchiveConfig,
    process_lock: Arc<File>,
    connection: Connection,
    mut checkpoint: Option<CatalogCheckpoint>,
) -> Result<(Arc<Archive>, Shutdown)> {
    let archive = Arc::new(Archive {
        data_dir,
        config,
        root: Mutex::new(Some(connection)),
        retention_commit: RwLock::new(()),
    });
    let writer = Arc::clone(&archive);
    let maintenance_enabled = archive_maintenance_enabled(&writer.config);
    let (stop, commands) = mpsc::channel::<oneshot::Receiver<()>>();
    let (done, finished) = oneshot::channel();
    thread::Builder::new()
        .name("ducklake-archive".into())
        .spawn(move || {
            let _process_lock = process_lock;
            let mut lake = None;
            let mut last_compaction = Instant::now();
            let mut next_flush =
                Instant::now() + first_drain_delay(&spool_path, writer.config.interval);
            let mut retention = DailyTask::new();
            let mut cleanup = DailyTask::new();
            let spool_drained = 'worker: loop {
                // A long archive interval must not stall either maintenance task.
                let wait = worker_wait(
                    next_flush.saturating_duration_since(Instant::now()),
                    maintenance_enabled,
                );
                match commands.recv_timeout(wait) {
                    Ok(spool_drained) => break spool_drained,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if Instant::now() >= next_flush {
                    next_flush = Instant::now() + writer.config.interval;
                    let result = crate::metrics::operation("archive_drain", || -> Result<()> {
                        let local = spool::open(&spool_path)?;
                        let lake = open_writer(&writer, &mut lake)?;
                        drain_pending(&local, lake, &mut checkpoint)?;
                        Ok(())
                    });
                    if let Err(error) = result {
                        eprintln!("archive will retry: {error:#}");
                        lake = None;
                        next_flush = next_flush.min(Instant::now() + Duration::from_secs(60));
                    }
                }
                // Check between expensive operations so a queued shutdown always
                // takes priority over starting the next maintenance operation.
                macro_rules! check_shutdown {
                    () => {
                        match commands.try_recv() {
                            Ok(spool_drained) => break 'worker spool_drained,
                            Err(mpsc::TryRecvError::Disconnected) => return,
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                    };
                }
                check_shutdown!();
                let utc_day = UnixSecond::now().0.div_euclid(UTC_DAY_SECONDS) * UTC_DAY_SECONDS;
                let cutoff = |days| (days > 0).then(|| utc_day - i64::from(days) * UTC_DAY_SECONDS);
                let rollup_before = cutoff(writer.config.retention_days);
                let discard_before = cutoff(writer.config.history_retention_days);
                // One day per pass bounds catch-up work between drain and shutdown checks.
                if (rollup_before.is_some() || discard_before.is_some()) && retention.due(utc_day) {
                    let result =
                        crate::metrics::operation("archive_retention", || -> Result<bool> {
                            let connection = open_writer(&writer, &mut lake)?;
                            let retained = retain_day(
                                connection,
                                rollup_before,
                                discard_before,
                                &writer.retention_commit,
                            )?;
                            if retained && let Some(checkpoint) = &mut checkpoint {
                                checkpoint.sync(connection, watermark(connection)?)?;
                            }
                            Ok(retained)
                        });
                    match result {
                        Ok(true) => {}
                        Ok(false) => retention.done(utc_day),
                        Err(error) => {
                            eprintln!("archive retention will retry: {error:#}");
                            retention.retry();
                            lake = None;
                        }
                    }
                }
                if maintenance_enabled && cleanup.due(utc_day) {
                    check_shutdown!();
                    match crate::metrics::operation("archive_cleanup", || {
                        clean_retention_files(open_writer(&writer, &mut lake)?, checkpoint.as_mut())
                    }) {
                        Ok(()) => cleanup.done(utc_day),
                        Err(error) => {
                            eprintln!("archive file cleanup will retry: {error:#}");
                            cleanup.retry();
                            lake = None;
                        }
                    }
                }
                if let Some(connection) = &lake
                    && writer
                        .config
                        .compaction_interval
                        .is_some_and(|interval| last_compaction.elapsed() >= interval)
                {
                    check_shutdown!();
                    last_compaction = Instant::now();
                    if let Err(error) =
                        crate::metrics::operation("archive_compact", || -> Result<()> {
                            compact(connection)?;
                            if let Some(checkpoint) = &mut checkpoint {
                                checkpoint.sync(connection, watermark(connection)?)?;
                            }
                            Ok(())
                        })
                    {
                        eprintln!("archive compaction will retry: {error:#}");
                        lake = None;
                    }
                }
            };
            let result = crate::metrics::operation("archive_drain", || -> Result<()> {
                spool_drained
                    .blocking_recv()
                    .context("SQLite spool writer stopped")?;
                let local = spool::open(&spool_path)?;
                let pending: bool =
                    local
                        .query_row("SELECT EXISTS(SELECT 1 FROM pending)", [], |row| row.get(0))?;
                if pending {
                    drain_pending(&local, open_writer(&writer, &mut lake)?, &mut checkpoint)?;
                }
                Ok(())
            });
            drop(lake);
            let _ = done.send(result);
        })?;
    Ok((archive, Shutdown { stop, finished }))
}

fn first_drain_delay(spool_path: &std::path::Path, interval: Duration) -> Duration {
    if spool::has_pending_capacity(spool_path).unwrap_or(false) {
        interval
    } else {
        Duration::ZERO
    }
}

fn worker_wait(until_flush: Duration, maintenance_enabled: bool) -> Duration {
    if maintenance_enabled {
        until_flush.min(Duration::from_secs(60))
    } else {
        until_flush
    }
}

struct DailyTask {
    completed: Option<i64>,
    next_attempt: Instant,
}

impl DailyTask {
    fn new() -> Self {
        Self {
            completed: None,
            next_attempt: Instant::now(),
        }
    }

    fn due(&self, day: i64) -> bool {
        self.completed.is_none_or(|last| day > last) && Instant::now() >= self.next_attempt
    }

    fn done(&mut self, day: i64) {
        self.completed = Some(day);
    }

    fn retry(&mut self) {
        self.next_attempt = Instant::now() + Duration::from_secs(900);
    }
}

fn archive_maintenance_enabled(config: &ArchiveConfig) -> bool {
    config.retention_days > 0
        || config.history_retention_days > 0
        || config.compaction_interval.is_some()
}

pub struct Shutdown {
    stop: mpsc::Sender<oneshot::Receiver<()>>,
    finished: oneshot::Receiver<Result<()>>,
}

impl Shutdown {
    pub async fn flush(self, spool_drained: oneshot::Receiver<()>) -> Result<()> {
        self.stop
            .send(spool_drained)
            .context("archive worker stopped")?;
        self.finished
            .await
            .context("archive worker stopped during flush")?
    }
}

fn open_writer<'a>(
    archive: &Archive,
    lake: &'a mut Option<Connection>,
) -> Result<&'a mut Connection> {
    if lake.is_none() {
        *lake = Some(archive.connection()?);
    }
    lake.as_mut().context("archive writer is not initialized")
}

fn drain_pending(
    local: &rusqlite::Connection,
    lake: &mut Connection,
    checkpoint: &mut Option<CatalogCheckpoint>,
) -> Result<()> {
    // Finish publishing a previously committed batch before discarding its retry copy.
    let archived = watermark(lake)?;
    if let Some(checkpoint) = checkpoint.as_mut() {
        checkpoint.sync(lake, archived)?;
    }
    spool::reclaim(local, archived)?;
    // Only chase rows visible at the beginning of this pass. Otherwise a
    // perpetually full spool can starve retention and compaction. The final
    // pass runs after the SQLite writer has stopped, so it drains everything.
    let through = spool::accepted_sequence(local)?;
    let mut cursor = archived;
    while cursor < through {
        let events = spool::batch(local, ARCHIVE_BATCH_SIZE, through)?;
        let Some(&(last, _)) = events.last() else {
            break;
        };
        crate::metrics::operation("archive_flush", || {
            flush_batch(local, lake, &events, last, checkpoint.as_mut())
        })?;
        cursor = last;
    }
    if let Some(checkpoint) = checkpoint {
        checkpoint.journal.clean(cursor);
    }
    Ok(())
}

pub fn watermark(connection: &Connection) -> duckdb::Result<Sequence> {
    connection.query_row(
        "SELECT coalesce(max(last_seq), 0) FROM archive.ingest_commits",
        [],
        |row| Ok(Sequence(row.get(0)?)),
    )
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Retention {
    pub before: i64,
    pub revision: i64,
}

pub fn retention(connection: &Connection) -> duckdb::Result<Retention> {
    connection.query_row(
        "SELECT coalesce(max(rolled_up_before), 0), coalesce(max(revision), 0)
         FROM archive.retention_state",
        [],
        |row| {
            Ok(Retention {
                before: row.get(0)?,
                revision: row.get(1)?,
            })
        },
    )
}

pub fn connect(data_dir: &std::path::Path, config: &ArchiveConfig) -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    let extension_dir = data_dir.join(DUCKDB_EXTENSIONS_DIR);
    std::fs::create_dir_all(&extension_dir)?;
    let extension_dir = sql_string(
        extension_dir
            .to_str()
            .context("extension path must be UTF-8")?,
    );
    let catalog_path = data_dir.join(DUCKLAKE_CATALOG_FILE);
    let catalog_path = sql_string(&format!(
        "ducklake:{}",
        catalog_path
            .to_str()
            .context("catalog path must be UTF-8")?
    ));
    let data_path = sql_string(config.data_path.as_str());
    let endpoint =
        sql_string(&config.endpoint[url::Position::BeforeHost..url::Position::AfterPort]);
    let ssl = config.endpoint.scheme() == "https";
    let url_style = sql_string(config.url_style);
    // Report and archive connections share this DuckDB instance. Leave room for
    // allocations outside its buffer manager and for the rest of the process.
    let spill_dir = data_dir.join("duckdb-temp");
    let spill_dir = sql_string(spill_dir.to_str().context("spill path must be UTF-8")?);
    db.execute_batch(&format!(
        "SET memory_limit = '768 MiB';
         SET threads = 2;
         SET temp_directory = {spill_dir};
         SET max_temp_directory_size = '4 GiB';
         SET extension_directory = {extension_dir};
         INSTALL httpfs;
         LOAD httpfs;
         INSTALL aws;
         LOAD aws;
         INSTALL ducklake;
         LOAD ducklake;
         CREATE SECRET bucketstream_s3 (
             TYPE s3, PROVIDER credential_chain, REFRESH auto,
             ENDPOINT {endpoint}, URL_STYLE {url_style}, USE_SSL {ssl}
         );
         ATTACH {catalog_path} AS archive (DATA_PATH {data_path});
         CREATE TABLE IF NOT EXISTS archive.events (
             seq BIGINT NOT NULL, event_id UUID NOT NULL, site VARCHAR NOT NULL,
             host VARCHAR NOT NULL, name VARCHAR NOT NULL, path VARCHAR NOT NULL,
             received_second BIGINT NOT NULL, details VARCHAR, visitor_id UUID
         ) WITH (data_inlining_row_limit = 0);
         ALTER TABLE archive.events ADD COLUMN IF NOT EXISTS details VARCHAR;
         ALTER TABLE archive.events ADD COLUMN IF NOT EXISTS visitor_id UUID;
         CREATE TABLE IF NOT EXISTS archive.ingest_commits (
             last_seq BIGINT NOT NULL
         ) WITH (data_inlining_row_limit = 10);
         CREATE TABLE stage (
             seq BIGINT, event_id VARCHAR, site VARCHAR, host VARCHAR, name VARCHAR,
             path VARCHAR, received_second BIGINT, details VARCHAR
         );"
    ))
    .context("initialize the DuckLake archive")?;
    db.execute_batch(include_str!("sql/schema/event_columns.sql"))
        .context("initialize typed event columns")?;
    db.execute_batch(include_str!("sql/schema/retention_schema.sql"))
        .context("initialize archive retention tables")?;
    db.execute_batch(include_str!("sql/schema/recent_summary_schema.sql"))
        .context("initialize recent daily archive summaries")?;
    db.execute_batch(include_str!("sql/schema/recent_breakdown_schema.sql"))
        .context("initialize recent breakdown summaries")?;
    let compression_configured: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM archive.options()
         WHERE option_name = 'parquet_compression' AND
               (scope = 'GLOBAL' OR scope_entry IN ('main', 'main.recent_session_metrics')))",
        [],
        |row| row.get(0),
    )?;
    if !compression_configured {
        db.execute_batch(
            "CALL archive.set_option('parquet_compression', 'zstd', table_name => 'recent_session_metrics');",
        )
        .context("configure session-summary compression")?;
    }
    db.execute_batch(include_str!("sql/schema/recent_page_prefix_schema.sql"))
        .context("initialize daily page prefixes")?;
    db.execute_batch(include_str!("sql/schema/recent_report_scope_schema.sql"))
        .context("initialize daily report counts")?;
    db.execute_batch(include_str!(
        "sql/schema/recent_prefix_shortlist_schema.sql"
    ))
    .context("initialize daily page prefix shortlist")?;
    reconcile_summary_coverage(&mut db).context("verify archive summary coverage")?;
    Ok(db)
}

fn reconcile_summary_coverage(lake: &mut Connection) -> Result<()> {
    let tx = lake.transaction()?;
    let summarized_through: Option<i64> = tx.query_row(
        "SELECT max(last_seq) FROM archive.recent_summary_progress",
        [],
        |row| row.get(0),
    )?;
    let archived = watermark(&tx)?.0;
    let visitors_through: Option<i64> = tx.query_row(
        "SELECT max(last_seq) FROM archive.recent_visitor_progress",
        [],
        |row| row.get(0),
    )?;
    if summarized_through != Some(archived) {
        // An older writer may have committed raw events without updating summaries.
        // Discard derived fragments so reports use the raw archive until new batches arrive.
        tx.execute_batch(
            "DELETE FROM archive.recent_daily_state;
             DELETE FROM archive.recent_breakdown_state;
             DELETE FROM archive.recent_session_state;
             DELETE FROM archive.recent_daily_counts;
             DELETE FROM archive.recent_daily_breakdowns;
             DELETE FROM archive.recent_session_metrics;
             DELETE FROM archive.recent_session_pages;
             DELETE FROM archive.recent_summary_progress;",
        )?;
    }
    if summarized_through != Some(archived) || visitors_through != Some(archived) {
        // Older writers can advance the shared summary progress without writing visitor rows.
        tx.execute_batch(
            "DELETE FROM archive.recent_visitor_state;
             DELETE FROM archive.recent_daily_visitors;
             DELETE FROM archive.recent_visitor_progress;",
        )?;
    }
    let prefixes_through: Option<i64> = tx.query_row(
        "SELECT max(last_seq) FROM archive.recent_page_prefix_progress",
        [],
        |row| row.get(0),
    )?;
    if prefixes_through != Some(archived) {
        tx.execute_batch(
            "DELETE FROM archive.recent_daily_page_prefixes;
             DELETE FROM archive.recent_page_prefix_progress;",
        )?;
    }
    let report_counts_through: Option<i64> = tx.query_row(
        "SELECT max(last_seq) FROM archive.recent_report_scope_progress",
        [],
        |row| row.get(0),
    )?;
    if report_counts_through != Some(archived) {
        tx.execute_batch(
            "DELETE FROM archive.recent_daily_report_counts;
             DELETE FROM archive.recent_report_scope_progress;",
        )?;
    }
    let shortlist_through: Option<i64> = tx.query_row(
        "SELECT max(last_seq) FROM archive.recent_prefix_shortlist_progress",
        [],
        |row| row.get(0),
    )?;
    if shortlist_through != Some(archived) {
        tx.execute_batch(
            "DELETE FROM archive.recent_daily_prefix_shortlist;
             DELETE FROM archive.recent_prefix_shortlist_progress;",
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn flush_batch(
    local: &rusqlite::Connection,
    lake: &mut Connection,
    events: &[(Sequence, crate::model::Event)],
    last: Sequence,
    checkpoint: Option<&mut CatalogCheckpoint>,
) -> Result<()> {
    lake.execute("DELETE FROM stage", [])?;
    {
        let mut appender = lake.appender("stage")?;
        for (seq, event) in events {
            appender.append_row(params![
                seq.0,
                event.id.0.to_string(),
                event.site.as_str(),
                event.host.as_str(),
                event.name.as_str(),
                event.path,
                event.received.0,
                event.details
            ])?;
        }
        appender.flush()?;
    }

    let tx = lake.transaction()?;
    // Only canonicalize losslessly. Historical strings retain their original distinct identity.
    let count = tx.execute(include_str!("sql/ingest/archive_events.sql"), [])?;
    ensure!(
        count == events.len(),
        "archive wrote {count} of {} events",
        events.len()
    );
    tx.execute(
        "INSERT INTO archive.recent_daily_state
         SELECT min(seq) FROM stage HAVING NOT EXISTS (SELECT 1 FROM archive.recent_daily_state)",
        [],
    )?;
    tx.execute(
        &metric_sql(include_str!("sql/summaries/recent_summary.sql")),
        [last.0],
    )?;
    tx.execute(
        "INSERT INTO archive.recent_breakdown_state
         SELECT min(seq) FROM stage HAVING NOT EXISTS (SELECT 1 FROM archive.recent_breakdown_state)",
        [],
    )?;
    tx.execute(
        &crate::reporting::sql::summary_counts(
            include_str!("sql/summaries/recent_breakdown_events.sql"),
            include_str!("sql/summaries/recent_breakdown_counts.sql"),
        ),
        [last.0],
    )?;
    tx.execute(
        "INSERT INTO archive.recent_session_state
         SELECT min(seq) FROM stage HAVING NOT EXISTS (SELECT 1 FROM archive.recent_session_state)",
        [],
    )?;
    tx.execute(
        &metric_sql(include_str!("sql/summaries/recent_session_metrics.sql")),
        [last.0],
    )?;
    tx.execute(
        "INSERT INTO archive.recent_visitor_state
         SELECT min(seq) FROM stage HAVING NOT EXISTS (SELECT 1 FROM archive.recent_visitor_state)",
        [],
    )?;
    tx.execute(
        include_str!("sql/summaries/recent_daily_visitors.sql"),
        [last.0],
    )?;
    tx.execute("DELETE FROM archive.recent_visitor_progress", [])?;
    tx.execute(
        "INSERT INTO archive.recent_visitor_progress VALUES (?)",
        [last.0],
    )?;
    tx.execute(
        &metric_sql(include_str!("sql/summaries/recent_session_pages.sql")),
        [last.0],
    )?;
    tx.execute("DELETE FROM archive.recent_summary_progress", [])?;
    tx.execute(
        "INSERT INTO archive.recent_summary_progress VALUES (?)",
        [last.0],
    )?;
    tx.execute_batch(
        "CREATE OR REPLACE TEMP VIEW page_prefix_events AS
         SELECT seq, site, host, received_second // 86400 * 86400 AS day, path, name,
                json_extract_string(details, '$.visitor_id') AS visitor,
                json_extract_string(details, '$.session_id') AS session_id
         FROM stage;",
    )?;
    tx.execute(
        &metric_sql(concat!(
            "CREATE TEMP TABLE page_prefix_batch AS ",
            include_str!("sql/summaries/recent_page_prefixes.sql")
        )),
        [last.0],
    )?;
    tx.execute_batch(include_str!("sql/summaries/store_page_prefixes.sql"))?;
    tx.execute_batch(include_str!("sql/summaries/recent_prefix_shortlist.sql"))?;
    tx.execute_batch("DROP TABLE page_prefix_batch;")?;
    tx.execute(
        "UPDATE archive.recent_prefix_shortlist_progress SET last_seq = ?",
        [last.0],
    )?;
    tx.execute(
        "INSERT INTO archive.recent_prefix_shortlist_progress
         SELECT min(seq), ? FROM stage
         HAVING NOT EXISTS (SELECT 1 FROM archive.recent_prefix_shortlist_progress)",
        [last.0],
    )?;
    tx.execute(
        "UPDATE archive.recent_page_prefix_progress SET last_seq = ?",
        [last.0],
    )?;
    tx.execute(
        "INSERT INTO archive.recent_page_prefix_progress
         SELECT min(seq), ? FROM stage
         HAVING NOT EXISTS (SELECT 1 FROM archive.recent_page_prefix_progress)",
        [last.0],
    )?;
    tx.execute_batch(
        "CREATE OR REPLACE TEMP VIEW report_scope_events AS
         SELECT seq, site, host, received_second // 86400 * 86400 AS day, name,
                true AS has_details,
                json_extract_string(details, '$.referrer_host_recorded') = 'true' AS referrer_recorded
         FROM stage;",
    )?;
    tx.execute(
        include_str!("sql/summaries/recent_report_scope.sql"),
        [last.0],
    )?;
    tx.execute(
        "UPDATE archive.recent_report_scope_progress SET last_seq = ?",
        [last.0],
    )?;
    tx.execute(
        "INSERT INTO archive.recent_report_scope_progress
         SELECT min(seq), ? FROM stage
         HAVING NOT EXISTS (SELECT 1 FROM archive.recent_report_scope_progress)",
        [last.0],
    )?;
    tx.execute("INSERT INTO archive.ingest_commits VALUES (?)", [last.0])?;
    tx.commit()?;

    if let Some(checkpoint) = checkpoint {
        checkpoint.sync(lake, last)?;
    }
    if let Some(metrics) = crate::metrics::get() {
        metrics.archived_events.inc_by(count as u64);
        metrics.archive_last_success.set(UnixSecond::now().0);
    }
    spool::reclaim(local, last)?;
    println!("archived {count} events through sequence {}", last.0);
    Ok(())
}

fn compact(lake: &Connection) -> Result<()> {
    let started = Instant::now();
    lake.execute_batch(&format!(
        "SET ducklake_target_file_size = {}",
        sql_string(COMPACTION_TARGET_FILE_SIZE),
    ))?;
    let result = [
        "events",
        "recent_daily_counts",
        "recent_daily_breakdowns",
        "recent_session_pages",
        "recent_session_metrics",
        "recent_daily_visitors",
        "recent_daily_page_prefixes",
        "recent_daily_report_counts",
        "recent_daily_prefix_shortlist",
    ]
    .into_iter()
    .try_for_each(|table| {
        let (processed, created): (i64, i64) = lake
            .query_row(
                &format!(
                    "SELECT coalesce(sum(files_processed), 0)::BIGINT,
                        coalesce(sum(files_created), 0)::BIGINT
                 FROM ducklake_merge_adjacent_files('archive', '{table}',
                     max_compacted_files => {MAX_COMPACTION_FILES})"
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .with_context(|| format!("compact archived {table} files"))?;
        if processed > 0 {
            println!(
                "compacted {processed} {table} files into {created} in {:.2}s",
                started.elapsed().as_secs_f64()
            );
        }
        Ok::<_, anyhow::Error>(())
    });
    let reset = lake.execute_batch("RESET ducklake_target_file_size");
    result?;
    reset?;
    Ok(())
}

fn retain_day(
    lake: &mut Connection,
    rollup_before: Option<i64>,
    discard_before: Option<i64>,
    commit_lock: &RwLock<()>,
) -> Result<bool> {
    let Some(raw_cutoff) = rollup_before.max(discard_before) else {
        return Ok(false);
    };
    let oldest: Option<i64> = lake.query_row(
        "SELECT min(oldest) FROM (
             SELECT min(received_second) AS oldest FROM archive.events WHERE received_second < $1
             UNION ALL
             SELECT min(day) FROM archive.daily_counts WHERE day < $2
             UNION ALL
             SELECT min(day) FROM archive.daily_visits WHERE day < $2
         )",
        params![raw_cutoff, discard_before],
        |row| row.get(0),
    )?;
    let Some(oldest) = oldest else {
        return Ok(false);
    };
    let day = oldest.div_euclid(UTC_DAY_SECONDS) * UTC_DAY_SECONDS;
    let end = day + UTC_DAY_SECONDS;
    let tx = lake.transaction()?;
    let previous = retention(&tx)?;
    let discard = discard_before.is_some_and(|cutoff| day < cutoff);
    let rolled_up_before = if discard {
        tx.execute("DELETE FROM archive.daily_counts WHERE day = ?", [day])?;
        tx.execute("DELETE FROM archive.daily_visits WHERE day = ?", [day])?;
        previous.before
    } else {
        tx.execute(
            &crate::reporting::sql::summary_counts(
                include_str!("sql/retention/retention_events.sql"),
                include_str!("sql/retention/retention_counts.sql"),
            ),
            params![day, end],
        )
        .context("write daily archive counts")?;
        tx.execute(
            "INSERT INTO archive.daily_visits
             SELECT $1, site, host, count(*),
                    count(DISTINCT coalesce(visitor_id::VARCHAR, legacy_visitor_id, json_extract_string(details, '$.visitor_id'))),
                    count(DISTINCT CASE WHEN typed_event THEN coalesce(session_id::VARCHAR, legacy_session_id)
                                    ELSE json_extract_string(details, '$.session_id') END)
             FROM archive.events
             WHERE received_second >= $1 AND received_second < $2
             GROUP BY site, host",
            params![day, end],
        )
        .context("write daily visitor and session counts")?;
        previous.before.max(end)
    };
    let purged = tx
        .execute(
            "DELETE FROM archive.events WHERE received_second >= ? AND received_second < ?",
            [day, end],
        )
        .context("delete rolled-up archive events")?;
    tx.execute(
        "DELETE FROM archive.recent_daily_counts WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_daily_breakdowns WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_session_pages WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_session_metrics WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_daily_visitors WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_daily_page_prefixes WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_daily_report_counts WHERE day = ?",
        [day],
    )?;
    tx.execute(
        "DELETE FROM archive.recent_daily_prefix_shortlist WHERE day = ?",
        [day],
    )?;
    tx.execute("DELETE FROM archive.retention_state", [])?;
    tx.execute(
        "INSERT INTO archive.retention_state VALUES (?, ?)",
        [rolled_up_before, previous.revision + 1],
    )?;
    {
        // A report must pin both its SQLite and DuckLake snapshots on the
        // same side of this commit. Rollups no longer have individual seqs.
        let _commit = commit_lock
            .write()
            .map_err(|_| anyhow::anyhow!("retention lock poisoned"))?;
        tx.commit().context("commit archive retention")?;
    }
    if discard {
        println!("discarded {purged} archived raw events and daily summaries for UTC day {day}");
    } else {
        println!("rolled up {purged} archived events for UTC day {day}");
    }
    Ok(true)
}

fn clean_retention_files(
    lake: &Connection,
    checkpoint: Option<&mut CatalogCheckpoint>,
) -> Result<()> {
    lake.execute_batch(
        "CALL ducklake_rewrite_data_files('archive', 'events',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'daily_counts',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'daily_visits',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_daily_counts',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_daily_breakdowns',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_session_pages',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_session_metrics',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_daily_visitors',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_daily_page_prefixes',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_daily_report_counts',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_rewrite_data_files('archive', 'recent_daily_prefix_shortlist',
             delete_threshold => 0, max_compacted_files => 4);
         CALL ducklake_expire_snapshots('archive', older_than => now() - INTERVAL '7 days');",
    )
    .context("rewrite DuckLake files and expire snapshots")?;
    if let Some(checkpoint) = checkpoint {
        // The checkpoint must stop referencing obsolete files before they can be deleted.
        checkpoint.sync_before_cleanup(lake, watermark(lake)?)?;
    }
    lake.execute_batch(
        "CALL ducklake_cleanup_old_files('archive', older_than => now() - INTERVAL '2 days');",
    )
    .context("reclaim expired DuckLake files")?;
    println!("completed DuckLake file cleanup");
    Ok(())
}

fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn full_restored_spool_is_reclaimed_before_a_long_first_interval() -> Result<()> {
        let path = std::env::temp_dir().join(format!("startup-{}.sqlite", uuid::Uuid::new_v4()));
        let db = spool::open(&path)?;
        db.execute_batch("CREATE TABLE pending (seq INTEGER PRIMARY KEY AUTOINCREMENT)")?;
        let limit = crate::config::MAX_PENDING_EVENTS;
        db.execute(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?1)
             INSERT INTO pending SELECT n FROM seq",
            [limit],
        )?;
        assert!(!spool::has_pending_capacity(&path)?);
        // Simulate a crash after archival but before SQLite reclamation.
        let lake = Connection::open_in_memory()?;
        lake.execute_batch(
            "CREATE SCHEMA archive; CREATE TABLE archive.ingest_commits (last_seq BIGINT)",
        )?;
        lake.execute("INSERT INTO archive.ingest_commits VALUES (?)", [limit])?;
        let mut config = Archive::for_test(None)?.config;
        config.interval = Duration::from_secs(3600);
        let (_archive, shutdown) = start(
            PathBuf::new(),
            path.clone(),
            config,
            Arc::new(File::open(&path)?),
            lake,
            None,
        )?;
        let (done, drained) = oneshot::channel();
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            while !spool::has_pending_capacity(&path).unwrap_or(false) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        done.send(()).unwrap();
        shutdown.flush(drained).await?;
        drop(db);
        std::fs::remove_file(path)?;
        result?;
        Ok(())
    }

    #[test]
    fn daily_cleanup_continues_while_retention_catches_up() {
        let mut retention = DailyTask::new();
        let mut cleanup = DailyTask::new();
        let mut backlog = 5;
        let mut cleanups = 0;
        let interval = Duration::from_secs(86_400);
        for day in 1..=3 {
            backlog += 1;
            for _ in 0..interval.as_secs() / worker_wait(interval, true).as_secs() {
                if retention.due(day) {
                    if backlog == 0 {
                        retention.done(day);
                    } else {
                        backlog -= 1;
                    }
                }
                if cleanup.due(day) {
                    cleanups += 1;
                    cleanup.done(day);
                }
            }
            assert_eq!(backlog, 0);
            assert_eq!(cleanups, day);
        }
        assert_eq!(worker_wait(interval, false), interval);
    }

    #[test]
    fn compaction_alone_schedules_cleanup_for_a_local_catalog() -> Result<()> {
        let mut archive = Archive::for_test(None)?;
        assert!(!archive_maintenance_enabled(&archive.config));

        archive.config.compaction_interval = Some(Duration::from_secs(900));
        assert!(archive_maintenance_enabled(&archive.config));

        archive.config.compaction_interval = None;
        archive.config.history_retention_days = 7;
        assert!(archive_maintenance_enabled(&archive.config));
        Ok(())
    }

    #[test]
    fn poisoned_archive_locks_return_errors() -> Result<()> {
        let archive = Archive::for_test(None)?;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _root = archive.root.lock().unwrap();
            let _retention = archive.retention_commit.write().unwrap();
            panic!("simulate a panic while archive state is locked");
        }));
        assert!(archive.connection().is_err());
        assert!(archive.pin_retention().is_err());
        Ok(())
    }

    #[test]
    fn archive_batch_commits_daily_counts_and_watermark_together() -> Result<()> {
        let local = rusqlite::Connection::open_in_memory()?;
        local.execute_batch(
            "CREATE TABLE pending (seq BIGINT); INSERT INTO pending VALUES (1), (2);",
        )?;
        let mut lake = Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, event_id UUID, site VARCHAR, host VARCHAR,
                 name VARCHAR, path VARCHAR, received_second BIGINT, details VARCHAR, visitor_id UUID);
             CREATE TABLE archive.ingest_commits (last_seq BIGINT);
             CREATE TABLE stage (seq BIGINT, event_id VARCHAR, site VARCHAR, host VARCHAR,
                 name VARCHAR, path VARCHAR, received_second BIGINT, details VARCHAR);",
        )?;
        lake.execute_batch(include_str!("sql/schema/event_columns.sql"))?;
        let event = |name: &str| -> Result<_> {
            Ok(crate::model::Event {
                id: crate::model::EventId(uuid::Uuid::nil()),
                site: "one".to_owned().try_into()?,
                host: "a.test".to_owned().try_into()?,
                name: name.to_owned().try_into()?,
                path: "/".to_owned(),
                received: UnixSecond(1),
                details: Some(
                    serde_json::json!({
                        "session_id": if name == "pageview" { serde_json::json!(u64::MAX) } else { serde_json::json!("session-1") },
                        "visitor_id": if name == "pageview" {
                            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
                        } else {
                            "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"
                        }
                    })
                    .to_string(),
                ),
            })
        };
        let count = |lake: &Connection, sql: &str| -> duckdb::Result<i64> {
            lake.query_row(sql, [], |row| row.get(0))
        };
        let batch = [
            (Sequence(1), event("pageview")?),
            (Sequence(2), event("signup")?),
        ];
        assert!(flush_batch(&local, &mut lake, &batch, Sequence(2), None).is_err());
        assert_eq!(watermark(&lake)?, Sequence(0));
        assert_eq!(count(&lake, "SELECT count(*) FROM archive.events")?, 0);
        lake.execute_batch(
            &include_str!("sql/schema/recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            &concat!(
                include_str!("sql/schema/recent_breakdown_schema.sql"),
                include_str!("sql/schema/recent_page_prefix_schema.sql"),
                include_str!("sql/schema/recent_report_scope_schema.sql"),
                include_str!("sql/schema/recent_prefix_shortlist_schema.sql")
            )
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        flush_batch(&local, &mut lake, &batch, Sequence(2), None)?;
        assert_eq!(
            count(
                &lake,
                "SELECT count(*) FROM archive.events WHERE visitor_id = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee' AND details IS NULL"
            )?,
            1
        );
        assert_eq!(
            count(
                &lake,
                "SELECT count(DISTINCT coalesce(visitor_id::VARCHAR, legacy_visitor_id, json_extract_string(details, '$.visitor_id'))) FROM archive.events"
            )?,
            2
        );
        assert_eq!(
            count(
                &lake,
                "SELECT count(*) FROM archive.events WHERE session_id = 18446744073709551615::UBIGINT AND legacy_session_id IS NULL"
            )?,
            1
        );
        assert_eq!(
            count(
                &lake,
                "SELECT count(*) FROM archive.events WHERE session_id IS NULL AND legacy_session_id = 'session-1'"
            )?,
            1
        );
        assert_eq!(watermark(&lake)?, Sequence(2));
        assert_eq!(
            count(
                &lake,
                "SELECT pageviews FROM archive.recent_daily_prefix_shortlist WHERE prefix = '/'"
            )?,
            1
        );
        assert_eq!(
            count(
                &lake,
                "SELECT last_seq FROM archive.recent_prefix_shortlist_progress"
            )?,
            2
        );
        assert_eq!(
            count(
                &lake,
                "SELECT sum(total)::BIGINT FROM archive.recent_daily_report_counts"
            )?,
            2
        );
        assert_eq!(
            count(
                &lake,
                "SELECT last_seq FROM archive.recent_report_scope_progress"
            )?,
            2
        );
        assert_eq!(
            count(
                &lake,
                "SELECT pageviews FROM archive.recent_daily_page_prefixes"
            )?,
            1
        );
        assert_eq!(
            count(
                &lake,
                "SELECT last_seq FROM archive.recent_page_prefix_progress"
            )?,
            2
        );
        assert_eq!(
            count(&lake, "SELECT first_seq FROM archive.recent_daily_state")?,
            1
        );
        assert_eq!(
            count(&lake, "SELECT events FROM archive.recent_daily_counts")?,
            2
        );
        assert_eq!(
            count(&lake, "SELECT pageviews FROM archive.recent_daily_counts")?,
            1
        );
        assert_eq!(
            count(
                &lake,
                "SELECT total FROM archive.recent_daily_breakdowns WHERE dimension = 'pages'"
            )?,
            1
        );
        assert_eq!(
            count(&lake, "SELECT first_seq FROM archive.recent_session_pages")?,
            1
        );
        assert_eq!(
            local.query_row("SELECT count(*) FROM pending", [], |row| row
                .get::<_, i64>(0))?,
            0
        );
        reconcile_summary_coverage(&mut lake)?;
        assert_eq!(
            count(&lake, "SELECT count(*) FROM archive.recent_daily_counts")?,
            1
        );

        assert_eq!(
            count(&lake, "SELECT count(*) FROM archive.recent_daily_visitors")?,
            2
        );
        assert_eq!(
            count(
                &lake,
                "SELECT last_seq FROM archive.recent_visitor_progress"
            )?,
            2
        );
        // A previous release can publish the shared summaries without visitor fragments.
        lake.execute(
            "UPDATE archive.recent_visitor_progress SET last_seq = 1",
            [],
        )?;
        reconcile_summary_coverage(&mut lake)?;
        assert_eq!(
            count(&lake, "SELECT count(*) FROM archive.recent_daily_visitors")?,
            0
        );
        assert_eq!(
            count(&lake, "SELECT count(*) FROM archive.recent_daily_counts")?,
            1
        );

        // A rolled-back server advances the archive without touching the summaries.
        lake.execute_batch(
            "INSERT INTO archive.events (seq,event_id,site,host,name,path,received_second,details,visitor_id)
             SELECT 3, event_id, site, host, name, path, received_second, details, NULL
             FROM archive.events WHERE seq = 1;
             INSERT INTO archive.ingest_commits VALUES (3);",
        )?;
        reconcile_summary_coverage(&mut lake)?;
        assert_eq!(count(&lake, "SELECT count(*) FROM archive.events")?, 3);
        assert_eq!(watermark(&lake)?, Sequence(3));
        for table in [
            "recent_daily_state",
            "recent_breakdown_state",
            "recent_session_state",
            "recent_daily_counts",
            "recent_daily_breakdowns",
            "recent_session_metrics",
            "recent_session_pages",
            "recent_daily_page_prefixes",
            "recent_page_prefix_progress",
            "recent_daily_report_counts",
            "recent_report_scope_progress",
            "recent_daily_prefix_shortlist",
            "recent_prefix_shortlist_progress",
        ] {
            assert_eq!(
                count(&lake, &format!("SELECT count(*) FROM archive.{table}"))?,
                0
            );
        }

        flush_batch(
            &local,
            &mut lake,
            &[(Sequence(4), event("pageview")?)],
            Sequence(4),
            None,
        )?;
        reconcile_summary_coverage(&mut lake)?;
        assert_eq!(
            count(&lake, "SELECT first_seq FROM archive.recent_daily_state")?,
            4
        );
        assert_eq!(count(&lake, "SELECT count(*) FROM archive.events")?, 4);

        // A row arriving during reclaim belongs to the next pass. Simulate
        // continuous arrivals without relying on scheduling a second thread.
        local.execute_batch(
            "DROP TABLE pending;
             CREATE TABLE pending (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id BLOB DEFAULT (zeroblob(16)),
                 site TEXT DEFAULT 'one', host TEXT DEFAULT 'a.test', name TEXT DEFAULT 'pageview',
                 path TEXT DEFAULT '/', received_second INTEGER DEFAULT 1, details TEXT
             );
             INSERT INTO pending (seq) VALUES (5);
             CREATE TRIGGER arriving AFTER DELETE ON pending WHEN old.seq = 5
             BEGIN INSERT INTO pending (seq) VALUES (6); END;",
        )?;
        drain_pending(&local, &mut lake, &mut None)?;
        assert_eq!(watermark(&lake)?, Sequence(5));
        assert!(spool::batch(&local, 1, Sequence(5))?.is_empty());
        assert_eq!(spool::batch(&local, 1, Sequence(6))?[0].0, Sequence(6));
        drain_pending(&local, &mut lake, &mut None)?;
        assert_eq!(watermark(&lake)?, Sequence(6));
        assert!(spool::batch(&local, 1, Sequence(6))?.is_empty());
        Ok(())
    }

    #[test]
    fn retention_rolls_up_all_labels_and_deletes_only_committed_days() -> Result<()> {
        let mut lake = Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (
                seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR, name VARCHAR,
                received_second BIGINT, details VARCHAR
             );
             CREATE TABLE archive.ingest_commits (last_seq BIGINT);
             INSERT INTO archive.ingest_commits VALUES (4);
             INSERT INTO archive.events VALUES
                (1, 'one', 'a.test', '/', 'pageview', 1, '{\"source\":\"Search\",\"browser\":\"Firefox\",\"visitor_id\":\"v1\",\"session_id\":\"s1\"}'),
                (2, 'one', 'a.test', '/', 'pageview', 2, '{\"source\":\"Small blog\",\"browser\":\"Firefox\",\"visitor_id\":\"v1\",\"session_id\":\"s1\"}'),
                (3, 'one', 'a.test', '/', 'signup', 3, '{\"visitor_id\":\"v1\",\"session_id\":\"s2\"}'),
                (4, 'one', 'a.test', '/', 'pageview', 86400, NULL);",
        )?;
        lake.execute_batch("ALTER TABLE archive.events ADD COLUMN visitor_id UUID")?;
        lake.execute_batch(include_str!("sql/schema/event_columns.sql"))?;
        lake.execute_batch(
            "UPDATE archive.events SET typed_event = true, details = NULL,
                    source = 'Small blog', browser = 'Firefox',
                    legacy_visitor_id = 'v1', legacy_session_id = 's1' WHERE seq = 2;",
        )?;
        lake.execute_batch(include_str!("sql/schema/retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            &concat!(
                include_str!("sql/schema/recent_breakdown_schema.sql"),
                include_str!("sql/schema/recent_page_prefix_schema.sql"),
                include_str!("sql/schema/recent_report_scope_schema.sql"),
                include_str!("sql/schema/recent_prefix_shortlist_schema.sql")
            )
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        let lock = RwLock::new(());

        lake.execute("DROP TABLE archive.retention_state", [])?;
        lake.execute(
            "CREATE TABLE archive.retention_state (
                rolled_up_before BIGINT, revision BIGINT CHECK (revision < 1)
             )",
            [],
        )?;
        assert!(retain_day(&mut lake, Some(UTC_DAY_SECONDS), None, &lock).is_err());
        let count = |lake: &Connection, sql| lake.query_row(sql, [], |row| row.get::<_, i64>(0));
        assert_eq!(count(&lake, "SELECT count(*) FROM archive.events")?, 4);
        assert_eq!(
            count(&lake, "SELECT count(*) FROM archive.daily_counts")?,
            0
        );
        assert_eq!(
            count(&lake, "SELECT count(*) FROM archive.daily_visits")?,
            0
        );

        lake.execute("DROP TABLE archive.retention_state", [])?;
        lake.execute_batch(include_str!("sql/schema/retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            &concat!(
                include_str!("sql/schema/recent_breakdown_schema.sql"),
                include_str!("sql/schema/recent_page_prefix_schema.sql"),
                include_str!("sql/schema/recent_report_scope_schema.sql"),
                include_str!("sql/schema/recent_prefix_shortlist_schema.sql")
            )
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        assert!(retain_day(&mut lake, Some(UTC_DAY_SECONDS), None, &lock)?);
        assert!(!retain_day(&mut lake, Some(UTC_DAY_SECONDS), None, &lock)?);
        assert_eq!(
            retention(&lake)?,
            Retention {
                before: UTC_DAY_SECONDS,
                revision: 1
            }
        );
        assert_eq!(watermark(&lake)?, Sequence(4));
        assert_eq!(count(&lake, "SELECT seq FROM archive.events")?, 4);
        assert_eq!(
            lake.query_row(
                "SELECT events, unique_visitors, total_visits FROM archive.daily_visits",
                [],
                |row| Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?
                )),
            )?,
            (3, 1, 2)
        );
        assert_eq!(
            count(
                &lake,
                "SELECT sum(total)::BIGINT FROM archive.daily_counts
                          WHERE dimension = 'browsers' AND label = 'Firefox'"
            )?,
            2
        );
        assert_eq!(
            count(
                &lake,
                "SELECT total FROM archive.daily_counts
                          WHERE dimension = 'sources' AND label = 'Small blog'"
            )?,
            1
        );
        assert_eq!(
            count(
                &lake,
                "SELECT total FROM archive.daily_counts
                          WHERE dimension = 'events' AND label = 'signup'"
            )?,
            1
        );
        Ok(())
    }

    #[test]
    fn history_cutoff_discards_raw_and_daily_history_before_the_boundary() -> Result<()> {
        let mut lake = Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, received_second BIGINT);
             INSERT INTO archive.events VALUES (1, 0), (2, 86400);",
        )?;
        let schema = concat!(
            include_str!("sql/schema/retention_schema.sql"),
            include_str!("sql/schema/recent_summary_schema.sql"),
            include_str!("sql/schema/recent_breakdown_schema.sql"),
            include_str!("sql/schema/recent_page_prefix_schema.sql"),
            include_str!("sql/schema/recent_report_scope_schema.sql"),
            include_str!("sql/schema/recent_prefix_shortlist_schema.sql"),
        )
        .replace(" WITH (data_inlining_row_limit = 10)", "");
        lake.execute_batch(&schema)?;
        lake.execute_batch(
            "INSERT INTO archive.daily_counts VALUES
                (0, 'site', 'a.test', 'pageviews', 'pageview', NULL, 3),
                (86400, 'site', 'b.test', 'pageviews', 'pageview', NULL, 5);
             INSERT INTO archive.daily_visits VALUES
                (0, 'site', 'a.test', 3, 3, 3),
                (86400, 'site', 'b.test', 5, 5, 5);
             INSERT INTO archive.recent_daily_counts VALUES
                (0, 'site', 'a.test', 1, 1, 1),
                (86400, 'site', 'a.test', 2, 1, 1);
             INSERT INTO archive.retention_state VALUES (86400, 4);",
        )?;
        let lock = RwLock::new(());
        assert!(retain_day(&mut lake, None, Some(UTC_DAY_SECONDS), &lock)?);
        assert!(!retain_day(&mut lake, None, Some(UTC_DAY_SECONDS), &lock)?);
        let counts: (i64, i64, i64, i64) = lake.query_row(
            "SELECT (SELECT seq FROM archive.events),
                    (SELECT total FROM archive.daily_counts),
                    (SELECT events FROM archive.daily_visits),
                    (SELECT batch_end FROM archive.recent_daily_counts)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!(counts, (2, 5, 5, 2));
        assert_eq!(
            retention(&lake)?,
            Retention {
                before: UTC_DAY_SECONDS,
                revision: 5,
            }
        );
        Ok(())
    }
}
