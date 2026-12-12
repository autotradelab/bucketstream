//! Build and serialize a response once for all readers sharing this report.
use super::{SiteReport, State, cache::Payload, requests::BreakdownSelection};
use crate::{
    model::{Hostname, SiteId, Sites},
    reporting::{self, Range, SiteScope},
};
use serde::Serialize;

impl Payload {
    fn json(value: &impl Serialize, archive: Option<&'static str>) -> anyhow::Result<Self> {
        Ok(Self {
            body: serde_json::to_vec(value)?.into(),
            archive,
        })
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
struct Website<'a> {
    id: &'a SiteId,
    host: &'a Hostname,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub(super) struct Overview<'a> {
    sites: Vec<Website<'a>>,
    reports: Vec<reporting::service::Stats>,
}

pub(super) fn overview(state: &State, sites: &Sites, range: Range) -> anyhow::Result<Payload> {
    let mut reports = crate::metrics::operation("report_overview", || {
        state
            .reporting
            .overview(&state.spool_path, &state.archive, sites.ordered(), range)
    })?;
    for report in &mut reports {
        report.canonicalize_hosts(sites);
    }
    let websites = sites
        .ordered()
        .iter()
        .map(|site| Website {
            id: &site.id,
            host: &site.host,
        })
        .collect();

    Payload::json(
        &Overview {
            sites: websites,
            reports,
        },
        None,
    )
}

pub(super) fn site(
    state: &State,
    sites: &Sites,
    scope: SiteScope,
    range: Range,
    refresh: bool,
    report: SiteReport,
) -> anyhow::Result<Payload> {
    match report {
        SiteReport::Stats => {
            let (mut report, archive) = crate::metrics::operation("report_stats", || {
                state
                    .reporting
                    .stats(&state.spool_path, &state.archive, scope, range, refresh)
            })?;
            report.canonicalize_hosts(sites);
            Payload::json(&report, Some(archive.as_str()))
        }
        SiteReport::Dashboard(measure) => {
            let config = sites
                .get(&scope.site)
                .expect("validated site in immutable snapshot");
            let (mut report, archive) = state.reporting.dashboard(
                &state.spool_path,
                &state.archive,
                range,
                refresh,
                config,
                measure,
            )?;
            report.stats.canonicalize_hosts(sites);
            report
                .breakdowns
                .resolve_source_icons(|label| state.telemetry.source_icon_host(label));
            Payload::json(&report, Some(archive.as_str()))
        }
        SiteReport::Breakdowns(BreakdownSelection {
            funnels,
            section,
            measure,
        }) => {
            let config = sites
                .get(&scope.site)
                .expect("validated site in immutable snapshot");
            let mut report = crate::metrics::operation("report_breakdowns", || {
                reporting::service::ReportingService::breakdowns(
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
            Payload::json(&report, None)
        }
    }
}
