use super::super::{Archive, Dashboard, ReportSnapshot, SiteScope, spool};
use std::{fs, path::PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::breakdowns::Measure;
use crate::{model::Sites, reporting::ReportQuery};

struct Fixture {
    archive: Archive,
    sites: Sites,
    spool_path: PathBuf,
    writer: rusqlite::Connection,
}

impl Fixture {
    fn new() -> Result<Self> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        crate::archive::create_test_events(&lake)?;
        lake.execute_batch(
            "CREATE TABLE archive.ingest_commits (last_seq BIGINT);
             INSERT INTO archive.ingest_commits VALUES (4);
             INSERT INTO archive.events (seq, site, host, path, name, received_second, event_id, received_day) VALUES
                 (1, 'one.test', 'one.test', '/a', 'pageview', 86400, uuid(), DATE '1970-01-02'),
                 (2, 'one.test', 'www.one.test', '/b', 'pageview', 86401, uuid(), DATE '1970-01-02'),
                 (3, 'one.test', 'one.test', '/a', 'signup', 86402, uuid(), DATE '1970-01-02'),
                 (4, 'two.test', 'two.test', '/', 'pageview', 86403, uuid(), DATE '1970-01-02');",
        )?;
        let schema = concat!(
            include_str!("../../../archive/sql/schema/retention_schema.sql"),
            include_str!("../../../archive/sql/schema/recent_summary_schema.sql"),
            include_str!("../../../archive/sql/schema/recent_breakdown_schema.sql"),
        )
        .replace(" WITH (data_inlining_row_limit = 10)", "");
        lake.execute_batch(&schema)?;
        lake.execute_batch(
            "UPDATE archive.events SET country = 'NL', channel = 'Direct' WHERE seq IN (1, 2)",
        )?;

        let directory =
            std::env::temp_dir().join(format!("bucketstream-report-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory)?;
        let spool_path = directory.join("pending.sqlite");
        let archive = Archive::for_test(Some(lake))?;
        let sites = Sites::from_bootstrap(br#"["one.test","two.test","empty.test"]"#)?;
        let writer = spool::open(&spool_path)?;
        let fixture = Self {
            archive,
            spool_path,
            sites,
            writer,
        };
        fixture.writer.execute_batch(
            r#"PRAGMA journal_mode = WAL;
             CREATE TABLE pending (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, site TEXT, host TEXT, path TEXT,
                 name TEXT, received_second INTEGER, details TEXT
             );
             INSERT INTO pending VALUES
                 (2, 'one.test', 'www.one.test', '/b', 'pageview', 86401, NULL),
                 (5, 'one.test', 'one.test', '/a', 'pageview', 86405, '{"country":"NL","channel":"Direct"}'),
                 (6, 'one.test', 'one.test', '/b', 'pageview', 86406, '{"country":"NL","channel":"Direct"}'),
                 (7, 'one.test', 'www.one.test', '/b', 'pageview', 86407, '{"country":"NL","channel":"Other campaigns"}'),
                 (8, 'two.test', 'two.test', '/', 'pageview', 86408, NULL),
                 (9, 'one.test', 'two.test', '/foreign-host', 'pageview', 86409, NULL),
                 (10, 'one.test', 'one.test', '/outside-range', 'pageview', 172800, NULL),
                 (11, 'one.test', 'one.test', '/a', 'signup', 86410, NULL);"#,
        )?;
        Ok(fixture)
    }

    fn add_pageview(&self, host: &str) -> Result<()> {
        self.writer.execute(
            r#"INSERT INTO pending (site, host, path, name, received_second, details)
             VALUES (?1, ?1, '/a', 'pageview', 86411, '{"country":"NL","channel":"Other campaigns"}')"#,
            [host],
        )?;
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(directory) = self.spool_path.parent() {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

fn range(from: &str) -> Result<Range> {
    let query: ReportQuery = serde_json::from_value(json!({"from": from, "to": "1970-01-03"}))?;
    query.range().map_err(anyhow::Error::msg)
}

fn assert_dashboard(dashboard: &Dashboard, pageviews: i64, events: i64) -> Result<()> {
    assert_eq!(dashboard.stats.totals.pageviews, pageviews);
    assert_eq!(dashboard.stats.totals.events, events);
    let response = serde_json::to_value(&dashboard.breakdowns)?;
    for dimension in ["pages", "channels", "countries"] {
        let rows = response["sections"][dimension].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row["count"].as_i64().unwrap())
                .sum::<i64>(),
            pageviews,
            "{dimension}"
        );
    }
    assert_eq!(
        response["sections"]["events"],
        json!([{"label":"signup", "country":null, "count":events - pageviews, "visitors":null}])
    );
    Ok(())
}

#[test]
fn dashboard_reconciles_headline_and_breakdowns_when_a_sixth_pageview_arrives() -> Result<()> {
    let fixture = Fixture::new()?;
    let service = ReportingService::new(false);
    let site = &fixture.sites.ordered()[0];
    let range = range("1970-01-02")?;

    let mut lake = fixture.archive.connection()?;
    let mut local = spool::open(&fixture.spool_path)?;
    let (snapshot, pending) = ReportSnapshot::pin(&fixture.archive, &mut lake, &mut local)?;
    fixture.add_pageview("one.test")?;
    let scoped = snapshot.for_site(SiteScope::from_site(site), range)?;
    let (before, _) = service.read_dashboard(&scoped, pending, false, site, Measure::Visitors)?;
    snapshot.lake.commit()?;
    assert_dashboard(&before, 5, 7)?;

    let (after, _) = service.dashboard(
        &fixture.spool_path,
        &fixture.archive,
        range,
        false,
        site,
        Measure::Visitors,
    )?;
    assert_dashboard(&after, 6, 8)
}

#[test]
fn overview_reconciles_site_totals_from_one_snapshot_including_retained_history() -> Result<()> {
    let fixture = Fixture::new()?;
    let service = ReportingService::new(false);
    let sites = fixture.sites.ordered();
    let range = range("1970-01-01")?;

    let mut lake = fixture.archive.connection()?;
    lake.execute_batch(
        "INSERT INTO archive.retention_state VALUES (86400, 1);
         INSERT INTO archive.daily_counts VALUES
             (0, 'one.test', 'one.test', 'pageviews', 'pageview', NULL, 3),
             (0, 'one.test', 'one.test', 'events', 'signup', NULL, 1),
             (0, 'one.test', 'one.test', 'pages', '/archived', NULL, 3),
             (0, 'one.test', 'one.test', 'countries', 'NL', 'NL', 3),
             (0, 'one.test', 'one.test', 'channels', 'Direct', NULL, 3);",
    )?;
    let mut local = spool::open(&fixture.spool_path)?;
    let (snapshot, pending) = ReportSnapshot::pin(&fixture.archive, &mut lake, &mut local)?;
    fixture.add_pageview("one.test")?;
    fixture.add_pageview("two.test")?;
    let before = service.read_overview(&snapshot, pending, sites, range)?;
    snapshot.lake.commit()?;
    assert_overview(&before, [8, 2, 0]);

    let after = service.overview(&fixture.spool_path, &fixture.archive, sites, range)?;
    assert_overview(&after, [9, 3, 0]);
    let (dashboard, _) = service.dashboard(
        &fixture.spool_path,
        &fixture.archive,
        range,
        false,
        &sites[0],
        Measure::Visitors,
    )?;
    let report = serde_json::to_value(&dashboard.breakdowns)?;
    let pageviews: i64 = report["sections"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row: &Value| row["count"].as_i64().unwrap())
        .sum();
    assert_eq!(pageviews, after[0].totals.pageviews);
    assert_eq!(dashboard.stats.totals.events, after[0].totals.events);
    Ok(())
}

fn assert_overview(reports: &[Stats], expected: [i64; 3]) {
    assert_eq!(
        reports
            .iter()
            .map(|report| report.site.as_str())
            .collect::<Vec<_>>(),
        ["one.test", "two.test", "empty.test"]
    );
    assert_eq!(
        reports
            .iter()
            .map(|report| report.totals.pageviews)
            .collect::<Vec<_>>(),
        expected
    );
    for report in reports {
        assert_eq!(
            report
                .series
                .iter()
                .map(|bucket| bucket.counts.pageviews)
                .sum::<i64>(),
            report.totals.pageviews,
            "{}",
            report.site.as_str(),
        );
    }
    assert_eq!(
        reports
            .iter()
            .map(|report| report.totals.pageviews)
            .sum::<i64>(),
        expected.into_iter().sum::<i64>(),
    );
}

#[test]
fn summary_coverage_requires_a_complete_pinned_batch() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut lake = fixture.archive.connection()?;
    lake.execute_batch("INSERT INTO archive.recent_hourly_state VALUES (1)")?;
    let mut local = spool::open(&fixture.spool_path)?;
    let (snapshot, _pending) = ReportSnapshot::pin(&fixture.archive, &mut lake, &mut local)?;
    let mut scoped = snapshot.for_site(
        SiteScope::from_site(&fixture.sites.ordered()[0]),
        range("1970-01-02")?,
    )?;
    assert_eq!(scoped.summary_first_seq()?, Some(1));
    scoped.accepted = crate::model::Sequence(3);
    scoped.watermark = scoped.accepted;
    assert_eq!(scoped.summary_first_seq()?, None);
    Ok(())
}

#[test]
fn dashboard_matches_standalone_stats_across_pending_hours() -> Result<()> {
    let fixture = Fixture::new()?;
    let site = &fixture.sites.ordered()[0];
    let service = ReportingService::new(false);
    fixture.writer.execute_batch(
        r#"UPDATE pending SET received_second = 90000,
           details = '{"visitor_id":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","session_id":1}'
           WHERE seq = 6"#,
    )?;
    for interval in [Interval::Hour, Interval::Day] {
        let range = Range {
            interval,
            ..range("1970-01-02")?
        };
        let scope = || SiteScope::from_site(site);
        let (dashboard, _) = service.dashboard(
            &fixture.spool_path,
            &fixture.archive,
            range,
            true,
            site,
            Measure::Visitors,
        )?;
        let (counts, _) = service.dashboard(
            &fixture.spool_path,
            &fixture.archive,
            range,
            false,
            site,
            Measure::Count,
        )?;
        assert_eq!(
            serde_json::to_value(&counts.stats)?,
            serde_json::to_value(&dashboard.stats)?
        );
        let counts = serde_json::to_value(counts.breakdowns)?;
        let ranked = serde_json::to_value(&dashboard.breakdowns)?;
        assert!(counts["sections"]["pages"][0]["visitors"].is_null());
        assert!(ranked["sections"]["pages"][0]["visitors"].is_number());
        assert_eq!(counts["funnels"], ranked["funnels"]);
        let (stats, _) =
            service.stats(&fixture.spool_path, &fixture.archive, scope(), range, true)?;
        assert_eq!(
            serde_json::to_value(dashboard.stats)?,
            serde_json::to_value(stats)?
        );
    }
    Ok(())
}
