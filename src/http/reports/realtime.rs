use super::{ApiResult, Code, State};
use crate::{
    config,
    model::{Hostname, SiteId, UnixSecond},
    reporting, spool,
};
use actix_web::{HttpResponse, web};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(in crate::http) struct RealtimeQuery {
    host: Option<Hostname>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
struct HostCounts {
    host: Hostname,
    events: i64,
    pageviews: i64,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub(super) struct Realtime {
    site: SiteId,
    window_seconds: i64,
    events: i64,
    pageviews: i64,
    hosts: Vec<HostCounts>,
}

pub(in crate::http) async fn realtime(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<RealtimeQuery>,
) -> ApiResult {
    let site_id = site.into_inner();
    let sites = state.sites.snapshot();

    let scope = match reporting::SiteScope::select(&sites, &site_id, query.host.as_ref()) {
        Ok(scope) => scope,
        Err(message) => return Ok(Code::UnknownSite.response(message)),
    };

    let query_site = site_id.clone();
    let counts = web::block(move || {
        spool::realtime(
            &state.spool_path,
            &query_site,
            &scope.hosts,
            UnixSecond::now(),
        )
    })
    .await?
    .map_err(|error| {
        eprintln!("realtime query failed: {error:#}");
        actix_web::error::InternalError::from_response(
            error,
            Code::RealtimeUnavailable.response("realtime is temporarily unavailable"),
        )
    })?;
    let mut hosts: Vec<HostCounts> = Vec::new();
    for (host, events, pageviews) in counts {
        let host = sites.canonical_host(&host);
        if let Some(existing) = hosts.iter_mut().find(|row| row.host == host) {
            existing.events += events;
            existing.pageviews += pageviews;
        } else {
            hosts.push(HostCounts {
                host,
                events,
                pageviews,
            });
        }
    }
    Ok(HttpResponse::Ok().json(Realtime {
        site: site_id,
        window_seconds: config::REALTIME_WINDOW_SECONDS,
        events: hosts.iter().map(|host| host.events).sum(),
        pageviews: hosts.iter().map(|host| host.pageviews).sum(),
        hosts,
    }))
}
