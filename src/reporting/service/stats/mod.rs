//! Combine cached archive counts with pending rows and snapshot-specific visit metrics.
mod cache;
mod query;
#[cfg(test)]
mod reconciliation;
#[cfg(test)]
mod tests;
mod types;
mod visits;

use super::{CacheStatus, ReportingService};
use crate::{
    config::UTC_DAY_SECONDS,
    model::{Hostname, SiteId, UnixSecond},
    reporting::{Counts, Interval, Range, ScopedReport},
};
use anyhow::Result;
pub(super) use cache::Entry;
use cache::{ArchivedRows, CacheKey};
use chrono::{DateTime, Utc};
use query::{query_archive, query_tail, stage_stats_tail};
use std::{collections::HashMap, sync::Arc};
pub use types::Stats;
use types::{Aggregate, Bucket, DailyVisits, History, HostStats, VisitMetrics};
use visits::{prepare_visits, visit_metrics};

/// Dashboard breakdowns already need the full pending rows. Reuse them for
/// counts and visits after releasing the SQLite snapshot.
pub(super) fn dashboard_stats(snapshot: &ScopedReport<'_>) -> Result<(CacheKey, Vec<Aggregate>)> {
    let key = CacheKey::from_snapshot(snapshot)?;
    let tail = if snapshot.accepted > snapshot.watermark {
        query::staged_counts(snapshot.lake, snapshot.range.interval)?
    } else {
        Vec::new()
    };
    Ok((key, tail))
}

pub(super) fn prepare_stats(
    snapshot: &ScopedReport<'_>,
    pending: &rusqlite::Connection,
    tail_table: &str,
) -> Result<(CacheKey, Vec<Aggregate>)> {
    let key = CacheKey::from_snapshot(snapshot)?;
    let filter = snapshot.pending();
    let tail = query_tail(pending, &filter)?;
    stage_stats_tail(snapshot.lake, pending, &filter, tail_table)?;
    Ok((key, tail))
}

impl ReportingService {
    pub(super) fn compute(
        &self,
        snapshot: &ScopedReport<'_>,
        key: CacheKey,
        tail: Vec<Aggregate>,
        refresh: bool,
    ) -> Result<(Stats, CacheStatus)> {
        let ScopedReport {
            lake: lake_snapshot,
            scope,
            range,
            rolled_up,
            ..
        } = snapshot;
        let (range, rolled_up) = (*range, *rolled_up);
        let sql_timer = crate::metrics::report_sql_timer("stats");

        let (archived, status) = self.archive_counts(lake_snapshot, &key, refresh)?;
        let estimates = self.approximate_visitors && !rolled_up;
        prepare_visits(lake_snapshot, &key, estimates)?;
        let rows = archived.counts.iter().chain(&tail);
        let (mut metrics, daily) = visit_metrics(lake_snapshot, &key, estimates, rows.clone())?;
        drop(sql_timer);
        if !matches!(status, CacheStatus::Hit) {
            self.store(key, Arc::clone(&archived));
        }

        if rolled_up
            && range.to.0 - range.from.0 == UTC_DAY_SECONDS
            && let Some(Some(visits)) = daily.get(&range.from.0)
        {
            metrics.unique_visitors = Some(visits.unique_visitors);
            metrics.total_visits = Some(visits.total_visits);
        }
        Ok((
            summarize(
                scope.site.clone(),
                scope.hosts.clone(),
                range,
                rolled_up,
                rows,
                metrics,
                daily,
            ),
            status,
        ))
    }
}

fn summarize<'a>(
    site: SiteId,
    hosts: Vec<Hostname>,
    range: Range,
    rolled_up: bool,
    rows: impl Iterator<Item = &'a Aggregate>,
    metrics: VisitMetrics,
    mut daily: HashMap<i64, Option<DailyVisits>>,
) -> Stats {
    let mut by_host: HashMap<_, _> = hosts.iter().map(|host| (host, Counts::default())).collect();
    let mut by_bucket = HashMap::new();
    let mut totals = Counts::default();
    for row in rows {
        if let Some(counts) = by_host.get_mut(&row.host) {
            *counts += row.counts;
            *by_bucket.entry(row.bucket.0).or_insert(Counts::default()) += row.counts;
            totals += row.counts;
        }
    }
    let interval = range.interval.seconds();
    let first_bucket = range.from.0.div_euclid(interval) * interval;
    let series = (first_bucket..range.to.0)
        .step_by(interval as usize)
        .map(|second| Bucket {
            start: as_utc(UnixSecond(second)),
            counts: by_bucket.remove(&second).unwrap_or_default(),
            daily_visits: if range.interval == Interval::Day {
                daily
                    .remove(&second)
                    .unwrap_or(Some(DailyVisits::default()))
            } else {
                None
            },
        })
        .collect();
    let hosts = hosts
        .iter()
        .map(|host| HostStats {
            host: host.clone(),
            counts: by_host[host],
        })
        .collect();
    Stats {
        site,
        from: as_utc(range.from),
        to: as_utc(range.to),
        interval: range.interval,
        rolled_up,
        totals,
        metrics,
        hosts,
        series,
    }
}

fn as_utc(second: UnixSecond) -> DateTime<Utc> {
    DateTime::from_timestamp_secs(second.0)
        .expect("report timestamps are within the supported UTC range")
}
