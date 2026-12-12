use crate::{
    model::{Hostname, SiteId, UnixSecond},
    reporting::{Counts, Interval},
};
use chrono::{DateTime, Utc};
use serde::Serialize;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub(super) struct HostStats {
    pub(super) host: Hostname,
    #[serde(flatten)]
    pub(super) counts: Counts,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub(super) struct Bucket {
    pub(super) start: DateTime<Utc>,
    #[serde(flatten)]
    pub(super) counts: Counts,
    #[serde(flatten)]
    pub(super) daily_visits: Option<DailyVisits>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub struct Stats {
    pub(super) site: SiteId,
    pub(super) from: DateTime<Utc>,
    pub(super) to: DateTime<Utc>,
    pub(super) interval: Interval,
    pub(super) rolled_up: bool,
    #[serde(flatten)]
    pub(super) totals: Counts,
    #[serde(flatten)]
    pub(super) metrics: VisitMetrics,
    pub(super) hosts: Vec<HostStats>,
    pub(super) series: Vec<Bucket>,
}

impl Stats {
    pub fn canonicalize_hosts(&mut self, sites: &crate::model::Sites) {
        let mut merged: Vec<HostStats> = Vec::new();
        for row in std::mem::take(&mut self.hosts) {
            let host = sites.canonical_host(&row.host);
            if let Some(existing) = merged.iter_mut().find(|r| r.host == host) {
                existing.counts += row.counts;
            } else {
                merged.push(HostStats {
                    host,
                    counts: row.counts,
                });
            }
        }
        self.hosts = merged;
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Default, Serialize)]
pub(super) struct VisitMetrics {
    pub(super) approximate_visitors: bool,
    pub(super) unique_visitors: Option<i64>,
    pub(super) total_visits: Option<i64>,
    pub(super) session_pageviews: Option<i64>,
    pub(super) views_per_visit: Option<f64>,
    pub(super) bounce_rate: Option<f64>,
    pub(super) visit_duration_seconds: Option<f64>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct DailyVisits {
    pub(super) visit_duration_seconds: Option<f64>,
    pub(super) unique_visitors: i64,
    pub(super) total_visits: i64,
}

pub(in crate::reporting::service) struct Aggregate {
    pub(super) bucket: UnixSecond,
    pub(super) host: Hostname,
    pub(super) counts: Counts,
    pub(super) history: History,
}

pub(super) enum History {
    Raw,
    RolledUp(Option<DailyVisits>),
}
