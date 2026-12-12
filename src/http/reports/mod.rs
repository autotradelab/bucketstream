//! Historical report admission, cache lookup and endpoint dispatch.
mod cache;
#[cfg(test)]
mod contract;
mod realtime;
mod requests;
mod response;
#[cfg(test)]
mod tests;

use super::{ApiResult, Code, State};
use crate::{
    model::{SiteId, Sites},
    reporting,
};
use actix_web::web;
pub(crate) use cache::ReportCache;
use cache::{BUSY, Failure, Key, Payload, WORKER_FAILED};
pub(super) use realtime::realtime;
use requests::{BreakdownSelection, BreakdownsQuery, OverviewQuery, SiteQuery};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SiteReport {
    Stats,
    Dashboard(crate::breakdowns::Measure),
    Breakdowns(BreakdownSelection),
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Overview,
    Site(SiteId, SiteReport),
}

impl Target {
    fn unavailable(&self) -> Failure {
        match self {
            Self::Overview => (
                Code::OverviewUnavailable,
                "historical overview is temporarily unavailable",
            ),
            Self::Site(_, SiteReport::Stats) => (
                Code::StatsUnavailable,
                "historical stats are temporarily unavailable",
            ),
            Self::Site(_, SiteReport::Dashboard(_)) => (
                Code::DashboardUnavailable,
                "historical dashboard is temporarily unavailable",
            ),
            Self::Site(_, SiteReport::Breakdowns(_)) => (
                Code::BreakdownsUnavailable,
                "historical breakdowns are temporarily unavailable",
            ),
        }
    }
}

pub(super) async fn historical_stats(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<SiteQuery>,
) -> ApiResult {
    historical(state, site, query.into_inner(), SiteReport::Stats).await
}

pub(super) async fn historical_dashboard(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<SiteQuery>,
) -> ApiResult {
    let report = SiteReport::Dashboard(query.measure);
    historical(state, site, query.into_inner(), report).await
}

pub(super) async fn historical_breakdowns(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: web::Query<BreakdownsQuery>,
) -> ApiResult {
    let query = query.into_inner();
    historical(
        state,
        site,
        query.site,
        SiteReport::Breakdowns(query.selection),
    )
    .await
}

pub(super) async fn historical_overview(
    state: web::Data<State>,
    query: web::Query<OverviewQuery>,
) -> ApiResult {
    let range = match query.range {
        Ok(range) => range,
        Err((code, message)) => return Ok(code.response(message)),
    };
    let sites = state.sites.snapshot();
    let key = Key {
        manifest: Arc::downgrade(&sites),
        range,
        target: Target::Overview,
    };
    serve_historical(state, key, query.refresh, move |state| {
        response::overview(&state, &sites, range)
    })
    .await
}

fn resolve_site(
    sites: &Arc<Sites>,
    site: SiteId,
    query: SiteQuery,
    report: SiteReport,
) -> Result<(Key, reporting::SiteScope), Failure> {
    // Validate before cache lookup. Every valid alias resolves to the same complete
    // host set for this site and manifest, including requests without a host.
    let scope = reporting::SiteScope::select(sites, &site, query.host.as_ref())
        .map_err(|message| (Code::UnknownSite, message))?;
    let range = query
        .range
        .map_err(|message| (Code::InvalidRange, message))?;
    let key = Key {
        manifest: Arc::downgrade(sites),
        range,
        target: Target::Site(site, report),
    };
    Ok((key, scope))
}

async fn historical(
    state: web::Data<State>,
    site: web::Path<SiteId>,
    query: SiteQuery,
    report: SiteReport,
) -> ApiResult {
    let sites = state.sites.snapshot();
    let refresh = query.refresh;
    let (key, scope) = match resolve_site(&sites, site.into_inner(), query, report) {
        Ok(input) => input,
        Err((code, message)) => return Ok(code.response(message)),
    };
    let range = key.range;
    serve_historical(state, key, refresh, move |state| {
        response::site(&state, &sites, scope, range, refresh, report)
    })
    .await
}

async fn serve_historical(
    state: web::Data<State>,
    key: Key,
    refresh: bool,
    load: impl FnOnce(web::Data<State>) -> anyhow::Result<Payload> + Send + 'static,
) -> ApiResult {
    let unavailable = key.target.unavailable();
    let cache = state.report_cache.clone();
    cache
        .serve(key, refresh, move |background| async move {
            let waiting = std::time::Instant::now();
            let slot = if background {
                state.reporting.try_report_slot()
            } else {
                state.reporting.acquire_report_slot().await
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
            .map_err(|_| WORKER_FAILED)?;
            result.map_err(|e| {
                if e.is::<reporting::DailyRollupRange>() {
                    return (
                        Code::InvalidRange,
                        "rolled-up history requires daily intervals and whole UTC days",
                    );
                }
                eprintln!("historical report failed: {e:#}");
                unavailable
            })
        })
        .await
}

#[cfg(test)]
mod route_tests;
