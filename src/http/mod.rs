//! HTTP boundaries shared by the collector and dashboard listeners.

mod collector;
mod ingest_rate_limit;
mod report_cache;
mod reports;
mod sites;

use crate::{
    archive, config, reporting::service::ReportingService, site_manifest, spool, telemetry, visitor,
};
use actix_web::{
    HttpResponse, ResponseError,
    error::InternalError,
    http::{StatusCode, header},
    middleware::DefaultHeaders,
    web,
};
use collector::{admit_ingest, browser_origin, ingest, ingest_preflight, tracker};
pub(crate) use ingest_rate_limit::IngestRateLimit;
use ip_network::IpNetwork;
use reports::{
    historical_breakdowns, historical_dashboard, historical_overview, historical_stats, realtime,
};
use serde::Serialize;
use sites::{create_site, list_sites, readiness};
use std::{fs, path::PathBuf, sync::Arc};

type ApiResult = Result<HttpResponse, actix_web::Error>;

pub(crate) struct State {
    pub(crate) report_cache: report_cache::ReportCache,
    pub(crate) sites: site_manifest::Registry,
    pub(crate) spool_path: PathBuf,
    pub(crate) readiness_slots: std::sync::Arc<tokio::sync::Semaphore>,
    pub(crate) ingest: spool::Ingest,
    pub(crate) ignore_ips: Vec<IpNetwork>,
    pub(crate) cors_max_age: Option<u32>,
    pub(crate) ingest_rate_limit: IngestRateLimit,
    pub(crate) archive: Arc<archive::Archive>,
    pub(crate) reporting: ReportingService,
    pub(crate) telemetry: telemetry::Collector,
    pub(crate) daily_visitor_key: Arc<visitor::DailyKey>,
    pub(crate) _process_lock: Arc<fs::File>,
}

#[derive(Serialize)]
struct ApiError<'a> {
    error: &'a str,
}

fn json_error(status: StatusCode, message: &str) -> HttpResponse {
    let mut response = HttpResponse::build(status);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response.insert_header((header::RETRY_AFTER, config::RETRY_AFTER_SECONDS));
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        response.insert_header((header::RETRY_AFTER, "30"));
    }
    response.json(ApiError { error: message })
}

/// Registers the public collector routes and their request limits.
pub(crate) fn configure_collector(routes: &mut web::ServiceConfig) {
    routes
        .app_data(
            web::JsonConfig::default()
                .limit(config::MAX_JSON_BODY_BYTES)
                .content_type(|kind| {
                    kind.type_().as_str() == "text" && kind.subtype().as_str() == "plain"
                })
                .error_handler(|error, _| {
                    let response = json_error(error.status_code(), "invalid event request");
                    InternalError::from_response(error, response).into()
                }),
        )
        .route("/healthz", web::get().to(HttpResponse::NoContent))
        .route("/readyz", web::get().to(readiness))
        .route("/tracker.js", web::get().to(tracker))
        .service(
            web::resource("/api/event")
                .wrap(actix_web::middleware::from_fn(admit_ingest))
                .wrap(actix_web::middleware::from_fn(browser_origin))
                .route(web::post().to(ingest))
                .route(
                    web::route()
                        .method(actix_web::http::Method::OPTIONS)
                        .to(ingest_preflight),
                ),
        );
}

fn admin_json(limit: usize) -> web::JsonConfig {
    web::JsonConfig::default()
        .limit(limit)
        .error_handler(|error, _| {
            let status = error.status_code();
            let message = if status == StatusCode::PAYLOAD_TOO_LARGE {
                "site settings request is too large"
            } else {
                "invalid site settings; check names, step types, and fields"
            };
            InternalError::from_response(error, json_error(status, message)).into()
        })
}

/// Registers dashboard APIs, reserving API paths before any static fallback.
pub(crate) fn configure_dashboard(
    routes: &mut web::ServiceConfig,
    site_admin: bool,
    public_collector_url: Option<&str>,
    favicon_url: Option<&str>,
) {
    #[derive(Serialize)]
    struct TrackingSetup {
        collector_url: Option<String>,
    }

    let collector_url = public_collector_url.map(str::to_owned);
    let favicon_url = favicon_url.map(str::to_owned);
    routes.service(
        web::scope("/api/v1")
            .wrap(DefaultHeaders::new().add((header::CACHE_CONTROL, "private, no-store")))
            .route(
                "/tracking-setup",
                web::get().to(move || {
                    let collector_url = collector_url.clone();
                    async move { web::Json(TrackingSetup { collector_url }) }
                }),
            )
            .route(
                "/favicon-config",
                web::get().to(move || {
                    let favicon_url = favicon_url.clone();
                    async move { web::Json(serde_json::json!({ "favicon_url": favicon_url })) }
                }),
            )
            .route("/sites", web::get().to(list_sites))
            .route("/overview", web::get().to(historical_overview))
            .route("/sites/{site}/realtime", web::get().to(realtime))
            .route(
                "/sites/{site}/dashboard",
                web::get().to(historical_dashboard),
            )
            .route("/sites/{site}/stats", web::get().to(historical_stats))
            .route(
                "/sites/{site}/breakdowns",
                web::get().to(historical_breakdowns),
            ),
    );
    if site_admin {
        routes.service(
            web::scope("/api/admin")
                .wrap(actix_web::middleware::from_fn(sites::admit_write))
                .app_data(admin_json(config::MAX_JSON_BODY_BYTES))
                .wrap(DefaultHeaders::new().add((header::CACHE_CONTROL, "private, no-store")))
                .route("/sites", web::get().to(sites::admin_readiness))
                .route("/sites", web::post().to(create_site))
                .service(
                    web::resource("/sites/{site}/funnels")
                        .app_data(admin_json(256 * 1024))
                        .route(web::put().to(sites::set_funnel)),
                )
                .route("/sites/{site}/goals", web::put().to(sites::set_goal)),
        );
    }
    // Reserve the collector paths and unknown API paths before the static fallback.
    routes
        .service(web::scope("/api").default_service(web::to(HttpResponse::NotFound)))
        .service(web::resource("/tracker.js").to(HttpResponse::NotFound));
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{App, test};

    #[actix_web::test]
    async fn admin_writes_check_admission_before_body_extraction() {
        let slots = web::Data::new(tokio::sync::Semaphore::new(1));
        let app = test::init_service(
            App::new()
                .app_data(slots.clone())
                .configure(|routes| configure_dashboard(routes, true, None, None)),
        )
        .await;
        let permit = slots.acquire().await.unwrap();
        let write = || {
            test::TestRequest::put()
                .uri("/api/admin/sites/one/funnels")
                .insert_header((header::CONTENT_TYPE, "application/json"))
                .set_payload("{")
        };
        let denied = test::call_service(&app, write().to_request()).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let busy = test::call_service(
            &app,
            write()
                .insert_header(("X-Bucketstream-Admin", "1"))
                .to_request(),
        )
        .await;
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(busy.headers().contains_key(header::RETRY_AFTER));
        drop(permit);
        // Use an endpoint without State so normal JSON extraction can run in isolation.
        let healthy = test::init_service(
            App::new()
                .app_data(slots.clone())
                .wrap(actix_web::middleware::from_fn(sites::admit_write))
                .route(
                    "/",
                    web::put().to(|_: web::Json<serde_json::Value>| async {
                        HttpResponse::NoContent().finish()
                    }),
                ),
        )
        .await;
        let ok = test::call_service(
            &healthy,
            test::TestRequest::put()
                .uri("/")
                .insert_header(("X-Bucketstream-Admin", "1"))
                .set_json(serde_json::json!({}))
                .to_request(),
        )
        .await;
        assert_eq!(ok.status(), StatusCode::NO_CONTENT);
        assert_eq!(slots.available_permits(), 1);
    }

    #[actix_web::test]
    async fn tracking_setup_returns_the_configured_origin_or_null() {
        for origin in [None, Some("https://collect.example.com")] {
            let app = test::init_service(
                App::new().configure(|routes| configure_dashboard(routes, false, origin, None)),
            )
            .await;
            let request = test::TestRequest::get()
                .uri("/api/v1/tracking-setup")
                .to_request();
            let body: serde_json::Value = test::call_and_read_body_json(&app, request).await;
            assert_eq!(body, serde_json::json!({"collector_url": origin}));
        }
    }

    #[actix_web::test]
    async fn favicon_config_distinguishes_enabled_and_disabled_providers() {
        for favicon_url in [None, Some("https://icons.example.com/{{domain}}")] {
            let app = test::init_service(
                App::new()
                    .configure(|routes| configure_dashboard(routes, false, None, favicon_url)),
            )
            .await;
            let request = test::TestRequest::get()
                .uri("/api/v1/favicon-config")
                .to_request();
            let body: serde_json::Value = test::call_and_read_body_json(&app, request).await;
            assert_eq!(body, serde_json::json!({"favicon_url": favicon_url}));
        }
    }

    #[actix_web::test]
    async fn prometheus_endpoint_is_not_registered_on_public_listeners() {
        let collector = test::init_service(App::new().configure(configure_collector)).await;
        let dashboard = test::init_service(
            App::new().configure(|routes| configure_dashboard(routes, false, None, None)),
        )
        .await;
        let response = test::call_service(
            &collector,
            test::TestRequest::get().uri("/metrics").to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = test::call_service(
            &dashboard,
            test::TestRequest::get().uri("/metrics").to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[actix_web::test]
    async fn collector_rejects_opaque_origins_before_extracting_the_body() {
        let app = test::init_service(App::new().configure(configure_collector)).await;
        for method in [
            actix_web::http::Method::OPTIONS,
            actix_web::http::Method::POST,
        ] {
            let request = test::TestRequest::default()
                .method(method)
                .uri("/api/event")
                .insert_header((header::ORIGIN, "null"))
                .to_request();
            let response = test::call_service(&app, request).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(
                !response
                    .headers()
                    .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            );
            assert_eq!(response.headers().get(header::VARY).unwrap(), "Origin");
        }
    }

    #[actix_web::test]
    async fn collector_serves_tracker_with_cache_policy() {
        let app = test::init_service(App::new().configure(configure_collector)).await;
        let request = test::TestRequest::get().uri("/tracker.js").to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            config::TRACKER_CACHE_CONTROL
        );
        assert_eq!(
            test::read_body(response).await.as_ref(),
            include_bytes!("../../web/public/tracker.js")
        );
    }

    #[actix_web::test]
    async fn dashboard_reserves_collector_paths_before_static_fallback() {
        let app = test::init_service(
            App::new()
                .configure(|routes| configure_dashboard(routes, false, None, None))
                .service(actix_files::Files::new("/", "web/public")),
        )
        .await;
        // The tracker exists in web/public but must never be served by the dashboard.
        for path in ["/tracker.js", "/api/event", "/api/admin/sites"] {
            let request = test::TestRequest::get().uri(path).to_request();
            let response = test::call_service(&app, request).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[actix_web::test]
    async fn unavailable_errors_keep_retry_after_and_json_body() {
        let response = json_error(StatusCode::SERVICE_UNAVAILABLE, "try again");
        assert_eq!(
            response.headers().get(header::RETRY_AFTER).unwrap(),
            config::RETRY_AFTER_SECONDS
        );
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"error": "try again"})
        );
    }
}
