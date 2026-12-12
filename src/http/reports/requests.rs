//! Decode the v1 parameter set once, then retain only each endpoint's inputs.
//! Previously accepted but unused parameters remain valid for older clients.
use super::Code;
use crate::{
    breakdowns::{Measure, Section},
    model::Hostname,
    reporting::{Range, ReportQuery},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(from = "ReportQuery")]
pub(in crate::http) struct SiteQuery {
    pub host: Option<Hostname>,
    pub measure: Measure,
    pub range: Result<Range, &'static str>,
    pub refresh: bool,
}

impl From<ReportQuery> for SiteQuery {
    fn from(query: ReportQuery) -> Self {
        Self {
            range: query.range(),
            host: query.host,
            measure: query.measure,
            refresh: query.refresh,
        }
    }
}

#[derive(Deserialize)]
#[serde(from = "ReportQuery")]
pub(in crate::http) struct OverviewQuery {
    pub range: Result<Range, (Code, &'static str)>,
    pub refresh: bool,
}

impl From<ReportQuery> for OverviewQuery {
    fn from(query: ReportQuery) -> Self {
        let range = if query.host.is_some() {
            Err((Code::InvalidQuery, "overview includes all configured hosts"))
        } else {
            query
                .range()
                .map_err(|message| (Code::InvalidRange, message))
        };
        Self {
            range,
            refresh: query.refresh,
        }
    }
}

#[derive(Deserialize)]
#[serde(from = "ReportQuery")]
pub(in crate::http) struct BreakdownsQuery {
    pub site: SiteQuery,
    pub(super) selection: BreakdownSelection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BreakdownSelection {
    pub section: Section,
    pub measure: Measure,
    pub funnels: bool,
}

impl From<ReportQuery> for BreakdownsQuery {
    fn from(query: ReportQuery) -> Self {
        let selection = BreakdownSelection {
            section: query.section,
            measure: query.measure,
            funnels: query
                .include_funnels
                .unwrap_or(query.section == Section::All),
        };
        Self {
            site: query.into(),
            selection,
        }
    }
}
