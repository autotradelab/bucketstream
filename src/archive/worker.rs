//! Schedule bounded drains and maintenance, giving shutdown priority between passes.
use super::{
    Archive,
    ingest::drain_pending,
    maintenance::{clean_retention_files, compact, compaction_delay, retain_day},
    watermark,
};
use crate::{
    catalog_checkpoint::CatalogCheckpoint,
    config::{ArchiveConfig, UTC_DAY_SECONDS},
    model::UnixSecond,
    spool,
};
use anyhow::{Context, Result};
use duckdb::Connection;
use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, mpsc},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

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
    let (stop, commands) = mpsc::channel::<oneshot::Receiver<()>>();
    let (done, finished) = oneshot::channel();
    thread::Builder::new()
        .name("ducklake-archive".into())
        .spawn(move || {
            let _process_lock = process_lock;
            let mut lake = None;
            let Some(spool_drained) =
                run_until_shutdown(&writer, &spool_path, &commands, &mut lake, &mut checkpoint)
            else {
                return;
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
                    drain_pending(
                        &local,
                        open_writer(&writer, &mut lake)?,
                        &mut checkpoint,
                        writer.config.tuning.batch_size,
                    )?;
                }
                Ok(())
            });
            drop(lake);
            let _ = done.send(result);
        })?;
    Ok((archive, Shutdown { stop, finished }))
}

// A disconnected command channel has no final drain to acknowledge.
fn run_until_shutdown(
    writer: &Archive,
    spool_path: &std::path::Path,
    commands: &mpsc::Receiver<oneshot::Receiver<()>>,
    lake: &mut Option<Connection>,
    checkpoint: &mut Option<CatalogCheckpoint>,
) -> Option<oneshot::Receiver<()>> {
    let maintenance_enabled = archive_maintenance_enabled(&writer.config);
    let mut last_compaction = Instant::now();
    let mut catching_up = false;
    let tuning = writer.config.tuning;
    let mut next_flush = Instant::now() + first_drain_delay(spool_path, writer.config.interval);
    let mut retention = DailyTask::new();
    let mut cleanup = DailyTask::new();
    loop {
        // A long archive interval must not stall either maintenance task.
        let wait = worker_wait(
            next_flush.saturating_duration_since(Instant::now()),
            maintenance_enabled,
        );
        match commands.recv_timeout(wait) {
            Ok(spool_drained) => return Some(spool_drained),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= next_flush {
            next_flush = Instant::now() + writer.config.interval;
            let result = crate::metrics::operation("archive_drain", || -> Result<()> {
                let local = spool::open(spool_path)?;
                let lake = open_writer(writer, lake)?;
                drain_pending(&local, lake, checkpoint, tuning.batch_size)?;
                Ok(())
            });
            if let Err(error) = result {
                eprintln!("archive will retry: {error:#}");
                *lake = None;
                next_flush = next_flush.min(Instant::now() + Duration::from_secs(60));
            }
        }
        // Check between expensive operations so a queued shutdown always
        // takes priority over starting the next maintenance operation.
        macro_rules! check_shutdown {
            () => {
                match commands.try_recv() {
                    Ok(spool_drained) => return Some(spool_drained),
                    Err(mpsc::TryRecvError::Disconnected) => return None,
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
            let result = crate::metrics::operation("archive_retention", || -> Result<bool> {
                let connection = open_writer(writer, lake)?;
                let retained = retain_day(
                    connection,
                    rollup_before,
                    discard_before,
                    &writer.retention_commit,
                )?;
                if retained && let Some(checkpoint) = checkpoint.as_mut() {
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
                    *lake = None;
                }
            }
        }
        if maintenance_enabled && cleanup.due(utc_day) {
            check_shutdown!();
            match crate::metrics::operation("archive_cleanup", || {
                clean_retention_files(open_writer(writer, lake)?, checkpoint.as_mut())
            }) {
                Ok(()) => cleanup.done(utc_day),
                Err(error) => {
                    eprintln!("archive file cleanup will retry: {error:#}");
                    cleanup.retry();
                    *lake = None;
                }
            }
        }
        if let Some(connection) = lake.as_ref()
            && writer.config.compaction_interval.is_some_and(|interval| {
                last_compaction.elapsed() >= compaction_delay(interval, catching_up)
            })
        {
            check_shutdown!();
            if let Err(error) = crate::metrics::operation("archive_compact", || -> Result<()> {
                catching_up = compact(connection, tuning)?;
                if let Some(checkpoint) = checkpoint.as_mut() {
                    checkpoint.sync(connection, watermark(connection)?)?;
                }
                Ok(())
            }) {
                eprintln!("archive compaction will retry: {error:#}");
                catching_up = false;
                *lake = None;
            }
            last_compaction = Instant::now();
        }
    }
}

fn first_drain_delay(spool_path: &std::path::Path, interval: Duration) -> Duration {
    if spool::has_pending_capacity(spool_path).unwrap_or(false) {
        interval
    } else {
        Duration::ZERO
    }
}

pub(super) fn worker_wait(until_flush: Duration, maintenance_enabled: bool) -> Duration {
    if maintenance_enabled {
        until_flush.min(Duration::from_secs(60))
    } else {
        until_flush
    }
}

pub(super) struct DailyTask {
    completed: Option<i64>,
    next_attempt: Instant,
}

impl DailyTask {
    pub(super) fn new() -> Self {
        Self {
            completed: None,
            next_attempt: Instant::now(),
        }
    }

    pub(super) fn due(&self, day: i64) -> bool {
        self.completed.is_none_or(|last| day > last) && Instant::now() >= self.next_attempt
    }

    pub(super) fn done(&mut self, day: i64) {
        self.completed = Some(day);
    }

    pub(super) fn retry(&mut self) {
        self.next_attempt = Instant::now() + Duration::from_secs(900);
    }
}

pub(super) fn archive_maintenance_enabled(config: &ArchiveConfig) -> bool {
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
