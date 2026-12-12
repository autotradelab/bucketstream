use super::*;
use crate::config::{REPORT_QUERY_SLOTS, REPORT_QUEUE_CAPACITY};
use crate::model::Sequence;
use crate::reporting::{PendingScope, metric_sql};
use std::collections::VecDeque;

#[tokio::test]
async fn report_queue_bounds_waiters_and_hands_off_slots_in_order() {
    let service = ReportingService::new(false);
    let mut running = Vec::new();
    for _ in 0..REPORT_QUERY_SLOTS {
        running.push(service.acquire_report_slot().await.unwrap());
    }

    let mut queued = VecDeque::new();
    for _ in 0..REPORT_QUEUE_CAPACITY {
        let mut request = Box::pin(service.acquire_report_slot());
        tokio::select! {
            biased;
            _ = &mut request => panic!("request should be queued"),
            () = std::future::ready(()) => {}
        }
        queued.push_back(request);
    }
    assert!(service.acquire_report_slot().await.is_none());
    drop(queued.pop_front());
    assert_eq!(service.waiting.available_permits(), 1);
    drop(running.pop());
    for request in queued {
        drop(request.await.unwrap());
    }
    assert_eq!(service.waiting.available_permits(), REPORT_QUEUE_CAPACITY);
}

#[tokio::test]
async fn report_queue_timeout_releases_its_place() {
    let service = ReportingService::new(false);
    let _running = service
        .slots
        .acquire_many(REPORT_QUERY_SLOTS as u32)
        .await
        .unwrap();
    assert!(service.acquire_report_slot().await.is_none());
    assert_eq!(service.waiting.available_permits(), REPORT_QUEUE_CAPACITY);
}

#[test]
fn poisoned_cache_is_bypassed_for_reads_and_writes() {
    let service = ReportingService::new(false);
    let key = || CacheKey {
        site: SiteId::try_from("one".to_owned()).unwrap(),
        hosts: serde_json::from_str(r#"["a.test","b.test"]"#).unwrap(),
        range: Range {
            from: UnixSecond(0),
            to: UnixSecond(UTC_DAY_SECONDS),
            interval: Interval::Day,
        },
        archived_through: Sequence(0),
        retention_revision: 0,
        summary_after: 0,
        summary_first_seq: None,
        rolled_up: false,
    };
    let _ = std::panic::catch_unwind(|| {
        let _guard = service.cache.lock().unwrap();
        panic!("simulate a panic during cache update");
    });
    service.store(
        key(),
        Arc::new(ArchivedRows {
            counts: Arc::from([]),
        }),
    );
    let cache = service
        .cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(cache.is_empty());
    drop(cache);
    assert!(service.cached(&key()).is_none());
}

#[test]
fn daily_reports_keep_exact_distinct_counts_and_show_gaps() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TABLE archive.events (
            seq BIGINT, site VARCHAR, host VARCHAR, name VARCHAR,
            received_second BIGINT, visitor_id UUID, session_id UBIGINT,
            received_day DATE GENERATED ALWAYS AS (DATE '1970-01-01' + (received_second // 86400)::INTEGER)
         );
         INSERT INTO archive.events VALUES
            (1, 'one', 'a.test', 'pageview', 172801, 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee', 1),
            (2, 'one', 'a.test', 'pageview', 172802, 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee', 1);",
    )?;
    lake.execute_batch(include_str!(
        "../../../archive/sql/schema/retention_schema.sql"
    ))?;
    lake.execute_batch(
        &include_str!("../../../archive/sql/schema/recent_summary_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "INSERT INTO archive.daily_counts VALUES
            (0, 'one', 'a.test', 'pageviews', 'pageview', NULL, 2),
            (0, 'one', 'b.test', 'pageviews', 'pageview', NULL, 1),
            (86400, 'one', 'a.test', 'pageviews', 'pageview', NULL, 5);
         INSERT INTO archive.daily_visits VALUES
            (0, 'one', 'a.test', 2, 1, 2),
            (0, 'one', 'b.test', 1, 1, 1);",
    )?;
    let local = rusqlite::Connection::open_in_memory()?;
    local.execute_batch(
        "CREATE TABLE pending (seq INTEGER, site TEXT, host TEXT, name TEXT,
                               received_second INTEGER, details TEXT);
         INSERT INTO pending VALUES
            (3, 'one', 'a.test', 'signup', 172803, '{\"visitor_id\":\"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee\",\"session_id\":1}'),
            (4, 'one', 'a.test', 'signup', 172804, '{\"visitor_id\":\"bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee\",\"session_id\":2}');",
    )?;
    let key = CacheKey {
        site: SiteId::try_from("one".to_owned())?,
        hosts: serde_json::from_str(r#"["a.test","b.test"]"#).unwrap(),
        range: Range {
            from: UnixSecond(0),
            to: UnixSecond(3 * UTC_DAY_SECONDS),
            interval: Interval::Day,
        },
        archived_through: Sequence(2),
        retention_revision: 1,
        summary_after: 0,
        summary_first_seq: None,
        rolled_up: true,
    };
    let archived = query_archive(&lake, &key)?;
    let filter = PendingScope {
        site: key.site.as_str(),
        hosts_json: r#"["a.test","b.test"]"#,
        range: key.range,
        archived_through: key.archived_through,
        accepted_through: Sequence(4),
    };
    let tail = query_tail(&local, &filter)?;
    stage_stats_tail(&lake, &local, &filter, "report_tail")?;
    prepare_visits(&lake, &key, false)?;
    let (_, daily) = visit_metrics(&lake, &key, false, archived.counts.iter().chain(&tail))?;
    let first = daily[&0].unwrap();
    assert_eq!((first.unique_visitors, first.total_visits), (2, 3));
    assert!(daily[&UTC_DAY_SECONDS].is_none());
    let last = daily[&(2 * UTC_DAY_SECONDS)].unwrap();
    assert_eq!((last.unique_visitors, last.total_visits), (2, 2));

    let report = summarize(
        key.site.clone(),
        key.hosts.clone(),
        key.range,
        true,
        archived.counts.iter(),
        VisitMetrics::default(),
        daily,
    );
    let json = serde_json::to_value(report)?;
    assert!(json["total_visits"].is_null());
    assert_eq!(json["series"][0]["total_visits"], 3);
    assert!(json["series"][1].get("total_visits").is_none());
    assert_eq!(json["series"][2]["unique_visitors"], 2);

    local.execute("UPDATE pending SET received_second = 5 WHERE seq = 3", [])?;
    let filter = PendingScope {
        site: key.site.as_str(),
        hosts_json: r#"["a.test","b.test"]"#,
        range: key.range,
        archived_through: key.archived_through,
        accepted_through: Sequence(4),
    };
    let tail = query_tail(&local, &filter)?;
    stage_stats_tail(&lake, &local, &filter, "report_tail")?;
    prepare_visits(&lake, &key, false)?;
    let (_, daily) = visit_metrics(&lake, &key, false, archived.counts.iter().chain(&tail))?;
    assert!(daily[&0].is_none());
    Ok(())
}

#[test]
fn hourly_fragments_merge_with_raw_rows_and_partial_hour_edges() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR);
         CREATE TEMP TABLE batch AS SELECT * FROM archive.events LIMIT 0;
         INSERT INTO archive.events VALUES (1,'one','a.test',100,'pageview');
         INSERT INTO batch VALUES
            (2,'one','a.test',200,'pageview'),
            (3,'one','a.test',300,'signup'),
            (4,'one','a.test',86401,'pageview'),
            (5,'one','a.test',86500,'pageview'),
            (6,'other','b.test',210,'pageview');
         INSERT INTO archive.events SELECT * FROM batch;
         ALTER TABLE archive.events ADD COLUMN received_day DATE;
         UPDATE archive.events SET received_day = DATE '1970-01-01' + (received_second // 86400)::INTEGER;
         ALTER TABLE batch ADD COLUMN visitor_id UUID;",
    )?;
    lake.execute_batch(include_str!(
        "../../../archive/sql/schema/retention_schema.sql"
    ))?;
    lake.execute_batch(
        &include_str!("../../../archive/sql/schema/recent_summary_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute(
        &metric_sql(include_str!(
            "../../../archive/sql/summaries/recent_summary.sql"
        )),
        [6],
    )?;
    let mut key = CacheKey {
        site: SiteId::try_from("one".to_owned())?,
        hosts: vec![Hostname::try_from("a.test".to_owned())?],
        range: Range {
            from: UnixSecond(0),
            to: UnixSecond(86_450),
            interval: Interval::Day,
        },
        archived_through: Sequence(6),
        retention_revision: 0,
        summary_after: 0,
        summary_first_seq: Some(2),
        rolled_up: false,
    };
    let totals = |key: &CacheKey| -> Result<_> {
        let archive = query_archive(&lake, key)?;
        Ok(archive
            .counts
            .iter()
            .map(|row| row.counts)
            .fold((0, 0), |(events, views), row| {
                (events + row.events, views + row.pageviews)
            }))
    };
    assert_eq!(totals(&key)?, (4, 3));
    key.range.interval = Interval::Hour;
    assert_eq!(totals(&key)?, (4, 3));
    key.range.from = UnixSecond(101);
    assert_eq!(totals(&key)?, (3, 2));
    key.range.from = UnixSecond(0);
    key.summary_first_seq = None;
    key.archived_through = Sequence(2);
    assert_eq!(totals(&key)?, (2, 2));
    Ok(())
}

#[test]
fn canonical_hostname_counts_include_historical_www_rows() {
    let bare = Hostname::try_from("example.com".to_owned()).unwrap();
    let www = Hostname::try_from("www.example.com".to_owned()).unwrap();
    let id = SiteId::try_from("one".to_owned()).unwrap();
    let sites = crate::model::Sites::from_ordered(vec![crate::model::Site {
        id: id.clone(),
        host: bare.clone(),
        goals: vec![],
        funnels: vec![],
    }])
    .unwrap();
    let mut report = summarize(
        id,
        vec![bare.clone(), www],
        Range {
            from: UnixSecond(0),
            to: UnixSecond(86_400),
            interval: Interval::Day,
        },
        false,
        std::iter::empty(),
        VisitMetrics::default(),
        HashMap::new(),
    );
    report.hosts[0].counts = Counts {
        events: 2,
        pageviews: 1,
    };
    report.hosts[1].counts = Counts {
        events: 3,
        pageviews: 2,
    };
    report.canonicalize_hosts(&sites);
    assert_eq!(report.hosts.len(), 1);
    assert_eq!(report.hosts[0].host, bare);
    assert_eq!(report.hosts[0].counts.events, 5);
    assert_eq!(report.hosts[0].counts.pageviews, 3);
}

#[test]
fn merges_visits_across_archive_and_tail_without_adding_distinct_counts() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT,
                                      name VARCHAR, visitor_id UUID, session_id UBIGINT,
            received_day DATE GENERATED ALWAYS AS (DATE '1970-01-01' + (received_second // 86400)::INTEGER));
         CREATE TEMP TABLE report_tail (host VARCHAR, received_second BIGINT, name VARCHAR, details VARCHAR);
         INSERT INTO archive.events VALUES
            (1, 'one', 'a.test', 10, 'pageview', 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee', 1),
            (2, 'one', 'b.test', 10, 'pageview', 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee', 1),
            (3, 'one', 'b.test', 20, 'pageview', 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee', 1);
         INSERT INTO report_tail VALUES
            ('a.test', 30, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id',1)),
            ('a.test', 40, 'signup', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id',1)),
            ('a.test', 60, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id',2));",
    )?;
    lake.execute_batch(
        &include_str!("../../../archive/sql/schema/recent_summary_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    let mut key = CacheKey {
        site: SiteId::try_from("one".to_owned())?,
        hosts: vec![Hostname::try_from("a.test".to_owned())?],
        range: Range {
            from: UnixSecond(0),
            to: UnixSecond(86_400),
            interval: Interval::Day,
        },
        archived_through: Sequence(3),
        retention_revision: 0,
        summary_after: 0,
        summary_first_seq: None,
        rolled_up: false,
    };
    prepare_visits(&lake, &key, false)?;
    let (selected, daily) = visit_metrics(&lake, &key, false, std::iter::empty())?;
    assert_eq!(selected.unique_visitors, Some(1));
    assert_eq!(selected.total_visits, Some(2));
    assert_eq!(selected.views_per_visit, Some(1.5));
    assert_eq!(selected.bounce_rate, Some(50.0));
    assert_eq!(selected.visit_duration_seconds, Some(15.0));
    assert_eq!(daily[&0].unwrap().visit_duration_seconds, Some(15.0));

    key.hosts.push(Hostname::try_from("b.test".to_owned())?);
    prepare_visits(&lake, &key, false)?;
    let (all, _) = visit_metrics(&lake, &key, false, std::iter::empty())?;
    assert_eq!(all.unique_visitors, Some(2));
    assert_eq!(all.total_visits, Some(3));

    lake.execute(
        "INSERT INTO report_tail VALUES
             ('a.test', 86401, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id',2))",
        [],
    )?;
    key.range.to = UnixSecond(2 * UTC_DAY_SECONDS);
    prepare_visits(&lake, &key, false)?;
    let (all_days, daily) = visit_metrics(&lake, &key, false, std::iter::empty())?;
    assert_eq!(all_days.unique_visitors, Some(2));
    assert_eq!(all_days.total_visits, Some(3));
    assert_eq!(daily[&0].unwrap().unique_visitors, 2);
    assert_eq!(daily[&UTC_DAY_SECONDS].unwrap().unique_visitors, 1);
    assert_eq!(daily[&UTC_DAY_SECONDS].unwrap().total_visits, 1);
    assert_eq!(
        daily[&UTC_DAY_SECONDS].unwrap().visit_duration_seconds,
        Some(0.0)
    );

    lake.execute_batch(
        "CREATE TEMP VIEW batch AS SELECT * FROM archive.events WHERE seq >= 2;
         INSERT INTO archive.events VALUES
            (4,'one','a.test',86402,'signup',NULL,1),
            (5,'one','a.test',86403,'signup',NULL,18446744073709551615),
            (6,'one','a.test',86404,'pageview','bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee',NULL),
            (7,'one','b.test',3625,'signup',NULL,1);",
    )?;
    lake.execute(
        &metric_sql(include_str!(
            "../../../archive/sql/summaries/recent_session_metrics.sql"
        )),
        [7],
    )?;
    lake.execute(
        include_str!("../../../archive/sql/summaries/recent_hourly_visitors.sql"),
        [7],
    )?;
    crate::sketch::write(&lake, 7)?;
    key.archived_through = Sequence(7);
    for (start, end) in [
        (0, 86403),
        (0, 2 * UTC_DAY_SECONDS),
        (10, 86403),
        (10, 26),
        (10, 7250),
        (3600, 7200),
    ] {
        key.range.from = UnixSecond(start);
        key.range.to = UnixSecond(end);
        let mut metrics = |first, estimates| -> Result<_> {
            key.summary_first_seq = first;
            prepare_visits(&lake, &key, estimates)?;
            let (metrics, daily) = visit_metrics(&lake, &key, estimates, std::iter::empty())?;
            assert_eq!(metrics.approximate_visitors, estimates);
            Ok((serde_json::to_value(metrics)?, serde_json::to_value(daily)?))
        };
        for estimates in [false, true] {
            assert_eq!(metrics(Some(2), estimates)?, metrics(None, estimates)?);
        }
    }
    lake.execute_batch("DELETE FROM report_visits; DELETE FROM report_sessions")?;
    let (empty, _) = visit_metrics(&lake, &key, false, std::iter::empty())?;
    assert_eq!(empty.total_visits, Some(0));
    assert_eq!(empty.bounce_rate, None);
    Ok(())
}
