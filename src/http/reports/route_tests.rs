use crate::{
    config::REALTIME_WINDOW_SECONDS,
    http::{configure_dashboard, test_support::TestState},
    model::{Hostname, SiteId, UnixSecond},
    spool,
};
use actix_web::{
    App,
    http::{StatusCode, header},
    test,
};
use anyhow::Result;
use serde_json::{Value, json};

const SITE: &str = "/api/v1/sites/one.test";
const DATES: &str = "from=2026-01-01&to=2026-01-02&interval=day";

#[actix_web::test]
async fn realtime_window_excludes_cutoff_and_future_events() -> Result<()> {
    let fixture = TestState::new()?;
    let db = spool::open(&fixture.state.spool_path)?;
    let now = 1_000;
    let cutoff = now - REALTIME_WINDOW_SECONDS;
    for (time, events) in [(cutoff, 100), (cutoff + 1, 2), (now, 3), (now + 1, 100)] {
        db.execute(
            "INSERT INTO live_counts (site, host, received_second, events, pageviews)
             VALUES ('one.test', 'one.test', ?1, ?2, ?2)",
            [time, events],
        )?;
    }
    let id = SiteId::try_from("one.test".to_owned())?;
    let host = Hostname::try_from("one.test".to_owned())?;
    assert_eq!(
        spool::realtime(
            &fixture.state.spool_path,
            &id,
            std::slice::from_ref(&host),
            UnixSecond(now)
        )?,
        vec![(host, 5, 5)],
    );
    Ok(())
}

#[actix_web::test]
async fn realtime_merges_aliases_and_excludes_other_sites() -> Result<()> {
    let fixture = TestState::new()?;
    let db = spool::open(&fixture.state.spool_path)?;
    db.execute(
        "INSERT INTO live_counts (site, host, received_second, events, pageviews) VALUES
         ('one.test', 'one.test', ?1, 2, 1),
         ('one.test', 'www.one.test', ?1, 3, 2),
         ('two.test', 'two.test', ?1, 100, 100)",
        [UnixSecond::now().0],
    )?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(|routes| configure_dashboard(routes, false, None, None)),
    )
    .await;
    for query in ["", "?host=www.one.test"] {
        let request = test::TestRequest::get()
            .uri(&format!("{SITE}/realtime{query}"))
            .to_request();
        let body: Value = test::call_and_read_body_json(&app, request).await;
        assert_eq!(
            body,
            json!({"site": "one.test", "window_seconds": REALTIME_WINDOW_SECONDS,
                   "events": 5, "pageviews": 3,
                   "hosts": [{"host": "one.test", "events": 5, "pageviews": 3}]}),
        );
    }

    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("{SITE}/realtime?host=two.test"))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], "UNKNOWN_SITE");
    Ok(())
}

#[actix_web::test]
async fn database_read_errors_return_report_specific_responses() -> Result<()> {
    let fixture = TestState::new()?;
    fixture
        .state
        .archive
        .connection()?
        .execute_batch("DROP TABLE archive.ingest_commits")?;
    let db = spool::open(&fixture.state.spool_path)?;
    db.execute_batch("DROP TABLE live_counts")?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(|routes| configure_dashboard(routes, false, None, None)),
    )
    .await;
    for (uri, code) in [
        (format!("{SITE}/realtime"), "REALTIME_UNAVAILABLE"),
        (format!("{SITE}/stats?{DATES}"), "STATS_UNAVAILABLE"),
        (format!("{SITE}/dashboard?{DATES}"), "DASHBOARD_UNAVAILABLE"),
        (
            format!("{SITE}/breakdowns?{DATES}"),
            "BREAKDOWNS_UNAVAILABLE",
        ),
        (format!("/api/v1/overview?{DATES}"), "OVERVIEW_UNAVAILABLE"),
    ] {
        let response =
            test::call_service(&app, test::TestRequest::get().uri(&uri).to_request()).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE, "{uri}");
        assert!(
            response.headers().contains_key(header::RETRY_AFTER),
            "{uri}"
        );
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body["code"], code, "{uri}");
    }
    Ok(())
}

#[actix_web::test]
async fn empty_reports_keep_their_json_shape() -> Result<()> {
    let fixture = TestState::new()?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(|routes| configure_dashboard(routes, false, None, None)),
    )
    .await;
    let stats: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri(&format!("{SITE}/stats?{DATES}"))
            .to_request(),
    )
    .await;
    let breakdowns: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri(&format!("{SITE}/breakdowns?{DATES}"))
            .to_request(),
    )
    .await;
    let dashboard: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri(&format!("{SITE}/dashboard?{DATES}"))
            .to_request(),
    )
    .await;
    let overview: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri(&format!("/api/v1/overview?{DATES}"))
            .to_request(),
    )
    .await;
    assert_eq!(stats["events"], 0);
    assert_eq!(stats["pageviews"], 0);
    assert_eq!(dashboard, json!({"stats": stats, "breakdowns": breakdowns}));
    assert_eq!(overview["reports"][0], stats);
    assert_eq!(
        overview["sites"][0],
        json!({"id": "one.test", "host": "one.test"})
    );
    Ok(())
}

#[actix_web::test]
async fn hourly_report_rejects_rolled_up_history() -> Result<()> {
    let fixture = TestState::new()?;
    fixture.state.archive.connection()?.execute_batch(
        "INSERT INTO archive.retention_state VALUES (86400, 1);
         INSERT INTO archive.daily_counts VALUES
             (0, 'one.test', 'one.test', 'pageviews', 'pageview', NULL, 3);",
    )?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(|routes| configure_dashboard(routes, false, None, None)),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!(
                "{SITE}/stats?from=1970-01-01&to=1970-01-02&interval=hour"
            ))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], "INVALID_RANGE");
    Ok(())
}

#[actix_web::test]
async fn report_endpoint_returns_retry_delay_when_no_worker_is_available() -> Result<()> {
    let fixture = TestState::new()?;
    let _slots: Vec<_> = (0..crate::config::REPORT_QUERY_SLOTS)
        .map(|_| fixture.state.reporting.try_report_slot().unwrap())
        .collect();
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(|routes| configure_dashboard(routes, false, None, None)),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("{SITE}/stats?{DATES}"))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response.headers().get(header::RETRY_AFTER).unwrap(),
        crate::config::RETRY_AFTER_SECONDS
    );
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], "REPORT_CAPACITY_REACHED");
    Ok(())
}
