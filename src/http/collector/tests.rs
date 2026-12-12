use crate::{
    config,
    http::{IngestRateLimit, configure_collector, test_support::TestState},
    model::UnixSecond,
    spool::Outcome,
    visitor::DailyKey,
};
use actix_web::{
    App,
    dev::ServiceResponse,
    http::{StatusCode, header},
    test,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{fs, num::NonZeroU32, sync::Arc, time::Duration};

const ORIGIN: &str = "https://one.test";
const PAGE: &str = "https://www.one.test/pricing";
const EVENT_ID: &str = "3fa85f64-5717-4562-b3fc-2c963f66afa6";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

fn event(domain: &str, page: &str) -> test::TestRequest {
    test::TestRequest::post()
        .uri("/api/event")
        .peer_addr("192.0.2.10:43210".parse().unwrap())
        .set_json(json!({
            "domain": domain,
            "name": "pageview",
            "url": page,
            "event_id": EVENT_ID,
        }))
}

async fn error(response: ServiceResponse, status: StatusCode, code: &str) -> Value {
    assert_eq!(response.status(), status);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], code);
    body
}

#[actix_web::test]
async fn invalid_events_stop_before_the_spool() -> Result<()> {
    let fixture = TestState::new()?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    let long_path = format!("{ORIGIN}/{}", "x".repeat(config::MAX_PAGE_PATH_BYTES));
    for (domain, page, reason) in [
        ("one.test", "ftp://one.test/", "without credentials"),
        ("one.test", "https://user@one.test/", "without credentials"),
        ("one.test", "http://127.0.0.1/", "invalid page hostname"),
        ("unknown.test", PAGE, "unknown tracking domain"),
        ("one.test", "https://two.test/", "outside the tracking site"),
        ("one.test", &long_path, "page path exceeds"),
    ] {
        let response = tokio::time::timeout(
            REQUEST_TIMEOUT,
            test::call_service(&app, event(domain, page).to_request()),
        )
        .await?;
        let body = error(response, StatusCode::BAD_REQUEST, "INVALID_EVENT").await;
        assert!(body["error"].as_str().unwrap().contains(reason), "{body}");
    }
    assert!(fixture.receiver.is_empty());
    Ok(())
}

#[actix_web::test]
async fn preflight_returns_cors_headers_only_for_a_single_registered_origin() -> Result<()> {
    let fixture = TestState::configure(|state| {
        state.cors_max_age = Some(120);
        Ok(())
    })?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    let preflight = || {
        test::TestRequest::default()
            .method(actix_web::http::Method::OPTIONS)
            .uri("/api/event")
            .insert_header((header::ACCESS_CONTROL_REQUEST_METHOD, "POST"))
    };
    let response = test::call_service(
        &app,
        preflight()
            .insert_header((header::ORIGIN, ORIGIN))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    for (name, value) in [
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, ORIGIN),
        (header::ACCESS_CONTROL_ALLOW_METHODS, "POST"),
        (header::ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type"),
        (header::ACCESS_CONTROL_MAX_AGE, "120"),
        (header::VARY, "Origin"),
    ] {
        assert_eq!(response.headers().get(name).unwrap(), value);
    }
    for request in [
        preflight().insert_header((header::ORIGIN, "https://unknown.test")),
        preflight()
            .insert_header((header::ORIGIN, ORIGIN))
            .append_header((header::ORIGIN, "https://two.test")),
    ] {
        let response = test::call_service(&app, request.to_request()).await;
        assert_eq!(response.headers().get(header::VARY).unwrap(), "Origin");
        assert!(
            !response
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        );
        error(response, StatusCode::FORBIDDEN, "ORIGIN_FORBIDDEN").await;
    }
    Ok(())
}

#[actix_web::test]
async fn registered_origin_from_a_different_site_cannot_submit_an_event() -> Result<()> {
    let fixture = TestState::new()?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    let response = tokio::time::timeout(
        REQUEST_TIMEOUT,
        test::call_service(
            &app,
            event("one.test", PAGE)
                .insert_header((header::ORIGIN, "https://two.test"))
                .to_request(),
        ),
    )
    .await?;
    error(response, StatusCode::FORBIDDEN, "ORIGIN_FORBIDDEN").await;
    assert!(fixture.receiver.is_empty());
    Ok(())
}

#[actix_web::test]
async fn ignored_ips_skip_the_spool_and_rate_limits_expose_retry_after() -> Result<()> {
    let fixture = TestState::configure(|state| {
        state.ignore_ips = vec!["192.0.2.0/24".parse()?];
        state.ingest_rate_limit = IngestRateLimit::new(1, NonZeroU32::MIN);
        Ok(())
    })?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    for _ in 0..2 {
        let response = tokio::time::timeout(
            REQUEST_TIMEOUT,
            test::call_service(&app, event("one.test", PAGE).to_request()),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    // Close admission so the first request can hit the quota without awaiting a writer.
    fixture.state.ingest.close();
    let request = || {
        event("one.test", PAGE)
            .peer_addr("198.51.100.10:43210".parse().unwrap())
            .insert_header((header::ORIGIN, ORIGIN))
            .to_request()
    };
    let response = test::call_service(&app, request()).await;
    error(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        "COLLECTOR_UNAVAILABLE",
    )
    .await;
    let response = test::call_service(&app, request()).await;
    assert_eq!(response.headers().get(header::RETRY_AFTER).unwrap(), "1");
    assert_eq!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
            .unwrap(),
        "Retry-After"
    );
    assert_eq!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        ORIGIN
    );
    error(
        response,
        StatusCode::TOO_MANY_REQUESTS,
        "INGEST_RATE_LIMITED",
    )
    .await;
    assert!(fixture.receiver.is_empty());
    Ok(())
}

#[actix_web::test]
async fn collector_maps_spool_outcomes_and_canonicalizes_the_page_hostname() -> Result<()> {
    let mut fixture = TestState::new()?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    for (outcome, status, expected_code) in [
        (Some(Outcome::Stored), StatusCode::ACCEPTED, ""),
        (Some(Outcome::Duplicate), StatusCode::ACCEPTED, ""),
        (
            Some(Outcome::Conflict),
            StatusCode::CONFLICT,
            "DUPLICATE_EVENT_CONFLICT",
        ),
        (
            Some(Outcome::Unavailable),
            StatusCode::SERVICE_UNAVAILABLE,
            "COLLECTOR_AT_CAPACITY",
        ),
        (
            None,
            StatusCode::SERVICE_UNAVAILABLE,
            "COLLECTOR_AT_CAPACITY",
        ),
    ] {
        let request = event("one.test", PAGE).insert_header((header::ORIGIN, ORIGIN));
        let duplicate = matches!(outcome, Some(Outcome::Duplicate));
        let (response, handled) = tokio::time::timeout(REQUEST_TIMEOUT, async {
            tokio::join!(test::call_service(&app, request.to_request()), async {
                let submission = fixture.receiver.recv().await.context("receive event")?;
                assert_eq!(submission.event.host.as_str(), "one.test");
                assert_eq!(submission.event.site.as_str(), "one.test");
                assert_eq!(submission.event.path, "/pricing");
                if let Some(outcome) = outcome {
                    submission
                        .reply
                        .send(outcome)
                        .expect("return spool outcome");
                }
                Ok::<_, anyhow::Error>(())
            })
        })
        .await?;
        handled?;
        assert_eq!(
            response
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            ORIGIN
        );
        if status == StatusCode::ACCEPTED {
            assert_eq!(response.status(), status);
            let body: Value = test::read_body_json(response).await;
            assert_eq!(body, json!({"event_id": EVENT_ID, "duplicate": duplicate}));
        } else {
            error(response, status, expected_code).await;
        }
    }
    Ok(())
}

#[actix_web::test]
async fn a_full_open_spool_reports_capacity_and_retry_delay() -> Result<()> {
    let mut fixture = TestState::new()?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    let (first, checked) = tokio::time::timeout(REQUEST_TIMEOUT, async {
        tokio::join!(
            test::call_service(&app, event("one.test", PAGE).to_request()),
            async {
                let pending = fixture.receiver.recv().await.context("receive event")?;
                // Refill the single queue slot while the first request waits for its reply.
                assert!(fixture.state.ingest.try_send(pending));
                let response = test::call_service(&app, event("one.test", PAGE).to_request()).await;
                assert_eq!(
                    response.headers().get(header::RETRY_AFTER).unwrap(),
                    config::RETRY_AFTER_SECONDS
                );
                error(
                    response,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "COLLECTOR_AT_CAPACITY",
                )
                .await;
                fixture
                    .receiver
                    .try_recv()?
                    .reply
                    .send(Outcome::Stored)
                    .expect("accept first event");
                Ok::<_, anyhow::Error>(())
            }
        )
    })
    .await?;
    checked?;
    assert_eq!(first.status(), StatusCode::ACCEPTED);
    Ok(())
}

#[actix_web::test]
async fn collector_returns_a_retryable_error_when_the_daily_key_cannot_rotate() -> Result<()> {
    let fixture = TestState::configure(|state| {
        let directory = state
            .spool_path
            .parent()
            .context("find fixture directory")?
            .join("old-key");
        fs::create_dir(&directory)?;
        state.daily_visitor_key = Arc::new(DailyKey::load(&directory, UnixSecond(1))?);
        fs::create_dir(
            directory
                .join(config::VISITOR_KEY_FILE)
                .with_extension("next"),
        )?;
        Ok(())
    })?;
    let app = test::init_service(
        App::new()
            .app_data(fixture.state.clone())
            .configure(configure_collector),
    )
    .await;
    let request = event("one.test", PAGE)
        .insert_header((header::USER_AGENT, "Bucketstream test client"))
        .to_request();
    let response = tokio::time::timeout(REQUEST_TIMEOUT, test::call_service(&app, request)).await?;
    assert_eq!(
        response.headers().get(header::RETRY_AFTER).unwrap(),
        config::RETRY_AFTER_SECONDS
    );
    error(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        "VISITOR_KEY_UNAVAILABLE",
    )
    .await;
    assert!(fixture.receiver.is_empty());
    Ok(())
}
