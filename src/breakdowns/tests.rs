use super::{
    paths::*,
    query::{report_sql, report_sql_with_page_prefixes},
    *,
};
use crate::reporting::{metric_sql, sql::ReportPaths};
use std::collections::BTreeMap;

fn host_filter(names: &[&str]) -> duckdb::types::Value {
    use duckdb::types::Value;
    Value::List(
        names
            .iter()
            .map(|name| Value::Text((*name).to_owned()))
            .collect(),
    )
}

#[test]
fn shortlist_distinguishes_an_exact_label_from_a_longer_path_with_the_same_prefix() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch("ATTACH ':memory:' AS archive")?;
    lake.execute_batch(
        &concat!(
            include_str!("../archive/sql/schema/recent_page_prefix_schema.sql"),
            include_str!("../archive/sql/schema/recent_prefix_shortlist_schema.sql")
        )
        .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "CREATE TEMP VIEW page_prefix_events AS
         SELECT seq, 'one' AS site, 'a.test' AS host, 0::BIGINT AS bucket, path,
                'pageview' AS name, NULL::UUID AS visitor, NULL::VARCHAR AS session_id
         FROM (VALUES (1, '/0123456789abcde'), (2, '/0123456789abcde'),
                      (3, '/0123456789abcde-extra')) t(seq,path)",
    )?;
    lake.execute(
        &metric_sql(concat!(
            "CREATE TEMP TABLE page_prefix_batch AS ",
            include_str!("../archive/sql/summaries/recent_page_prefixes.sql")
        )),
        [3_i64],
    )?;
    lake.execute_batch(include_str!(
        "../archive/sql/summaries/store_page_prefixes.sql"
    ))?;
    lake.execute_batch(include_str!(
        "../archive/sql/summaries/recent_prefix_shortlist.sql"
    ))?;
    let totals: (i64, i64, bool) = lake.query_row(
        "SELECT (SELECT pageviews FROM archive.recent_hourly_prefix_shortlist WHERE prefix IS NOT NULL),
                (SELECT pageviews FROM archive.recent_hourly_prefix_shortlist WHERE prefix IS NULL),
                (SELECT complete_label FROM archive.recent_hourly_page_prefixes)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(totals, (2, 1, false));
    Ok(())
}

#[test]
fn shortlist_rejects_ties_and_identity_paths() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch("ATTACH ':memory:' AS archive")?;
    lake.execute_batch(
        &include_str!("../archive/sql/schema/recent_prefix_shortlist_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "INSERT INTO archive.recent_hourly_prefix_shortlist VALUES
           (0,'one','a.test',1,10,'/alpha',8,false,false),
           (0,'one','a.test',1,10,'/beta',5,false,false),
           (0,'one','a.test',1,10,NULL,1,false,false),
           (86400,'one','a.test',1,20,NULL,2,false,false);",
    )?;
    let shortlist = |watermark| {
        stage_page_shortlist(
            &lake,
            "one",
            &host_filter(&["a.test"]),
            watermark,
            (0, 172800),
            1,
            2,
        )
    };
    assert!(!shortlist(9)?);
    assert!(shortlist(20)?);
    lake.execute_batch("DROP TABLE report_page_shortlist")?;
    // Individually both fragments are below the cutoff, but together they tie it.
    lake.execute_batch(
        "UPDATE archive.recent_hourly_prefix_shortlist SET pageviews = 4 WHERE bucket = 86400",
    )?;
    assert!(!shortlist(20)?);
    lake.execute_batch(
        "UPDATE archive.recent_hourly_prefix_shortlist SET pageviews = 2, has_visitor = true
         WHERE bucket = 86400",
    )?;
    assert!(!shortlist(20)?);
    lake.execute_batch(
        "UPDATE archive.recent_hourly_prefix_shortlist SET has_visitor = false, has_session = true
         WHERE bucket = 86400",
    )?;
    assert!(!shortlist(20)?);
    Ok(())
}

#[test]
fn hourly_report_scope_keeps_partial_hours_and_checks_the_watermark() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch("ATTACH ':memory:' AS archive")?;
    lake.execute_batch(
        &include_str!("../archive/sql/schema/recent_summary_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "INSERT INTO archive.recent_hourly_counts VALUES
            (0,'one','a.test',8,4,4,5,8,NULL,NULL),
            (3600,'one','a.test',18,10,6,9,18,11,15),
            (3600,'one','b.test',18,50,50,9,18,9,18),
            (7200,'one','a.test',23,4,4,20,23,NULL,NULL);",
    )?;
    let range = serde_json::from_str::<crate::reporting::ReportQuery>(
        r#"{"from":"1970-01-01T00:01:00Z","to":"1970-01-01T02:01:00Z"}"#,
    )?
    .range()
    .unwrap();
    let complete = range.complete_hours(0);
    let scope_at = |watermark| {
        load_hourly_report_scope(
            &lake,
            "one",
            &host_filter(&["a.test"]),
            range,
            watermark,
            5,
            complete,
        )
    };
    assert_eq!(scope_at(22)?.partial, (Some(5), Some(8)));
    let scope = scope_at(23)?;
    assert_eq!(scope.pageviews, 6);
    assert_eq!(scope.partial, (Some(5), Some(23)));
    assert_eq!(scope.visitors, (Some(11), Some(15)));
    assert_eq!(
        sequence_filter(scope.first, scope.partial),
        "(seq < 5 OR seq BETWEEN 5 AND 23)"
    );
    Ok(())
}

#[test]
fn threshold_uses_scoped_whole_hours_raw_edges_and_pending_pageviews() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR);
         CREATE TEMP TABLE report_tail (name VARCHAR);
         INSERT INTO archive.events VALUES
             (1,'one','a.test',200,'pageview'), (2,'one','a.test',201,'pageview'),
             (3,'one','a.test',3601,'pageview'), (4,'one','a.test',3610,'pageview'),
             (5,'one','b.test',3601,'pageview'), (6,'other','a.test',3601,'pageview'),
             (7,'one','a.test',3601,'signup'), (9,'one','a.test',3601,'pageview');
         ALTER TABLE archive.events ADD COLUMN received_day DATE DEFAULT DATE '1970-01-01';",
    )?;
    lake.execute_batch(
        &include_str!("../archive/sql/schema/recent_summary_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "INSERT INTO archive.recent_hourly_counts VALUES
             (0,'one','a.test',2,300000,249997,2,2,NULL,NULL),
             (0,'one','a.test',9,100,100,9,9,NULL,NULL);
         INSERT INTO report_tail VALUES ('signup');",
    )?;
    let count = |first: Option<i64>| -> duckdb::Result<i64> {
        lake.query_row(
            &metric_sql(include_str!("pageview_count.sql")),
            duckdb::params!["one", &host_filter(&["a.test"]), 0, 3610, 8, first, 0, 3600],
            |row| row.get(0),
        )
    };
    assert_eq!(count(None)?, 3);
    for (pageviews, accuracy) in [(249999, "exact"), (250000, "exact"), (250001, "estimated")] {
        assert_eq!(count(Some(2))?, pageviews);
        assert_eq!(
            serde_json::to_value(VisitorAccuracy::for_pageviews(pageviews))?,
            accuracy
        );
        lake.execute("INSERT INTO report_tail VALUES ('pageview')", [])?;
    }
    Ok(())
}

fn archive_fixture(lake: &duckdb::Connection) -> Result<()> {
    lake.execute_batch(
        "ATTACH ':memory:' AS archive;
         CREATE TEMP TABLE fixture (seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR,
            name VARCHAR, received_second BIGINT, details VARCHAR);
         CREATE TEMP TABLE report_tail (seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);",
    )?;
    lake.execute_batch(include_str!("../archive/sql/schema/retention_schema.sql"))?;
    lake.execute_batch(
        &include_str!("../archive/sql/schema/recent_breakdown_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    Ok(())
}

fn ingest_fixture(lake: &duckdb::Connection) -> Result<()> {
    lake.execute_batch("CREATE TEMP TABLE stage AS SELECT *, uuid() AS event_id FROM fixture")?;
    lake.execute_batch(include_str!("../archive/sql/ingest/archive_events.sql"))?;
    lake.execute_batch("CREATE TABLE archive.events AS SELECT * FROM batch")?;
    Ok(())
}

#[test]
fn breakdown_fragments_preserve_distinct_visitors_and_session_edges() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    archive_fixture(&lake)?;
    lake.execute_batch(
        "INSERT INTO fixture VALUES
            (1,'one','example.com','/first','pageview',100,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
            (2,'one','example.com','/shared','pageview',150,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1','source','Direct')),
            (3,'one','example.com','/shared','pageview',86401,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1','source','Direct')),
            (4,'one','example.com','/edge','pageview',86410,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
            (5,'one','example.com','/outside','pageview',86500,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
            (6,'one','example.com','/edge','signup',86415,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
            (7,'other','other.test','/private','pageview',100,NULL),
            (9,'one','alias.test','/shared','pageview',150,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee')),
            (10,'one','alias.test','/shared','pageview',151,NULL);
         INSERT INTO report_tail VALUES
            (8,'example.com','/pending','pageview',json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1'));",
    )?;
    ingest_fixture(&lake)?;
    let counts_sql = &crate::reporting::sql::summary_counts(
        include_str!("../archive/sql/summaries/recent_breakdown_events.sql"),
        include_str!("../archive/sql/summaries/recent_breakdown_counts.sql"),
    );
    for (start, end) in [(2_i64, 3_i64), (4, 10)] {
        lake.execute("DELETE FROM batch", [])?;
        lake.execute(
            "INSERT INTO batch SELECT * FROM archive.events WHERE seq BETWEEN ? AND ?",
            [start, end],
        )?;
        lake.execute(counts_sql, [end])?;
        lake.execute(
            &metric_sql(include_str!(
                "../archive/sql/summaries/recent_session_pages.sql"
            )),
            [end],
        )?;
    }
    let read = |sql: &str, first: Option<i64>, end: i64, whole_end: i64| -> Result<_> {
        let mut query = lake.prepare(sql)?;
        let mut rows = query.query(duckdb::params![
            "one",
            &host_filter(&["example.com", "alias.test"]),
            0_i64,
            end,
            10_i64,
            100_i64,
            false,
            "[]",
            first,
            0_i64,
            whole_end
        ])?;
        let mut report = BTreeMap::<(String, String), (i64, Option<i64>)>::new();
        while let Some(row) = rows.next()? {
            report.insert((row.get(0)?, row.get(1)?), (row.get(3)?, row.get(4)?));
        }
        Ok(report)
    };
    for (end, whole_end) in [(86_420, 86_400), (172_800, 172_800)] {
        let summarized = read(VisitorAccuracy::Exact.sql(), Some(2), end, whole_end)?;
        assert_eq!(
            summarized,
            read(VisitorAccuracy::Exact.sql(), None, end, whole_end)?
        );
        for dimension in [
            Dimension::Pages,
            Dimension::EntryPages,
            Dimension::ExitPages,
            Dimension::Sources,
            Dimension::Events,
        ] {
            for measure in [Measure::Visitors, Measure::Count] {
                let sql = report_sql(Section::Single(dimension), measure, VisitorAccuracy::Exact);
                let scoped = read(&sql, Some(2), end, whole_end)?;
                let expected = summarized
                    .iter()
                    .filter(|((name, _), _)| name == dimension.column().0)
                    .map(|(key, (total, visitors))| {
                        (
                            key.clone(),
                            (
                                *total,
                                if measure == Measure::Count {
                                    None
                                } else {
                                    *visitors
                                },
                            ),
                        )
                    })
                    .collect();
                assert_eq!(scoped, expected, "{dimension:?} {measure:?}");
            }
        }
        let estimated = read(VisitorAccuracy::Estimated.sql(), Some(2), end, whole_end)?;
        assert_eq!(estimated[&("pages".into(), "/shared".into())], (4, Some(2)));
        assert_eq!(
            summarized[&("pages".into(), "/shared".into())],
            (4, Some(2))
        );
        for (dimension, label) in [
            ("entry_pages", "/first"),
            ("exit_pages", "/pending"),
            ("events", "signup"),
        ] {
            let key = (dimension.into(), label.into());
            assert_eq!(summarized[&key], (1, None));
            assert_eq!(estimated[&key], (1, None));
        }
    }
    Ok(())
}

#[test]
fn prefix_pruning_preserves_count_ties_and_visitor_rankings() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    archive_fixture(&lake)?;
    lake.execute_batch(
        "INSERT INTO fixture
         SELECT seq, 'one', 'a.test', path, 'pageview', 100, details
         FROM (VALUES
            (1, '/aaa', NULL), (2, '/aaa', NULL),
            (3, '/bbb', NULL), (4, '/bbb', NULL),
            (5, '/ccccccccccccccc-one', NULL), (6, '/ccccccccccccccc-two', NULL),
            (7, '/zz-visitor', '{\"visitor_id\":\"00000000-0000-0000-0000-000000000001\",\"session_id\":\"1\"}'),
            (8, '/zz-visitor', '{\"visitor_id\":\"00000000-0000-0000-0000-000000000002\",\"session_id\":\"2\"}'),
            (9, '/discard', NULL), (10, '/ddddddddddddddd-later', NULL)
         ) t(seq, path, details);
         INSERT INTO report_tail VALUES (12,'a.test','/pending','signup',NULL), (11,'a.test','/pending','pageview','{\"visitor_id\":\"00000000-0000-0000-0000-000000000003\",\"session_id\":\"1\"}');",
    )?;
    ingest_fixture(&lake)?;
    lake.execute_batch(
        &include_str!("../archive/sql/schema/recent_page_prefix_schema.sql")
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "CREATE TEMP VIEW page_prefix_events AS
         SELECT seq,site,host,0::BIGINT AS bucket,path,name,
                visitor_id AS visitor, session_id
         FROM archive.events",
    )?;
    lake.execute(
        &metric_sql(concat!(
            "CREATE TEMP TABLE page_prefix_batch AS ",
            include_str!("../archive/sql/summaries/recent_page_prefixes.sql")
        )),
        [10_i64],
    )?;
    lake.execute_batch(include_str!(
        "../archive/sql/summaries/store_page_prefixes.sql"
    ))?;

    lake.execute_batch(
        "CREATE TEMP VIEW report_ranked_archive_events AS SELECT * FROM archive.events",
    )?;
    let read = |sql: &str| -> Result<_> {
        let mut query = lake.prepare(sql)?;
        let mut rows = query.query(duckdb::params![
            "one",
            &host_filter(&["a.test"]),
            0_i64,
            172800_i64,
            10_i64,
            2_i64,
            false,
            "[]",
            None::<i64>,
            0_i64,
            172800_i64,
        ])?;
        let mut report = Vec::<(String, String, i64, Option<i64>)>::new();
        while let Some(row) = rows.next()? {
            report.push((row.get(0)?, row.get(1)?, row.get(3)?, row.get(4)?));
        }
        Ok(report)
    };

    for (measure, first_prefix) in [
        (Measure::Visitors, None),
        (Measure::Count, None),
        (Measure::Visitors, Some(1_i64)),
        (Measure::Count, Some(1_i64)),
    ] {
        lake.execute_batch(
            "DROP TABLE IF EXISTS report_page_prefixes;
                            DROP TABLE IF EXISTS report_page_prefix_fragments;
                            DROP TABLE IF EXISTS report_ranked_event_paths;
                            DROP TABLE IF EXISTS report_short_page_totals;",
        )?;
        lake.execute_batch(CREATE_PAGE_PREFIX_FRAGMENTS_SQL)?;
        if let Some(first) = first_prefix {
            lake.execute(
                ROLLED_PAGE_PREFIXES_SQL,
                duckdb::params![
                    "one",
                    &host_filter(&["a.test"]),
                    0_i64,
                    172800_i64,
                    10_i64,
                    false,
                    measure == Measure::Visitors,
                    true,
                    first,
                ],
            )?;
        }
        for (first, last) in [(1_i64, 5_i64), (6, 12)] {
            lake.execute(
                &metric_sql(&PAGE_PREFIX_FRAGMENT_SQL),
                duckdb::params![
                    "one",
                    &host_filter(&["a.test"]),
                    0_i64,
                    172800_i64,
                    10_i64,
                    None::<i64>,
                    0_i64,
                    172800_i64,
                    measure == Measure::Visitors,
                    first,
                    last,
                    false,
                    first_prefix,
                ],
            )?;
        }
        lake.execute(
            PAGE_PREFIXES_SQL,
            duckdb::params![
                "one",
                &host_filter(&["a.test"]),
                0_i64,
                172800_i64,
                10_i64,
                2_i64,
                false,
                None::<i64>,
                0_i64,
                172800_i64,
            ],
        )?;
        lake.execute_batch(SHORT_PAGE_TOTALS_SQL)?;
        assert_eq!(
            lake.query_row(
                "SELECT total FROM report_short_page_totals WHERE label = '/aaa'",
                [],
                |row| row.get::<_, i64>(0),
            )?,
            2
        );
        lake.execute_batch(CREATE_RANKED_EVENT_PATHS_SQL)?;
        lake.execute(
            &metric_sql(&RANKED_EVENT_PATHS_SQL),
            duckdb::params![
                "one",
                &host_filter(&["a.test"]),
                0_i64,
                172800_i64,
                10_i64,
                None::<i64>,
                0_i64,
                172800_i64,
                1_i64,
                11_i64,
                false,
            ],
        )?;
        let kept = lake.query_row(
            "SELECT count(*) FROM report_page_prefixes WHERE prefix = '/discard'",
            [],
            |row| row.get::<_, i64>(0),
        )?;
        assert_eq!(kept, 0);

        for section in [Section::All, Section::Single(Dimension::Pages)] {
            let plain = report_sql(section, measure, VisitorAccuracy::Estimated);
            let pruned = report_sql_with_page_prefixes(
                section,
                measure,
                VisitorAccuracy::Estimated,
                ReportPaths::Prefetched,
            );
            assert_eq!(read(&pruned)?, read(&plain)?, "{section:?} {measure:?}");
        }
    }
    lake.execute_batch(
        "DELETE FROM report_tail WHERE name = 'pageview';
         DROP TABLE report_ranked_event_paths;
         DROP TABLE report_short_page_totals;
         CREATE TEMP TABLE report_short_page_totals AS
         SELECT path AS label, count(*) AS total
         FROM archive.events WHERE length(path) <= 16 GROUP BY path;",
    )?;
    for section in [Section::All, Section::Single(Dimension::Pages)] {
        for measure in [Measure::Visitors, Measure::Count] {
            let plain = report_sql(section, measure, VisitorAccuracy::Estimated);
            let shortlisted = report_sql_with_page_prefixes(
                section,
                measure,
                VisitorAccuracy::Estimated,
                ReportPaths::Shortlist,
            );
            assert_eq!(
                read(&shortlisted)?,
                read(&plain)?,
                "{section:?} {measure:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn referrer_counts_and_partial_coverage_survive_rollups() -> Result<()> {
    let lake = duckdb::Connection::open_in_memory()?;
    archive_fixture(&lake)?;
    lake.execute_batch(
        "INSERT INTO fixture VALUES
            (1,'one','example.com','/','pageview',1,'{\"source\":\"Google\",\"referrer_host\":\"www.google.de\",\"referrer_host_recorded\":true}'),
            (2,'one','example.com','/','pageview',2,'{\"source\":\"Direct\",\"referrer_host_recorded\":true}'),
            (3,'one','example.com','/','pageview',3,'{\"source\":\"Google\"}');"
    )?;
    ingest_fixture(&lake)?;
    // A historical rollup has pageview totals but no referrer coverage metadata.
    lake.execute_batch(
        "INSERT INTO archive.daily_counts VALUES
        (0,'one','example.com','pageviews','pageview',NULL,5),
        (0,'one','example.com','sources','Old source',NULL,5);",
    )?;
    let read = || -> Result<BTreeMap<(String, String), i64>> {
        let mut statement = lake.prepare(VisitorAccuracy::Exact.sql())?;
        let mut rows = statement.query(duckdb::params![
            "one",
            &host_filter(&["example.com"]),
            0_i64,
            86400_i64,
            3_i64,
            100_i64,
            true,
            "[]",
            None::<i64>,
            0_i64,
            86400_i64
        ])?;
        let mut result = BTreeMap::new();
        while let Some(row) = rows.next()? {
            result.insert((row.get(0)?, row.get(1)?), row.get(3)?);
        }
        Ok(result)
    };
    let before = read()?;
    assert_eq!(before[&("sources".into(), "Google".into())], 2);
    assert_eq!(before[&("referrers".into(), "www.google.de".into())], 1);
    assert_eq!(before[&("_referrer_coverage".into(), "recorded".into())], 2);
    assert_eq!(before[&("_referrer_total".into(), "pageview".into())], 8);
    lake.execute(
        &crate::reporting::sql::summary_counts(
            include_str!("../archive/sql/retention/retention_events.sql"),
            include_str!("../archive/sql/retention/retention_counts.sql"),
        ),
        duckdb::params![0_i64, 86400_i64],
    )?;
    lake.execute("DELETE FROM archive.events", [])?;
    assert_eq!(before, read()?);

    // A saved goal below the normal ranking cutoff still needs an exact count.
    lake.execute_batch(
        "INSERT INTO archive.daily_counts VALUES
        (0,'one','example.com','events','common',NULL,10),
        (0,'one','example.com','events','signup',NULL,2),
        (0,'one','example.com','events','other',NULL,3)",
    )?;
    let mut statement = lake.prepare(VisitorAccuracy::Exact.sql())?;
    let rows = statement.query_map(
        duckdb::params![
            "one",
            &host_filter(&["example.com"]),
            0_i64,
            86400_i64,
            3_i64,
            1_i64,
            true,
            r#"["signup"]"#,
            None::<i64>,
            0_i64,
            86400_i64
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(3)?,
            ))
        },
    )?;
    let mut events = Vec::new();
    for row in rows {
        let (dimension, label, count) = row?;
        if dimension == "events" {
            events.push((label, count));
        }
    }
    assert_eq!(events, vec![("common".into(), 10), ("signup".into(), 2)]);
    Ok(())
}

#[test]
fn resolves_presentation_metadata_without_changing_counts() {
    let mut report = Report {
        visitor_count_accuracy: VisitorAccuracy::Exact,
        funnel_limit_reached: false,
        funnels: vec![],
        funnel_raw_from: None,
        rolled_up: true,
        referrer_coverage: ReferrerCoverage::default(),
        sections: BTreeMap::from([(
            Dimension::Sources,
            vec![Row {
                label: "Google".into(),
                country: None,
                count: 42,
                visitors: None,
                icon_host: None,
            }],
        )]),
    };
    report.resolve_source_icons(|_| Some("google.com".into()));
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["sections"]["sources"][0]["icon_host"], "google.com");
    assert_eq!(json["sections"]["sources"][0]["count"], 42);
    assert_eq!(json["sections"]["sources"][0]["label"], "Google");
}

#[test]
fn pending_pageview_crosses_estimate_threshold_without_recounting_hourly_pages() -> Result<()> {
    use crate::model::{Hostname, Sequence, SiteId, UnixSecond};

    let lake = duckdb::Connection::open_in_memory()?;
    archive_fixture(&lake)?;
    ingest_fixture(&lake)?;
    lake.execute_batch(
        &concat!(
            include_str!("../archive/sql/schema/recent_summary_schema.sql"),
            include_str!("../archive/sql/schema/recent_page_prefix_schema.sql")
        )
        .replace(" WITH (data_inlining_row_limit = 10)", ""),
    )?;
    lake.execute_batch(
        "INSERT INTO archive.recent_hourly_state VALUES (1);
         INSERT INTO archive.recent_hourly_counts VALUES
            (0,'one','a.test',250000,250000,250000,1,250000,NULL,NULL);
         INSERT INTO archive.recent_hourly_breakdowns VALUES
            (0,'one','a.test',250000,'pages','/a',NULL,250000);
         INSERT INTO archive.recent_hourly_page_prefixes VALUES
            (0,'one','a.test',1,250000,'/a',250000,true,false,false);
         INSERT INTO report_tail VALUES (250001,'a.test','/a','pageview',NULL);",
    )?;
    let report = ScopedReport {
        lake: &lake,
        scope: crate::reporting::SiteScope {
            site: SiteId::try_from("one".to_owned())?,
            hosts: vec![Hostname::try_from("a.test".to_owned())?],
        },
        range: Range {
            from: UnixSecond(0),
            to: UnixSecond(172800),
            interval: Default::default(),
        },
        hosts_json: r#"["a.test"]"#.into(),
        accepted: Sequence(250_001),
        archived: Sequence(250_000),
        watermark: Sequence(250_000),
        retention: crate::archive::Retention {
            before: 0,
            revision: 0,
        },
        rolled_up: false,
    };

    let result = compute(
        &report,
        &[],
        &[],
        (Section::Single(Dimension::Pages), Measure::Visitors),
    )?;
    assert_eq!(result.visitor_count_accuracy, VisitorAccuracy::Estimated);
    let pages = &result.sections[&Dimension::Pages];
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].label, "/a");
    assert_eq!(pages[0].count, 250_001);
    Ok(())
}
