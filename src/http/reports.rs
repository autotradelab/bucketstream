//! Live and historical report endpoints.

use super::report_cache::{BUSY, Key, Kind, Payload};
use super::{ApiResult, State, json_error};
use crate::{
    breakdowns, config,
    model::{Hostname, SiteId, Sites, UnixSecond},
    spool, stats,
};
use actix_web::{HttpResponse, error, http::StatusCode, web};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(super) struct RealtimeQuery {
    host: Option<Hostname>,
}

#[derive(Serialize)]
struct HostCounts {
    host: Hostname,
    events: i64,
    pageviews: i64,
}

#[derive(Serialize)]
struct Realtime {
    site: SiteId,
    window_seconds: i64,
    events: i64,
    pageviews: i64,
    hosts: Vec<HostCounts>,
}

fn selected_hosts(
    sites: &Sites,
    site_id: &SiteId,
    host: Option<&Hostname>,
) -> Result<Vec<Hostname>, &'static str> {
    let site = sites.get(site_id).ok_or("site is not configured")?;
    if host.is_some_and(|host| sites.canonical_host(host) != site.host) {
        return Err("host is outside the site");
    }
    Ok(site.report_hosts())
}

pub(super) async fn realtime(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<RealtimeQuery>,
) -> ApiResult {
    let site_id = site.into_inner();
    let sites = state.sites.snapshot();

    let hosts = match selected_hosts(&sites, &site_id, query.host.as_ref()) {
        Ok(hosts) => hosts,
        Err(message) => return Ok(json_error(StatusCode::NOT_FOUND, message)),
    };

    let query_site = site_id.clone();
    let counts = web::block(move || {
        spool::realtime(&state.spool_path, &query_site, &hosts, UnixSecond::now())
    })
    .await?
    .map_err(|error| {
        eprintln!("realtime query failed: {error:#}");
        error::ErrorServiceUnavailable("realtime is temporarily unavailable")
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

pub(super) async fn historical_stats(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<stats::StatsQuery>,
) -> ApiResult {
    historical(state, site, query, Kind::Stats).await
}

pub(super) async fn historical_dashboard(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<stats::StatsQuery>,
) -> ApiResult {
    historical(state, site, query, Kind::Dashboard).await
}

pub(super) async fn historical_breakdowns(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<stats::StatsQuery>,
) -> ApiResult {
    let kind = Kind::Breakdowns {
        funnels: query
            .include_funnels
            .unwrap_or(query.section == breakdowns::Section::All),
        section: query.section,
        measure: query.measure,
    };
    historical(state, site, query, kind).await
}

pub(super) async fn historical_overview(
    state: web::Data<State>,
    query: web::Query<stats::StatsQuery>,
) -> ApiResult {
    if query.host.is_some() {
        return Ok(json_error(
            StatusCode::BAD_REQUEST,
            "overview includes all configured hosts",
        ));
    }
    let range = match query.range() {
        Ok(range) => range,
        Err(message) => return Ok(json_error(StatusCode::BAD_REQUEST, message)),
    };
    let sites = state.sites.snapshot();
    let key = Key {
        manifest: std::sync::Arc::downgrade(&sites),
        site: None,
        host: None,
        range,
        kind: Kind::Overview,
    };
    serve_historical(state, key, query.refresh, move |state| {
        let mut reports = crate::metrics::operation("report_overview", || {
            state
                .stats
                .overview(&state.spool_path, &state.archive, sites.ordered(), range)
        })?;
        for report in &mut reports {
            report.canonicalize_hosts(&sites);
        }
        #[derive(Serialize)]
        struct Website<'a> {
            id: &'a SiteId,
            host: &'a Hostname,
        }

        #[derive(Serialize)]
        struct Overview<'a> {
            sites: Vec<Website<'a>>,
            reports: Vec<stats::Stats>,
        }

        let websites = sites
            .ordered()
            .iter()
            .map(|site| Website {
                id: &site.id,
                host: &site.host,
            })
            .collect();
        Ok(Payload {
            body: serde_json::to_vec(&Overview {
                sites: websites,
                reports,
            })?
            .into(),
            archive: None,
        })
    })
    .await
}

async fn historical(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<stats::StatsQuery>,
    kind: Kind,
) -> ApiResult {
    let site_id = site.into_inner();
    let sites = state.sites.snapshot();
    let hosts = match selected_hosts(&sites, &site_id, query.host.as_ref()) {
        Ok(hosts) => hosts,
        Err(message) => return Ok(json_error(StatusCode::NOT_FOUND, message)),
    };
    let range = match query.range() {
        Ok(range) => range,
        Err(message) => return Ok(json_error(StatusCode::BAD_REQUEST, message)),
    };
    let key = Key {
        manifest: std::sync::Arc::downgrade(&sites),
        site: Some(site_id.clone()),
        host: query.host.as_ref().map(|h| sites.canonical_host(h)),
        range,
        kind,
    };
    let refresh = query.refresh;
    serve_historical(state, key, refresh, move |state| {
        let scope = stats::StatsScope {
            site: site_id,
            hosts,
        };
        match kind {
            Kind::Overview => anyhow::bail!("overview used the site report route"),
            Kind::Stats => {
                let (mut report, archive) = crate::metrics::operation("report_stats", || {
                    state
                        .stats
                        .query(&state.spool_path, &state.archive, scope, range, refresh)
                })?;
                report.canonicalize_hosts(&sites);
                Ok(Payload {
                    body: serde_json::to_vec(&report)?.into(),
                    archive: Some(archive.as_str()),
                })
            }
            Kind::Dashboard => {
                let config = sites
                    .get(&scope.site)
                    .expect("validated site in immutable snapshot");
                let (mut report, archive) = state.stats.dashboard(
                    &state.spool_path,
                    &state.archive,
                    scope,
                    range,
                    refresh,
                    config,
                )?;
                report.stats.canonicalize_hosts(&sites);
                report
                    .breakdowns
                    .resolve_source_icons(|label| state.telemetry.source_icon_host(label));
                Ok(Payload {
                    body: serde_json::to_vec(&report)?.into(),
                    archive: Some(archive.as_str()),
                })
            }
            Kind::Breakdowns {
                funnels,
                section,
                measure,
            } => {
                let config = sites
                    .get(&scope.site)
                    .expect("validated site in immutable snapshot");
                let mut report = crate::metrics::operation("report_breakdowns", || {
                    breakdowns::query(
                        &state.spool_path,
                        &state.archive,
                        scope,
                        range,
                        &config.goals,
                        if funnels { &config.funnels } else { &[] },
                        (section, measure),
                    )
                })?;
                report.resolve_source_icons(|label| state.telemetry.source_icon_host(label));
                Ok(Payload {
                    body: serde_json::to_vec(&report)?.into(),
                    archive: None,
                })
            }
        }
    })
    .await
}

async fn serve_historical(
    state: web::Data<State>,
    key: Key,
    refresh: bool,
    load: impl FnOnce(web::Data<State>) -> anyhow::Result<Payload> + Send + 'static,
) -> ApiResult {
    let kind = key.kind;
    let cache = state.report_cache.clone();
    cache
        .serve(key, refresh, move |background| async move {
            let waiting = std::time::Instant::now();
            let slot = if background {
                state.stats.try_report_slot()
            } else {
                state.stats.acquire_report_slot().await
            };
            if let Some(metrics) = crate::metrics::get() {
                metrics
                    .report_queue_wait
                    .observe(waiting.elapsed().as_secs_f64());
            }
            let slot = slot.ok_or(BUSY)?;
            let result = web::block(move || {
                let _slot = slot;
                load(state)
            })
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "report worker unavailable",
                )
            })?;
            result.map_err(|e| {
                if e.is::<stats::DailyRollupRange>() {
                    return (
                        StatusCode::BAD_REQUEST,
                        "rolled-up history requires daily intervals and whole UTC days",
                    );
                }
                eprintln!("historical report failed: {e:#}");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    match kind {
                        Kind::Stats => "historical stats are temporarily unavailable",
                        Kind::Overview => "historical overview is temporarily unavailable",
                        Kind::Dashboard => "historical dashboard is temporarily unavailable",
                        Kind::Breakdowns { .. } => {
                            "historical breakdowns are temporarily unavailable"
                        }
                    },
                )
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites() -> Sites {
        Sites::parse(br#"[{"id":"one","host":"example.com"}]"#).unwrap()
    }

    #[test]
    fn breakdown_requests_can_skip_only_the_funnel_work() {
        let dates = "from=2026-01-01&to=2026-01-02&host=example.com&interval=day&refresh=true";
        let normal = web::Query::<stats::StatsQuery>::from_query(dates).unwrap();
        assert!(normal.include_funnels.unwrap_or(true));
        assert!(normal.range().is_ok());
        let settings =
            web::Query::<stats::StatsQuery>::from_query(&format!("{dates}&include_funnels=false"))
                .unwrap();
        assert_eq!(settings.include_funnels, Some(false));
        assert_eq!(settings.host.as_ref().unwrap().as_str(), "example.com");
    }

    #[test]
    fn reports_reject_unknown_sites_and_hosts() {
        let sites = sites();
        let one = SiteId::try_from("one".to_owned()).unwrap();
        let missing = SiteId::try_from("missing".to_owned()).unwrap();
        let other = Hostname::try_from("other.example.com".to_owned()).unwrap();
        assert_eq!(
            selected_hosts(&sites, &missing, None),
            Err("site is not configured")
        );
        assert_eq!(
            selected_hosts(&sites, &one, Some(&other)),
            Err("host is outside the site")
        );
    }

    #[test]
    fn report_host_selection_respects_www_grouping() {
        let one = SiteId::try_from("one".to_owned()).unwrap();
        let www = Hostname::try_from("www.example.com".to_owned()).unwrap();
        let selected = selected_hosts(&sites(), &one, Some(&www)).unwrap();
        assert_eq!(
            selected.iter().map(Hostname::as_str).collect::<Vec<_>>(),
            ["example.com", "www.example.com"]
        );
    }
}
