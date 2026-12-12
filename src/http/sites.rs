//! Site registry administration and readiness.

use super::{Code, State};
use crate::{
    model::{EventName, Hostname, SiteId},
    site_manifest, spool,
};
use actix_web::{
    HttpResponse,
    body::MessageBody,
    dev::{ServiceRequest, ServiceResponse},
    http::{Method, StatusCode},
    middleware::Next,
    web,
};

pub(super) async fn list_sites(state: web::Data<State>) -> HttpResponse {
    HttpResponse::Ok().json(state.sites.snapshot().ordered())
}

pub(super) async fn readiness(state: web::Data<State>) -> HttpResponse {
    if !state.ingest.is_writable() {
        return Code::CollectorUnavailable.response("collector is unavailable");
    }
    let Ok(permit) = state.readiness_slots.clone().try_acquire_owned() else {
        return Code::ReadinessBusy.response("readiness check is busy");
    };
    let path = state.spool_path.clone();
    let capacity = web::block(move || {
        let _permit = permit;
        spool::has_pending_capacity(&path)
    })
    .await
    .ok()
    .and_then(Result::ok);
    if !state.ingest.is_writable() {
        return Code::CollectorUnavailable.response("collector is unavailable");
    }
    pending_capacity_response(capacity)
}

fn pending_capacity_response(capacity: Option<bool>) -> HttpResponse {
    match capacity {
        Some(true) => HttpResponse::NoContent().finish(),
        Some(false) => Code::CollectorUnavailable.response("collector spool is full"),
        None => Code::CollectorUnavailable.response("collector spool is unavailable"),
    }
}

#[cfg(test)]
#[test]
fn collector_readiness_recovers_after_reclaiming_a_full_spool() -> anyhow::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "bucketstream-ready-{}.sqlite",
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> anyhow::Result<()> {
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("CREATE TABLE pending (seq INTEGER PRIMARY KEY)")?;
        db.execute(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?1)
             INSERT INTO pending SELECT n FROM seq",
            [crate::config::MAX_PENDING_EVENTS],
        )?;
        let response = || pending_capacity_response(spool::has_pending_capacity(&path).ok());
        assert_eq!(response().status(), StatusCode::SERVICE_UNAVAILABLE);
        spool::reclaim(&db, crate::model::Sequence(1))?;
        assert_eq!(response().status(), StatusCode::NO_CONTENT);
        Ok(())
    })();
    let removed = std::fs::remove_file(path);
    result?;
    removed?;
    Ok(())
}

pub(super) async fn admin_readiness(state: web::Data<State>) -> HttpResponse {
    if state.ingest.is_open() {
        HttpResponse::NoContent().finish()
    } else {
        Code::CollectorUnavailable.response("collector is unavailable")
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewSite {
    host: Hostname,
}

pub(super) async fn create_site(state: web::Data<State>, body: web::Json<NewSite>) -> HttpResponse {
    if !state.ingest.is_open() {
        return Code::ShuttingDown.response("server is shutting down");
    }
    match state.sites.create(body.into_inner().host).await {
        Ok((site, created)) => HttpResponse::build(if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        })
        .json(site),
        Err(error) => mutation_error(error),
    }
}

// Admit the write before Actix buffers and deserializes its JSON body.
pub(super) async fn admit_write(
    req: ServiceRequest,
    next: Next<impl MessageBody + 'static>,
) -> Result<ServiceResponse<impl MessageBody>, actix_web::Error> {
    if !matches!(*req.method(), Method::POST | Method::PUT) {
        return next
            .call(req)
            .await
            .map(ServiceResponse::map_into_left_body);
    }
    if req
        .headers()
        .get("X-Bucketstream-Admin")
        .and_then(|value| value.to_str().ok())
        != Some("1")
    {
        return Ok(req
            .into_response(Code::AdminHeaderRequired.response("missing admin request header"))
            .map_into_right_body());
    }
    let slots = req
        .app_data::<web::Data<tokio::sync::Semaphore>>()
        .cloned()
        .ok_or_else(|| {
            actix_web::error::InternalError::from_response(
                "admin admission unavailable",
                Code::AdminUnavailable.with_status(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "admin admission unavailable",
                ),
            )
        })?;
    let Ok(_permit) = slots.try_acquire() else {
        return Ok(req
            .into_response(Code::AdminBusy.response("site settings are busy; retry shortly"))
            .map_into_right_body());
    };
    // A stalled body must eventually release its slot. The manifest has its own,
    // shorter deadline for conditional S3 writes and conflict retries.
    tokio::time::timeout(crate::config::ADMIN_REQUEST_TIMEOUT, next.call(req))
        .await
        .map_err(|_| {
            actix_web::error::InternalError::from_response(
                "admin timeout",
                Code::AdminTimeout.response("site settings request timed out"),
            )
        })?
        .map(ServiceResponse::map_into_left_body)
}

#[derive(serde::Deserialize)]
pub(super) struct GoalChange {
    name: EventName,
    enabled: bool,
}

pub(super) async fn set_goal(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    body: web::Json<GoalChange>,
) -> HttpResponse {
    if !state.ingest.is_open() {
        return Code::ShuttingDown.response("server is shutting down");
    }
    match state.sites.set_goal(&site, &body.name, body.enabled).await {
        Ok(_) => HttpResponse::NoContent().finish(),
        Err(error) => mutation_error(error),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FunnelChange {
    name: EventName,
    // A removal must explicitly send null. Omitted steps are an invalid edit.
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    steps: Option<Vec<crate::funnels::Step>>,
    previous: Option<Vec<crate::funnels::Step>>,
}

pub(super) async fn set_funnel(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    body: web::Json<FunnelChange>,
) -> HttpResponse {
    if !state.ingest.is_open() {
        return Code::ShuttingDown.response("server is shutting down");
    }
    let change = body.into_inner();
    match state
        .sites
        .set_funnel(
            &site,
            &change.name,
            change.steps,
            change.previous.as_deref(),
        )
        .await
    {
        Ok(_) => HttpResponse::NoContent().finish(),
        Err(error) => mutation_error(error),
    }
}

fn mutation_error(error: site_manifest::CreateError) -> HttpResponse {
    match error {
        site_manifest::CreateError::Missing => Code::UnknownSite.response("site is not configured"),
        site_manifest::CreateError::Invalid(message) => Code::InvalidSettings.response(message),
        site_manifest::CreateError::Conflict(message) => Code::SettingsConflict.response(&message),
        site_manifest::CreateError::Unavailable(error) => {
            eprintln!("site update failed: {error:#}");
            Code::AdminUnavailable.response("could not save the site to S3; retry shortly")
        }
    }
}

#[cfg(test)]
mod funnel_change_tests {
    use super::FunnelChange;

    #[test]
    fn removal_requires_explicit_null_steps() {
        assert!(serde_json::from_str::<FunnelChange>(r#"{"name":"Signup"}"#).is_err());
        assert!(
            serde_json::from_str::<FunnelChange>(r#"{"name":"Signup","steps":null}"#)
                .unwrap()
                .steps
                .is_none()
        );
    }
}

#[cfg(test)]
mod route_tests {
    use crate::http::{configure_dashboard, test_support::TestState};
    use actix_web::{App, http::StatusCode, test};
    use anyhow::Result;
    use serde_json::{Value, json};

    #[actix_web::test]
    async fn site_admin_rejects_reserved_goals_and_reports_unavailable_storage() -> Result<()> {
        let fixture = TestState::new()?;
        let app = test::init_service(
            App::new()
                .app_data(fixture.state.clone())
                .app_data(actix_web::web::Data::new(tokio::sync::Semaphore::new(1)))
                .configure(|routes| configure_dashboard(routes, true, None, None)),
        )
        .await;
        for (path, payload, status, code) in [
            (
                "goals",
                json!({"name":"pageview","enabled":true}),
                StatusCode::BAD_REQUEST,
                "INVALID_SETTINGS",
            ),
            (
                "goals",
                json!({"name":"signup","enabled":true}),
                StatusCode::SERVICE_UNAVAILABLE,
                "ADMIN_UNAVAILABLE",
            ),
            (
                "funnels",
                json!({"name":"Signup","steps":[{"kind":"page","value":"/"},{"kind":"event","value":"signup"}]}),
                StatusCode::SERVICE_UNAVAILABLE,
                "ADMIN_UNAVAILABLE",
            ),
        ] {
            let request = test::TestRequest::put()
                .uri(&format!("/api/admin/sites/one.test/{path}"))
                .insert_header(("X-Bucketstream-Admin", "1"))
                .set_json(payload)
                .to_request();
            let response = test::call_service(&app, request).await;
            assert_eq!(response.status(), status, "{code}");
            let body: Value = test::read_body_json(response).await;
            assert_eq!(body["code"], code);
        }
        let sites = fixture.state.sites.snapshot();
        assert!(sites.ordered()[0].goals.is_empty());
        assert!(sites.ordered()[0].funnels.is_empty());
        Ok(())
    }
}
