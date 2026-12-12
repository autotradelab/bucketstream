use super::Dimension;
use serde::Serialize;
use std::collections::BTreeMap;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub(super) struct Row {
    pub(super) label: String,
    pub(super) country: Option<String>,
    pub(super) count: i64,
    pub(super) visitors: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) icon_host: Option<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Default, Serialize)]
pub(super) struct ReferrerCoverage {
    pub(super) recorded_pageviews: i64,
    pub(super) total_pageviews: i64,
}

const EXACT_PAGEVIEW_LIMIT: i64 = 250_000;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum VisitorAccuracy {
    Exact,
    Estimated,
    Unavailable,
}

impl VisitorAccuracy {
    pub(super) fn for_pageviews(pageviews: i64) -> Self {
        if pageviews > EXACT_PAGEVIEW_LIMIT {
            Self::Estimated
        } else {
            Self::Exact
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub struct Report {
    pub(super) visitor_count_accuracy: VisitorAccuracy,
    pub(super) funnel_limit_reached: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) funnels: Vec<crate::funnels::ResultRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) funnel_raw_from: Option<i64>,
    pub(super) rolled_up: bool,
    pub(super) sections: BTreeMap<Dimension, Vec<Row>>,
    pub(super) referrer_coverage: ReferrerCoverage,
}

impl Report {
    pub fn resolve_source_icons(&mut self, resolve: impl Fn(&str) -> Option<String>) {
        for dimension in [Dimension::Sources, Dimension::Referrers] {
            for row in self.sections.get_mut(&dimension).into_iter().flatten() {
                row.icon_host = resolve(&row.label);
            }
        }
    }
}
