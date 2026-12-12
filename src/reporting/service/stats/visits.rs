//! Merge session fragments before computing distinct visitors and visit metrics.
use super::{Aggregate, CacheKey, DailyVisits, History, Interval, VisitMetrics};
use crate::reporting::{host_list, metric_sql};
use anyhow::Result;
use std::collections::{HashMap, HashSet};

pub(super) fn prepare_visits(
    lake: &duckdb::Connection,
    key: &CacheKey,
    estimates: bool,
) -> Result<()> {
    let (from, to) = key.range.complete_hours(key.summary_after);
    let first_seq = key.summary_first_seq;
    let hosts = host_list(&key.hosts);
    lake.execute(
        &metric_sql(include_str!("visits.sql")),
        duckdb::params![
            key.site.as_str(),
            hosts,
            key.range.from.0,
            key.range.to.0,
            key.archived_through.0,
            first_seq,
            from,
            to,
            estimates,
        ],
    )?;
    if estimates {
        crate::sketch::prepare(
            lake,
            key.site.as_str(),
            &hosts,
            key.archived_through.0,
            if first_seq.is_some() { from } else { to },
            to,
        )?;
    }
    lake.execute(
        include_str!("sessions.sql"),
        duckdb::params![
            first_seq,
            key.archived_through.0,
            from,
            to,
            key.site.as_str(),
            hosts
        ],
    )?;
    Ok(())
}

pub(super) fn visit_metrics<'a>(
    lake: &duckdb::Connection,
    key: &CacheKey,
    estimates: bool,
    rows: impl Iterator<Item = &'a Aggregate>,
) -> Result<(VisitMetrics, HashMap<i64, Option<DailyVisits>>)> {
    let interval = key.range.interval;

    let daily = if interval == Interval::Day {
        daily_visits(lake, estimates, rows)?
    } else {
        HashMap::new()
    };

    if key.rolled_up {
        return Ok((VisitMetrics::default(), daily));
    }
    let unique_visitors = if estimates {
        lake.query_row(
            "SELECT coalesce(max(visitors), 0) FROM report_estimates WHERE day IS NULL",
            [],
            |row| row.get(0),
        )?
    } else if interval == Interval::Day && daily.len() <= 1 {
        // With at most one populated day the daily result is already exact for the range.
        daily
            .values()
            .flatten()
            .next()
            .map_or(0, |row| row.unique_visitors)
    } else {
        lake.query_row(
            "SELECT count(DISTINCT (host, visitor)) FROM report_visits WHERE visitor IS NOT NULL",
            [],
            |row| row.get(0),
        )?
    };
    let (visits, views, bounces, duration): (i64, i64, i64, f64) =
        lake.query_row(include_str!("session_totals.sql"), [], |row| {
            Ok((
                row.get("visits")?,
                row.get("views")?,
                row.get("bounces")?,
                row.get("duration")?,
            ))
        })?;
    Ok((
        VisitMetrics {
            approximate_visitors: estimates,
            unique_visitors: Some(unique_visitors),
            total_visits: Some(visits),
            session_pageviews: Some(views),
            views_per_visit: (visits > 0).then(|| views as f64 / visits as f64),
            bounce_rate: (visits > 0).then(|| bounces as f64 * 100.0 / visits as f64),
            visit_duration_seconds: (visits > 0).then(|| duration / visits as f64),
        },
        daily,
    ))
}

fn daily_visits<'a>(
    lake: &duckdb::Connection,
    estimates: bool,
    rows: impl Iterator<Item = &'a Aggregate>,
) -> Result<HashMap<i64, Option<DailyVisits>>> {
    let mut daily = HashMap::<_, Option<DailyVisits>>::new();
    let visitors = if estimates {
        "SELECT day, visitors FROM report_estimates WHERE day IS NOT NULL"
    } else {
        "SELECT day, count(DISTINCT (host, visitor)) AS visitors
             FROM report_visits WHERE visitor IS NOT NULL GROUP BY day"
    };
    let mut statement = lake.prepare(&format!(
        "SELECT day, coalesce(visitors, 0) AS visitors, coalesce(visits, 0) AS visits, duration FROM ({visitors}) v
             FULL JOIN (SELECT day, count(*) AS visits, avg(last_second - first_second) AS duration
                        FROM report_sessions GROUP BY day) s USING (day)"
    ))?;
    let mut buckets = statement.query([])?;
    while let Some(row) = buckets.next()? {
        daily.insert(
            row.get("day")?,
            Some(DailyVisits {
                unique_visitors: row.get("visitors")?,
                total_visits: row.get("visits")?,
                visit_duration_seconds: row.get("duration")?,
            }),
        );
    }
    let rows = rows.collect::<Vec<_>>();
    let raw_hosts: HashSet<_> = rows
        .iter()
        .filter(|row| matches!(row.history, History::Raw))
        .map(|row| (row.bucket.0, &row.host))
        .collect();
    for row in rows {
        let History::RolledUp(stored) = row.history else {
            continue;
        };
        let entry = daily
            .entry(row.bucket.0)
            .or_insert_with(|| Some(DailyVisits::default()));
        if let (Some(counts), Some(stored)) = (entry.as_mut(), stored)
            && !raw_hosts.contains(&(row.bucket.0, &row.host))
        {
            counts.unique_visitors += stored.unique_visitors;
            counts.total_visits += stored.total_visits;
            if stored.total_visits > 0 {
                counts.visit_duration_seconds = None;
            }
        } else {
            *entry = None;
        }
    }

    Ok(daily)
}
