//! Count each event once across SQLite, raw archive edges, whole hours and retained days.
use super::{
    Aggregate, ArchivedRows, CacheKey, Counts, DailyVisits, History, Hostname, UnixSecond,
};
use crate::reporting::{PENDING_FILTER, PendingScope, host_list, metric_sql};
use anyhow::Result;
use std::sync::Arc;

pub(super) fn query_tail(
    local: &rusqlite::Connection,
    filter: &PendingScope<'_>,
) -> Result<Vec<Aggregate>> {
    let mut statement = local.prepare(&metric_sql(&format!(
        "SELECT (received_second / ?7) * ?7 AS bucket, host, count(*),
                sum(CASE WHEN {{is_pageview}} THEN 1 ELSE 0 END)
         {PENDING_FILTER}
         GROUP BY 1, 2"
    )))?;
    let [site, hosts, from, to, archived, accepted] = filter.params();
    let seconds = filter.range.interval.seconds();
    let rows = statement.query_map(
        [site, hosts, from, to, archived, accepted, &seconds],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    rows.map(|row| aggregate(row?, History::Raw)).collect()
}

pub(super) fn staged_counts(
    lake: &duckdb::Connection,
    interval: super::Interval,
) -> Result<Vec<Aggregate>> {
    let mut statement = lake.prepare(&metric_sql(
        "SELECT received_second // $1 * $1 AS bucket, host, count(*),
                count(*) FILTER (WHERE {is_pageview})
         FROM report_tail GROUP BY 1, 2",
    ))?;
    let rows = statement.query_map([interval.seconds()], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })?;
    rows.map(|row| aggregate(row?, History::Raw)).collect()
}

pub(super) fn query_archive(
    lake: &duckdb::Connection,
    key: &CacheKey,
) -> Result<Arc<ArchivedRows>> {
    if key.archived_through.0 == 0 {
        return Ok(Arc::new(ArchivedRows {
            counts: Arc::from([]),
        }));
    }
    let mut statement = lake.prepare(&metric_sql(include_str!("counts.sql")))?;
    let (complete_from, complete_to) = key.range.complete_hours(key.summary_after);
    let rows = statement.query_map(
        duckdb::params![
            key.site.as_str(),
            host_list(&key.hosts),
            key.range.from.0,
            key.range.to.0,
            key.archived_through.0,
            key.range.interval.seconds(),
            key.rolled_up,
            key.summary_first_seq,
            complete_from,
            complete_to,
        ],
        |row| {
            let history = if row.get("rolled_up")? {
                let visitors: Option<i64> = row.get("unique_visitors")?;
                let visits: Option<i64> = row.get("total_visits")?;
                History::RolledUp(visitors.zip(visits).map(|(unique_visitors, total_visits)| {
                    DailyVisits {
                        visit_duration_seconds: None,
                        unique_visitors,
                        total_visits,
                    }
                }))
            } else {
                History::Raw
            };
            Ok((
                (
                    row.get("bucket")?,
                    row.get("host")?,
                    row.get("events")?,
                    row.get("pageviews")?,
                ),
                history,
            ))
        },
    )?;
    let counts = rows
        .map(|row| {
            let (counts, history) = row?;
            aggregate(counts, history)
        })
        .collect::<Result<Arc<[Aggregate]>>>()?;
    Ok(Arc::new(ArchivedRows { counts }))
}

fn aggregate(
    (bucket, host, events, pageviews): (i64, String, i64, i64),
    history: History,
) -> Result<Aggregate> {
    Ok(Aggregate {
        bucket: UnixSecond(bucket),
        host: Hostname::try_from(host)?,
        counts: Counts { events, pageviews },
        history,
    })
}

pub(super) fn stage_stats_tail(
    lake: &duckdb::Connection,
    local: &rusqlite::Connection,
    filter: &PendingScope<'_>,
    table: &str,
) -> Result<()> {
    lake.execute_batch(&format!(
        "CREATE OR REPLACE TEMP TABLE {table}
         (host VARCHAR, received_second BIGINT, name VARCHAR, details VARCHAR)"
    ))?;
    if filter.accepted_through <= filter.archived_through {
        return Ok(());
    }
    let mut statement = local.prepare(&format!(
        "SELECT host, received_second, name, details {PENDING_FILTER}"
    ))?;
    let mut rows = statement.query(filter.params())?;
    let mut tail = lake.appender_to_catalog_and_db(table, "temp", "main")?;
    while let Some(row) = rows.next()? {
        tail.append_row(duckdb::params![
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
        ])?;
    }
    tail.flush()?;
    Ok(())
}
