//! Event admission and the browser tracker.

use actix_web::{
    HttpMessage, HttpRequest, HttpResponse,
    body::MessageBody,
    dev::{ServiceRequest, ServiceResponse},
    http::{Method, StatusCode, header},
    middleware::Next,
    web,
};
use serde::Serialize;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{State, json_error};
use crate::{
    client_ip::matches_network,
    config,
    model::{Event, EventId, Hostname, IncomingEvent, UnixSecond},
    spool,
};

#[derive(Serialize)]
struct Accepted {
    event_id: EventId,
    duplicate: bool,
}

fn origin_hostname(value: &header::HeaderValue) -> Option<Hostname> {
    let value = value.to_str().ok()?;
    let url = url::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.origin().ascii_serialization() != value {
        return None;
    }
    Hostname::try_from(url.host_str()?.to_owned()).ok()
}

pub(super) async fn browser_origin(
    req: ServiceRequest,
    next: Next<impl MessageBody + 'static>,
) -> Result<ServiceResponse<impl MessageBody>, actix_web::Error> {
    let mut origins = req.headers().get_all(header::ORIGIN);
    let origin = origins.next().cloned();
    if let Some(value) = &origin {
        let host = origin_hostname(value).filter(|host| {
            origins.next().is_none()
                && req
                    .app_data::<web::Data<State>>()
                    .is_some_and(|state| state.sites.snapshot().host_site(host).is_some())
        });
        let Some(host) = host else {
            let mut response =
                json_error(StatusCode::FORBIDDEN, "browser origin is not registered");
            response
                .headers_mut()
                .append(header::VARY, header::HeaderValue::from_static("Origin"));
            return Ok(req.into_response(response).map_into_right_body());
        };
        req.extensions_mut().insert(host);
    }
    let mut response = next.call(req).await?.map_into_left_body();
    response
        .headers_mut()
        .append(header::VARY, header::HeaderValue::from_static("Origin"));
    if let Some(origin) = origin {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    Ok(response)
}

pub(super) async fn ingest_preflight(state: web::Data<State>) -> HttpResponse {
    let mut response = HttpResponse::NoContent();
    response
        .insert_header((header::ACCESS_CONTROL_ALLOW_METHODS, "POST"))
        .insert_header((header::ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type"));
    if let Some(seconds) = state.cors_max_age {
        response.insert_header((
            header::ACCESS_CONTROL_MAX_AGE,
            header::HeaderValue::from(seconds),
        ));
    }
    response.finish()
}

pub(super) async fn admit_ingest(
    req: ServiceRequest,
    next: Next<impl MessageBody + 'static>,
) -> Result<ServiceResponse<impl MessageBody>, actix_web::Error> {
    if req.method() == Method::POST
        && let Some(state) = req.app_data::<web::Data<State>>()
        && (state.ingest_rate_limit.is_enabled() || !state.ignore_ips.is_empty())
    {
        let client_ip = state.telemetry.client_ip(req.request());
        if client_ip.is_some_and(|ip| matches_network(&state.ignore_ips, ip)) {
            return Ok(req
                .into_response(HttpResponse::NoContent().finish())
                .map_into_right_body());
        }
        let ip = client_ip.or_else(|| req.peer_addr().map(|peer| peer.ip()));
        if let Some(retry_after) = state.ingest_rate_limit.check(ip) {
            let mut response = json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "client IP rate limit exceeded",
            );
            let headers = response.headers_mut();
            headers.insert(header::RETRY_AFTER, header::HeaderValue::from(retry_after));
            headers.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                header::HeaderValue::from_static("Retry-After"),
            );
            return Ok(req.into_response(response).map_into_right_body());
        }
    }
    Ok(next.call(req).await?.map_into_left_body())
}

pub(super) async fn ingest(
    request: HttpRequest,
    state: web::Data<State>,
    body: web::Json<IncomingEvent>,
) -> HttpResponse {
    accept(&state, &request, body.into_inner()).await
}

async fn accept(state: &State, request: &HttpRequest, body: IncomingEvent) -> HttpResponse {
    let invalid = |message| json_error(StatusCode::BAD_REQUEST, message);
    if !matches!(body.url.scheme(), "http" | "https")
        || !body.url.username().is_empty()
        || body.url.password().is_some()
    {
        return invalid("expected an HTTP(S) page URL without credentials");
    }
    let Some(host) = body
        .url
        .host_str()
        .and_then(|host| Hostname::try_from(host.to_owned()).ok())
    else {
        return invalid("invalid page hostname");
    };
    let sites = state.sites.snapshot();
    let Some(site) = sites.host_site(&body.domain) else {
        return invalid("unknown tracking domain");
    };
    if sites.host_site(&host) != Some(site) {
        return invalid("page hostname is outside the tracking site");
    }
    if request
        .extensions()
        .get::<Hostname>()
        .is_some_and(|origin| sites.host_site(origin) != Some(site))
    {
        return json_error(
            StatusCode::FORBIDDEN,
            "browser origin is outside the tracking site",
        );
    }
    if body.url.path().len() > config::MAX_PAGE_PATH_BYTES {
        return invalid("page path exceeds 2048 bytes");
    }
    let host = sites.canonical_host(&host);
    let event_id = body.event_id.unwrap_or_else(|| EventId(Uuid::new_v4()));
    let received = UnixSecond::now();
    let telemetry = state
        .telemetry
        .collect(body.telemetry, &body.url, request, &sites, site);
    let deduce_visitor = telemetry.visitor_id.is_none();
    let daily_visitor = match (
        deduce_visitor
            .then(|| state.telemetry.client_ip(request))
            .flatten(),
        request.headers().get(header::USER_AGENT),
    ) {
        (Some(ip), Some(agent))
            if !agent.is_empty() && agent.len() <= config::MAX_USER_AGENT_BYTES =>
        {
            match state
                .daily_visitor_key
                .identify(received, &host, ip, agent.as_bytes())
            {
                Ok(visitor) => visitor,
                Err(_) => {
                    return json_error(StatusCode::SERVICE_UNAVAILABLE, "visitor key unavailable");
                }
            }
        }
        _ => None,
    };
    let event = Event {
        id: event_id,
        site: site.clone(),
        host,
        name: body.name,
        path: body.url.path().into(),
        received,
        details: None,
    };
    let (reply, accepted) = oneshot::channel();
    let overloaded = || {
        let mut response = json_error(StatusCode::SERVICE_UNAVAILABLE, "collector is at capacity");
        response.headers_mut().insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            header::HeaderValue::from_static("Retry-After"),
        );
        response
    };
    if !state.ingest.try_send(spool::Submission {
        event,
        telemetry,
        daily_visitor,
        reply,
    }) {
        if !state.ingest.is_open() {
            return json_error(StatusCode::SERVICE_UNAVAILABLE, "collector is unavailable");
        }
        return overloaded();
    }
    match accepted.await {
        Ok(outcome @ (spool::Outcome::Stored | spool::Outcome::Duplicate)) => {
            HttpResponse::Accepted().json(Accepted {
                event_id,
                duplicate: matches!(outcome, spool::Outcome::Duplicate),
            })
        }
        Ok(spool::Outcome::Conflict) => json_error(
            StatusCode::CONFLICT,
            "event ID already used for different event data",
        ),
        Ok(spool::Outcome::Unavailable) | Err(_) => overloaded(),
    }
}

pub(super) async fn tracker() -> HttpResponse {
    HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, config::TRACKER_CACHE_CONTROL))
        .insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .content_type("text/javascript; charset=utf-8")
        .body(include_str!("../../web/public/tracker.js"))
}
