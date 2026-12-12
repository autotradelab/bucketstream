use super::*;
use super::{
    connection::{initialize_archive, initialize_events, sql_string},
    ingest::{drain_pending, flush_batch},
    maintenance::{clean_retention_files, compact, compaction_delay, retain_day},
    worker::{DailyTask, archive_maintenance_enabled, worker_wait},
};
use crate::{config::UTC_DAY_SECONDS, model::UnixSecond, spool};
use std::{fs::File, sync::Arc};
use tokio::sync::oneshot;

#[tokio::test]
async fn restored_batch_is_reclaimed_before_a_long_first_interval() -> Result<()> {
    check_restored_batch(17).await?;
    check_restored_batch(crate::config::MAX_PENDING_EVENTS).await
}

async fn check_restored_batch(limit: i64) -> Result<()> {
    let path = std::env::temp_dir().join(format!("startup-{}.sqlite", uuid::Uuid::new_v4()));
    let db = spool::open(&path)?;
    db.execute_batch("CREATE TABLE pending (seq INTEGER PRIMARY KEY AUTOINCREMENT)")?;
    db.execute(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?1)
         INSERT INTO pending SELECT n FROM seq",
        [limit],
    )?;
    assert_eq!(
        spool::has_pending_capacity(&path)?,
        limit < crate::config::MAX_PENDING_EVENTS
    );
    // Simulate a crash after archival but before SQLite reclamation.
    let lake = Connection::open_in_memory()?;
    lake.execute_batch(
        "CREATE SCHEMA archive; CREATE TABLE archive.ingest_commits (last_seq BIGINT)",
    )?;
    lake.execute("INSERT INTO archive.ingest_commits VALUES (?)", [limit])?;
    let mut config = Archive::for_test(None)?.config;
    config.interval = Duration::from_secs(3600);
    config.tuning.batch_size = limit as u32;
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
        while spool::pending_count(&db)? > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<(), rusqlite::Error>(())
    })
    .await;
    done.send(()).unwrap();
    shutdown.flush(drained).await?;
    drop(db);
    std::fs::remove_file(path)?;
    result??;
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
fn compaction_accelerates_only_after_full_passes() {
    let baseline = Duration::from_secs(900);
    assert_eq!(compaction_delay(baseline, false), baseline);
    assert_eq!(compaction_delay(baseline, true), Duration::from_secs(225));
    assert_eq!(
        compaction_delay(Duration::from_secs(1), true),
        Duration::from_secs(1)
    );
}

#[test]
fn incompatible_archive_is_rejected_without_alteration() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        "ATTACH ':memory:' AS archive; CREATE TABLE archive.events (details VARCHAR)",
    )?;
    assert!(
        initialize_events(&mut db)
            .unwrap_err()
            .to_string()
            .contains("incompatible archive format")
    );
    let columns: i64 = db.query_row(
        "SELECT count(*) FROM information_schema.columns WHERE table_catalog = 'archive' AND table_name = 'events'",
        [], |row| row.get(0),
    )?;
    assert_eq!(columns, 1);
    Ok(())
}

#[test]
#[ignore = "requires the DuckLake extension installed in DuckDB's default extension directory"]
fn ducklake_partitions_by_year_and_month_and_sorts_within_files() -> Result<()> {
    let path = std::env::temp_dir().join(format!("layout-{}", uuid::Uuid::new_v4()));
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(&format!(
        "LOAD ducklake; ATTACH 'ducklake::memory:' AS archive (DATA_PATH {})",
        sql_string(path.to_str().unwrap())
    ))?;
    initialize_archive(&mut db)?;
    initialize_events(&mut db)?;
    let local = rusqlite::Connection::open_in_memory()?;
    local.execute_batch(
        r#"CREATE TABLE pending (
             seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id BLOB DEFAULT (zeroblob(16)),
             site TEXT, host TEXT DEFAULT 'a.test', name TEXT DEFAULT 'pageview',
             path TEXT DEFAULT '/', received_second INTEGER,
             details TEXT DEFAULT '{"visitor_id":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","session_id":1}'
         );
         INSERT INTO pending(site, received_second) VALUES
            ('z', unixepoch('2026-03-01')), ('a', unixepoch('2026-03-01')),
            ('a', unixepoch('2027-03-01')), ('a', unixepoch('2027-04-01'));"#,
    )?;
    drain_pending(&local, &mut db, &mut None, 4)?;
    let files: i64 = db.query_row(
        "SELECT count(*) FROM ducklake_list_files('archive', 'events')",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(files, 3);
    let first: String = db.query_row(
        "SELECT site FROM read_parquet(?, file_row_number = true) ORDER BY file_row_number LIMIT 1",
        [path
            .join("main/events/year=2026/month=3/*.parquet")
            .to_str()
            .unwrap()],
        |row| row.get(0),
    )?;
    assert_eq!(first, "a");
    local.execute(
        "INSERT INTO pending(site, received_second) VALUES ('a', unixepoch('2027-04-01'))",
        [],
    )?;
    drain_pending(&local, &mut db, &mut None, 1)?;
    assert_eq!(watermark(&db)?, Sequence(5));
    assert!(compact(
        &db,
        ArchiveTuning {
            max_files: 2,
            ..ArchiveTuning::for_test()
        }
    )?);
    let sketches = |db: &Connection| {
        db.query_row("SELECT count(*) FROM archive.visitor_sketches", [], |row| {
            row.get::<_, i64>(0)
        })
    };
    assert_eq!(sketches(&db)?, 5);
    let cutoff = local.query_row("SELECT unixepoch('2026-04-01')", [], |row| row.get(0))?;
    assert!(retain_day(&mut db, Some(cutoff), None, &RwLock::new(()))?);
    assert_eq!(sketches(&db)?, 3);
    clean_retention_files(&db, None)?;
    drop(db);
    std::fs::remove_dir_all(path)?;
    Ok(())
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
fn archive_batch_commits_hourly_counts_and_watermark_together() -> Result<()> {
    let local = rusqlite::Connection::open_in_memory()?;
    local
        .execute_batch("CREATE TABLE pending (seq BIGINT); INSERT INTO pending VALUES (1), (2);")?;
    let mut lake = Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TABLE archive.ingest_commits (last_seq BIGINT);
         CREATE TABLE stage (seq BIGINT, event_id VARCHAR, site VARCHAR, host VARCHAR,
             name VARCHAR, path VARCHAR, received_second BIGINT, details VARCHAR);",
    )?;
    create_test_events(&lake)?;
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
                    "session_id": if name == "pageview" { u64::MAX } else { 42 },
                    "visitor_id": if name == "pageview" {
                        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
                    } else {
                        "bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee"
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
            include_str!("sql/schema/recent_prefix_shortlist_schema.sql")
        )
        .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    flush_batch(&local, &mut lake, &batch, Sequence(2), None)?;
    assert_eq!(
        count(
            &lake,
            "SELECT count(*) FROM archive.events WHERE visitor_id = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee' AND received_day = DATE '1970-01-01'"
        )?,
        1
    );
    assert_eq!(
        count(
            &lake,
            "SELECT count(DISTINCT visitor_id) FROM archive.events"
        )?,
        2
    );
    assert_eq!(
        count(
            &lake,
            "SELECT count(*) FROM archive.events WHERE session_id = 18446744073709551615::UBIGINT"
        )?,
        1
    );
    assert_eq!(
        count(
            &lake,
            "SELECT count(*) FROM archive.events WHERE session_id = 42"
        )?,
        1
    );
    assert_eq!(watermark(&lake)?, Sequence(2));
    assert_eq!(
        count(
            &lake,
            "SELECT pageviews FROM archive.recent_hourly_prefix_shortlist WHERE prefix = '/'"
        )?,
        1
    );
    assert_eq!(
        count(
            &lake,
            "SELECT batch_end FROM archive.recent_hourly_prefix_shortlist"
        )?,
        2
    );
    assert_eq!(
        count(&lake, "SELECT last_seq FROM archive.recent_hourly_counts")?,
        2
    );
    assert_eq!(
        count(
            &lake,
            "SELECT last_visitor_seq FROM archive.recent_hourly_counts"
        )?,
        2
    );
    assert_eq!(
        count(
            &lake,
            "SELECT pageviews FROM archive.recent_hourly_page_prefixes"
        )?,
        1
    );
    assert_eq!(
        count(
            &lake,
            "SELECT batch_end FROM archive.recent_hourly_page_prefixes"
        )?,
        2
    );
    assert_eq!(
        count(&lake, "SELECT first_seq FROM archive.recent_hourly_state")?,
        1
    );
    assert_eq!(
        count(&lake, "SELECT events FROM archive.recent_hourly_counts")?,
        2
    );
    assert_eq!(
        count(&lake, "SELECT pageviews FROM archive.recent_hourly_counts")?,
        1
    );
    assert_eq!(
        count(
            &lake,
            "SELECT total FROM archive.recent_hourly_breakdowns WHERE dimension = 'pages'"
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
    assert_eq!(
        count(&lake, "SELECT count(*) FROM archive.recent_hourly_counts")?,
        1
    );

    assert_eq!(
        count(&lake, "SELECT count(*) FROM archive.recent_hourly_visitors")?,
        2
    );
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
    drain_pending(&local, &mut lake, &mut None, 1)?;
    assert_eq!(watermark(&lake)?, Sequence(5));
    assert!(spool::batch(&local, 1, Sequence(5))?.is_empty());
    assert_eq!(spool::batch(&local, 1, Sequence(6))?[0].0, Sequence(6));
    drain_pending(&local, &mut lake, &mut None, 1)?;
    assert_eq!(watermark(&lake)?, Sequence(6));
    assert!(spool::batch(&local, 1, Sequence(6))?.is_empty());
    Ok(())
}

#[test]
fn retention_rolls_up_all_labels_and_deletes_only_committed_days() -> Result<()> {
    let mut lake = Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TABLE archive.ingest_commits (last_seq BIGINT);
         INSERT INTO archive.ingest_commits VALUES (4);",
    )?;
    create_test_events(&lake)?;
    lake.execute_batch(
        "INSERT INTO archive.events (seq, site, host, path, name, received_second, session_id, source, browser, event_id, received_day) VALUES
            (1, 'one', 'a.test', '/', 'pageview', 1, 1, 'Search', 'Firefox', uuid(), DATE '1970-01-01'),
            (2, 'one', 'a.test', '/', 'pageview', 2, 1, 'Small blog', 'Firefox', uuid(), DATE '1970-01-01'),
            (3, 'one', 'a.test', '/', 'signup', 3, 2, NULL, NULL, uuid(), DATE '1970-01-01'),
            (4, 'one', 'a.test', '/', 'pageview', 86400, NULL, NULL, NULL, uuid(), DATE '1970-01-02');
         UPDATE archive.events SET visitor_id = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee' WHERE seq <= 3;",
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
         INSERT INTO archive.recent_hourly_counts VALUES
            (82800, 'site', 'a.test', 1, 1, 1, 1, 1, NULL, NULL),
            (86400, 'site', 'a.test', 2, 1, 1, 2, 2, NULL, NULL);
         INSERT INTO archive.retention_state VALUES (86400, 4);",
    )?;
    let lock = RwLock::new(());
    assert!(retain_day(&mut lake, None, Some(UTC_DAY_SECONDS), &lock)?);
    assert!(!retain_day(&mut lake, None, Some(UTC_DAY_SECONDS), &lock)?);
    let counts: (i64, i64, i64, i64) = lake.query_row(
        "SELECT (SELECT seq FROM archive.events),
                (SELECT total FROM archive.daily_counts),
                (SELECT events FROM archive.daily_visits),
                (SELECT batch_end FROM archive.recent_hourly_counts)",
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
