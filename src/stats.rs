use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
    archive::{self, Archive},
    config::{
        ARCHIVE_CACHE_CAPACITY, ARCHIVE_CACHE_TTL, MAX_CACHED_GROUPS, MAX_DAILY_REPORT_DAYS,
        MAX_HOURLY_REPORT_DAYS, REPORT_QUERY_SLOTS, REPORT_QUEUE_CAPACITY, REPORT_QUEUE_TIMEOUT,
        UTC_DAY_SECONDS,
    },
    model::{Hostname, Sequence, SiteId, UnixSecond},
    spool,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Interval {
    Hour,
    #[default]
    Day,
}

impl Interval {
    fn seconds(self) -> i64 {
        match self {
            Self::Hour => 3_600,
            Self::Day => UTC_DAY_SECONDS,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct Timestamp(UnixSecond);

impl TryFrom<String> for Timestamp {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if let Ok(date) = NaiveDate::parse_from_str(&value, "%Y-%m-%d") {
            return Ok(Self(UnixSecond(
                date.and_time(chrono::NaiveTime::MIN).and_utc().timestamp(),
            )));
        }
        let timestamp = DateTime::parse_from_rfc3339(&value)
            .map_err(|_| "expected UTC date or RFC3339 timestamp")?;
        if timestamp.timestamp_subsec_nanos() != 0 {
            return Err("timestamp must use whole seconds");
        }
        Ok(Self(UnixSecond(timestamp.timestamp())))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatsQuery {
    pub from: Timestamp,
    pub to: Timestamp,
    pub host: Option<Hostname>,
    #[serde(default)]
    pub interval: Interval,
    #[serde(default)]
    pub refresh: bool,
    pub include_funnels: Option<bool>,
    #[serde(default)]
    pub section: crate::breakdowns::Section,
    #[serde(default)]
    pub measure: crate::breakdowns::Measure,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct Range {
    pub from: UnixSecond,
    pub to: UnixSecond,
    interval: Interval,
}

#[derive(Debug)]
pub struct DailyRollupRange;

impl std::fmt::Display for DailyRollupRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("rolled-up history requires daily intervals and whole UTC days")
    }
}

impl std::error::Error for DailyRollupRange {}

impl StatsQuery {
    pub fn range(&self) -> Result<Range, &'static str> {
        let from = self.from.0;
        let to = self.to.0;
        if from.0 < 0 || from.0 >= to.0 {
            return Err("expected 1970-01-01 <= from < to");
        }
        let max_days = match self.interval {
            Interval::Hour => MAX_HOURLY_REPORT_DAYS,
            Interval::Day => MAX_DAILY_REPORT_DAYS,
        };
        if to.0 - from.0 > max_days * UTC_DAY_SECONDS {
            return Err(match self.interval {
                Interval::Hour => "hourly ranges are limited to 31 days",
                Interval::Day => "daily ranges are limited to 366 days",
            });
        }
        Ok(Range {
            from,
            to,
            interval: self.interval,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Counts {
    pub events: i64,
    pub pageviews: i64,
}

impl std::ops::AddAssign for Counts {
    fn add_assign(&mut self, other: Self) {
        self.events += other.events;
        self.pageviews += other.pageviews;
    }
}

#[derive(Serialize)]
pub struct HostStats {
    host: Hostname,
    #[serde(flatten)]
    counts: Counts,
}

#[derive(Serialize)]
struct Bucket {
    start: DateTime<Utc>,
    #[serde(flatten)]
    counts: Counts,
    #[serde(flatten)]
    daily_visits: Option<DailyVisits>,
}

#[derive(Serialize)]
pub struct Stats {
    site: SiteId,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    interval: Interval,
    rolled_up: bool,
    #[serde(flatten)]
    totals: Counts,
    #[serde(flatten)]
    metrics: VisitMetrics,
    hosts: Vec<HostStats>,
    series: Vec<Bucket>,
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

#[derive(Default, Serialize)]
struct VisitMetrics {
    unique_visitors: Option<i64>,
    total_visits: Option<i64>,
    session_pageviews: Option<i64>,
    views_per_visit: Option<f64>,
    bounce_rate: Option<f64>,
    visit_duration_seconds: Option<f64>,
}

#[derive(Clone, Copy, Default, Serialize)]
struct DailyVisits {
    visit_duration_seconds: Option<f64>,
    unique_visitors: i64,
    total_visits: i64,
}

struct ArchivedRows {
    counts: Arc<[Aggregate]>,
}

struct Aggregate {
    bucket: UnixSecond,
    host: Hostname,
    counts: Counts,
    history: History,
}

enum History {
    Raw,
    RolledUp(Option<DailyVisits>),
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    site: SiteId,
    hosts_json: String,
    range: Range,
    archived_through: Sequence,
    retention_revision: i64,
    summary_after: i64,
    summary_first_seq: Option<i64>,
    rolled_up: bool,
}

struct Entry {
    key: CacheKey,
    rows: Arc<ArchivedRows>,
    written: Instant,
}

pub struct StatsService {
    slots: Arc<Semaphore>,
    waiting: Semaphore,
    cache: Mutex<VecDeque<Entry>>,
}

#[derive(Clone, Copy)]
pub enum CacheStatus {
    Hit,
    Miss,
    Refresh,
}

impl CacheStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "HIT",
            Self::Miss => "MISS",
            Self::Refresh => "REFRESH",
        }
    }
}

#[derive(Serialize)]
pub struct Dashboard {
    pub stats: Stats,
    pub breakdowns: crate::breakdowns::Report,
}

pub(crate) struct ReportSnapshot<'a> {
    pub lake: duckdb::Transaction<'a>,
    accepted: Sequence,
    archived: Sequence,
    retention: archive::Retention,
}

pub(crate) struct ScopedReport<'a> {
    pub lake: &'a duckdb::Connection,
    pub scope: StatsScope,
    pub range: Range,
    pub hosts_json: String,
    pub accepted: Sequence,
    pub archived: Sequence,
    pub watermark: Sequence,
    pub retention: archive::Retention,
    pub rolled_up: bool,
}

impl<'a> ReportSnapshot<'a> {
    pub(crate) fn pin<'b>(
        archive: &Archive,
        lake: &'a mut duckdb::Connection,
        local: &'b mut rusqlite::Connection,
    ) -> Result<(Self, rusqlite::Transaction<'b>)> {
        // Pin SQLite first and cap archive reads at the accepted sequence.
        let retention_guard = archive.pin_retention()?;
        let pending = local.transaction()?;
        let accepted = spool::accepted_sequence(&pending)?;
        let lake = lake.transaction()?;
        let archived = archive::watermark(&lake)?;
        let retention = archive::retention(&lake)?;
        drop(retention_guard);
        Ok((
            Self {
                lake,
                accepted,
                archived,
                retention,
            },
            pending,
        ))
    }

    pub(crate) fn for_site(&self, scope: StatsScope, range: Range) -> Result<ScopedReport<'_>> {
        let rolled_up = scope.includes_rollups(&self.lake, range, self.retention)?;
        let hosts_json = serde_json::to_string(&scope.hosts)?;
        Ok(ScopedReport {
            lake: &self.lake,
            scope,
            range,
            hosts_json,
            accepted: self.accepted,
            archived: self.archived,
            watermark: self.archived.min(self.accepted),
            retention: self.retention,
            rolled_up,
        })
    }
}

fn prepare_stats(
    snapshot: &ScopedReport<'_>,
    pending: &rusqlite::Connection,
    tail_table: &str,
) -> Result<(CacheKey, Vec<Aggregate>)> {
    let ScopedReport {
        lake,
        scope,
        range,
        hosts_json,
        accepted,
        archived,
        watermark,
        retention,
        rolled_up,
    } = snapshot;
    // A daily fragment covers a whole archive batch. If SQLite pinned an older
    // sequence, use raw rows to exclude the part of the batch that lies beyond it.
    let summary_first_seq = if range.interval == Interval::Day && archived <= accepted {
        lake.query_row(
            "SELECT min(first_seq) FROM archive.recent_daily_state",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )?
    } else {
        None
    };
    let key = CacheKey {
        site: scope.site.clone(),
        hosts_json: hosts_json.clone(),
        range: *range,
        archived_through: *watermark,
        retention_revision: retention.revision,
        summary_after: retention.before,
        summary_first_seq,
        rolled_up: *rolled_up,
    };
    let tail = query_tail(pending, &key, accepted.0)?;
    stage_stats_tail(lake, pending, &key, accepted.0, tail_table)?;
    Ok((key, tail))
}

impl StatsService {
    pub fn new() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(REPORT_QUERY_SLOTS)),
            waiting: Semaphore::new(REPORT_QUEUE_CAPACITY),
            cache: Mutex::new(VecDeque::new()),
        }
    }

    pub fn slots_in_use(&self) -> usize {
        REPORT_QUERY_SLOTS - self.slots.available_permits()
    }

    pub fn try_report_slot(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.slots).try_acquire_owned().ok()
    }

    pub async fn acquire_report_slot(&self) -> Option<OwnedSemaphorePermit> {
        if let Some(slot) = self.try_report_slot() {
            return Some(slot);
        }

        // Bound the number of pending futures. Dropping this future also frees its queue place.
        let permit = if let Ok(_place) = self.waiting.try_acquire() {
            tokio::time::timeout(
                REPORT_QUEUE_TIMEOUT,
                Arc::clone(&self.slots).acquire_owned(),
            )
            .await
            .ok()
            .and_then(Result::ok)
        } else {
            None
        };
        if permit.is_none()
            && let Some(metrics) = crate::metrics::get()
        {
            metrics.report_rejections.inc();
        }
        permit
    }

    pub fn query(
        &self,
        spool_path: &Path,
        archive: &Archive,
        scope: StatsScope,
        range: Range,
        refresh: bool,
    ) -> Result<(Stats, CacheStatus)> {
        let mut lake = archive.connection()?;
        let mut local = spool::open(spool_path)?;
        let (snapshot, pending) = ReportSnapshot::pin(archive, &mut lake, &mut local)?;
        let scoped = snapshot.for_site(scope, range)?;
        let (key, tail) = prepare_stats(&scoped, &pending, "stats_tail")?;
        pending.commit()?;
        let result = self.compute(&scoped, key, tail, refresh)?;
        snapshot.lake.commit()?;
        Ok(result)
    }

    pub fn dashboard(
        &self,
        spool_path: &Path,
        archive: &Archive,
        scope: StatsScope,
        range: Range,
        refresh: bool,
        config: &crate::model::Site,
    ) -> Result<(Dashboard, CacheStatus)> {
        let mut lake = archive.connection()?;
        let mut local = spool::open(spool_path)?;
        let (snapshot, pending) = ReportSnapshot::pin(archive, &mut lake, &mut local)?;
        let scoped = snapshot.for_site(scope, range)?;
        let (key, tail) = prepare_stats(&scoped, &pending, "stats_tail")?;
        crate::breakdowns::stage_tail(&scoped, &pending)?;
        pending.commit()?;
        let (stats, status) = crate::metrics::operation("report_stats", || {
            self.compute(&scoped, key, tail, refresh)
        })?;
        let breakdowns = crate::metrics::operation("report_breakdowns", || {
            crate::breakdowns::compute(
                &scoped,
                &config.goals,
                &config.funnels,
                (
                    crate::breakdowns::Section::All,
                    crate::breakdowns::Measure::Visitors,
                ),
            )
        })?;
        snapshot.lake.commit()?;
        Ok((Dashboard { stats, breakdowns }, status))
    }

    pub fn overview(
        &self,
        spool_path: &Path,
        archive: &Archive,
        sites: &[crate::model::Site],
        range: Range,
    ) -> Result<Vec<Stats>> {
        let mut lake = archive.connection()?;
        let mut local = spool::open(spool_path)?;
        let (snapshot, pending) = ReportSnapshot::pin(archive, &mut lake, &mut local)?;
        let mut prepared = Vec::with_capacity(sites.len());
        // Stage every site's pending rows before letting go of the SQLite snapshot.
        // Keep the archive transaction open while computing the full response.
        for (index, site) in sites.iter().enumerate() {
            let scope = StatsScope {
                site: site.id.clone(),
                hosts: site.report_hosts(),
            };
            let scoped = snapshot.for_site(scope, range)?;
            let table = format!("overview_tail_{index}");
            let (key, tail) = prepare_stats(&scoped, &pending, &table)?;
            prepared.push((scoped, table, key, tail));
        }
        pending.commit()?;

        let mut reports = Vec::with_capacity(prepared.len());
        for (scoped, table, key, tail) in prepared {
            snapshot.lake.execute_batch(&format!(
                "CREATE TEMP VIEW stats_tail AS SELECT * FROM {table}"
            ))?;
            let (report, _) = self.compute(&scoped, key, tail, false)?;
            snapshot
                .lake
                .execute_batch(&format!("DROP VIEW stats_tail; DROP TABLE {table}"))?;
            reports.push(report);
        }
        snapshot.lake.commit()?;
        Ok(reports)
    }

    fn compute(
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
            archived: watermark,
            accepted,
            rolled_up,
            ..
        } = snapshot;
        let (range, rolled_up) = (*range, *rolled_up);
        let sql_timer = crate::metrics::report_sql_timer("stats");

        let cached = if refresh { None } else { self.cached(&key) };
        let (archived, status) = if let Some(rows) = cached {
            (rows, CacheStatus::Hit)
        } else {
            let rows = query_archive(lake_snapshot, &key)?;
            let status = if refresh {
                CacheStatus::Refresh
            } else {
                CacheStatus::Miss
            };
            (rows, status)
        };
        if let Some(metrics) = crate::metrics::get() {
            metrics
                .cache
                .with_label_values(&[match status {
                    CacheStatus::Hit => "hit",
                    CacheStatus::Miss => "miss",
                    CacheStatus::Refresh => "refresh",
                }])
                .inc();
        }
        let (session_first_seq, visitor_first_seq) = if watermark <= accepted {
            lake_snapshot.query_row(
                "SELECT (SELECT min(first_seq) FROM archive.recent_session_state),
                        (SELECT min(first_seq) FROM archive.recent_visitor_state
                         WHERE ? = (SELECT max(last_seq) FROM archive.recent_visitor_progress))",
                [watermark.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
        } else {
            (None, None)
        };
        prepare_visits(lake_snapshot, &key, session_first_seq, visitor_first_seq)?;
        let rows = archived.counts.iter().chain(&tail);
        let (mut metrics, daily) =
            visit_metrics(lake_snapshot, range.interval, rolled_up, rows.clone())?;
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

    fn cached(&self, key: &CacheKey) -> Option<Arc<ArchivedRows>> {
        let mut cache = self.cache.lock().ok()?;
        cache.retain(|entry| entry.written.elapsed() < ARCHIVE_CACHE_TTL);
        let index = cache.iter().position(|entry| &entry.key == key)?;
        let entry = cache.remove(index)?;
        let rows = Arc::clone(&entry.rows);
        cache.push_back(entry);
        Some(rows)
    }

    fn store(&self, key: CacheKey, rows: Arc<ArchivedRows>) {
        if rows.counts.len() > MAX_CACHED_GROUPS {
            return;
        }
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        cache.retain(|entry| entry.key != key && entry.written.elapsed() < ARCHIVE_CACHE_TTL);
        if cache.len() == ARCHIVE_CACHE_CAPACITY {
            cache.pop_front();
        }
        cache.push_back(Entry {
            key,
            rows,
            written: Instant::now(),
        });
    }
}

pub struct StatsScope {
    pub site: SiteId,
    pub hosts: Vec<Hostname>,
}

impl StatsScope {
    pub fn includes_rollups(
        &self,
        lake: &duckdb::Connection,
        range: Range,
        retention: archive::Retention,
    ) -> Result<bool> {
        if range.from.0 >= retention.before {
            return Ok(false);
        }
        let start_day = range.from.0.div_euclid(UTC_DAY_SECONDS) * UTC_DAY_SECONDS;
        let (first, last): (Option<i64>, Option<i64>) = lake.query_row(
            "SELECT min(day), max(day) FROM archive.daily_counts
             WHERE site = $1
               AND day >= $3 AND day < $4 AND dimension IN ('pageviews', 'events')
               AND host IN (SELECT unnest($2::JSON::VARCHAR[]))",
            duckdb::params![
                self.site.as_str(),
                serde_json::to_string(&self.hosts)?,
                start_day,
                range.to.0,
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let (Some(first), Some(last)) = (first, last) else {
            return Ok(false);
        };
        if range.interval == Interval::Hour
            || first < range.from.0
            || last + UTC_DAY_SECONDS > range.to.0
        {
            return Err(DailyRollupRange.into());
        }
        Ok(true)
    }
}

fn query_tail(
    local: &rusqlite::Connection,
    key: &CacheKey,
    accepted_through: i64,
) -> Result<Vec<Aggregate>> {
    let mut statement = local.prepare(
        "SELECT (received_second / ?1) * ?1 AS bucket, host, count(*),
                sum(CASE WHEN name = 'pageview' THEN 1 ELSE 0 END)
         FROM pending
         WHERE site = ?2 AND host IN (SELECT value FROM json_each(?3))
           AND received_second >= ?4 AND received_second < ?5 AND seq > ?6 AND seq <= ?7
         GROUP BY 1, 2",
    )?;
    let rows = statement.query_map(
        rusqlite::params![
            key.range.interval.seconds(),
            key.site.as_str(),
            key.hosts_json.as_str(),
            key.range.from.0,
            key.range.to.0,
            key.archived_through.0,
            accepted_through,
        ],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    rows.map(|row| aggregate(row?, History::Raw)).collect()
}

fn query_archive(lake: &duckdb::Connection, key: &CacheKey) -> Result<Arc<ArchivedRows>> {
    if key.archived_through.0 == 0 {
        return Ok(Arc::new(ArchivedRows {
            counts: Arc::from([]),
        }));
    }
    let mut statement = lake.prepare(
        "WITH rolled_counts AS (
             SELECT day, host, sum(total)::BIGINT AS events,
                    coalesce(sum(total) FILTER (WHERE dimension = 'pageviews'), 0)::BIGINT AS pageviews
             FROM archive.daily_counts
             WHERE $7 AND site = $2 AND host IN (SELECT unnest($3::JSON::VARCHAR[]))
               AND day >= $4 AND day < $5 AND dimension IN ('pageviews', 'events')
             GROUP BY day, host
         ), rolled_visits AS (
             SELECT day, host, max(events) AS events, max(unique_visitors) AS unique_visitors,
                    max(total_visits) AS total_visits
             FROM archive.daily_visits
             WHERE $7 AND site = $2 AND host IN (SELECT unnest($3::JSON::VARCHAR[]))
               AND day >= $4 AND day < $5
             GROUP BY day, host
             HAVING count(*) = 1
         )
         SELECT (received_second // CAST($1 AS BIGINT)) * CAST($1 AS BIGINT) AS bucket,
                host, count(*), count(*) FILTER (WHERE name = 'pageview'), false, NULL, NULL
         FROM archive.events
         WHERE site = $2 AND host IN (SELECT unnest($3::JSON::VARCHAR[]))
           AND received_second >= $4 AND received_second < $5 AND seq <= $6
           AND NOT ($8 IS NOT NULL AND seq >= $8
               AND received_second >= $9 AND received_second < $10)
         GROUP BY 1, 2
         UNION ALL
         SELECT day, host, sum(events)::BIGINT, sum(pageviews)::BIGINT, false, NULL, NULL
         FROM archive.recent_daily_counts
         WHERE $8 IS NOT NULL AND day >= $9 AND day < $10 AND batch_end <= $6
           AND site = $2 AND host IN (SELECT unnest($3::JSON::VARCHAR[]))
         GROUP BY day, host
         UNION ALL
         SELECT c.day, c.host, c.events, c.pageviews, true, v.unique_visitors, v.total_visits
         FROM rolled_counts c
         LEFT JOIN rolled_visits v ON c.day = v.day AND c.host = v.host AND c.events = v.events",
    )?;
    let rows = statement.query_map(
        duckdb::params![
            key.range.interval.seconds(),
            key.site.as_str(),
            key.hosts_json.as_str(),
            key.range.from.0,
            key.range.to.0,
            key.archived_through.0,
            key.rolled_up,
            key.summary_first_seq,
            ((key.range.from.0 + UTC_DAY_SECONDS - 1) / UTC_DAY_SECONDS * UTC_DAY_SECONDS)
                .max(key.summary_after),
            key.range.to.0 / UTC_DAY_SECONDS * UTC_DAY_SECONDS,
        ],
        |row| {
            let history = if row.get(4)? {
                let visitors: Option<i64> = row.get(5)?;
                let visits: Option<i64> = row.get(6)?;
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
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?),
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

fn stage_stats_tail(
    lake: &duckdb::Connection,
    local: &rusqlite::Connection,
    key: &CacheKey,
    accepted: i64,
    table: &str,
) -> Result<()> {
    lake.execute_batch(&format!(
        "CREATE OR REPLACE TEMP TABLE {table}
         (host VARCHAR, received_second BIGINT, name VARCHAR, details VARCHAR)"
    ))?;
    if accepted <= key.archived_through.0 {
        return Ok(());
    }
    let mut statement = local.prepare(
        "SELECT host, received_second, name, details FROM pending
         WHERE site = ?1 AND host IN (SELECT value FROM json_each(?2))
           AND received_second >= ?3 AND received_second < ?4 AND seq > ?5 AND seq <= ?6",
    )?;
    let mut rows = statement.query(rusqlite::params![
        key.site.as_str(),
        key.hosts_json,
        key.range.from.0,
        key.range.to.0,
        key.archived_through.0,
        accepted,
    ])?;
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

fn prepare_visits(
    lake: &duckdb::Connection,
    key: &CacheKey,
    first_seq: Option<i64>,
    visitor_first_seq: Option<i64>,
) -> Result<()> {
    let from = ((key.range.from.0 + UTC_DAY_SECONDS - 1) / UTC_DAY_SECONDS * UTC_DAY_SECONDS)
        .max(key.summary_after);
    let to = key.range.to.0 / UTC_DAY_SECONDS * UTC_DAY_SECONDS;
    lake.execute_batch("DROP TABLE IF EXISTS temp.report_visits")?;
    lake.execute(
        include_str!("stats_visits.sql"),
        duckdb::params![
            key.site.as_str(),
            key.hosts_json,
            key.range.from.0,
            key.range.to.0,
            key.archived_through.0,
            first_seq,
            from,
            to,
            visitor_first_seq,
        ],
    )?;
    lake.execute(
        "CREATE OR REPLACE TEMP TABLE report_sessions AS
         WITH pieces AS (
             SELECT day, host, session, count(*) AS events, count(*) FILTER (WHERE pageview) AS views,
                    min(received_second) AS first_second, max(received_second) AS last_second
             FROM report_visits WHERE session IS NOT NULL GROUP BY day, host, session
             UNION ALL
             SELECT day, host, session_id, events, views, first_second, last_second
             FROM archive.recent_session_metrics
             WHERE $1 IS NOT NULL AND batch_end <= $2 AND day >= $3 AND day < $4
               AND site = $5 AND host IN (SELECT unnest($6::JSON::VARCHAR[]))
         )
         SELECT day, host, session, sum(events)::BIGINT AS events, sum(views)::BIGINT AS views,
                min(first_second) AS first_second, max(last_second) AS last_second
         FROM pieces GROUP BY day, host, session",
        duckdb::params![first_seq, key.archived_through.0, from, to, key.site.as_str(), key.hosts_json],
    )?;
    Ok(())
}

fn visit_metrics<'a>(
    lake: &duckdb::Connection,
    interval: Interval,
    rolled_up: bool,
    rows: impl Iterator<Item = &'a Aggregate>,
) -> Result<(VisitMetrics, HashMap<i64, Option<DailyVisits>>)> {
    let mut daily = HashMap::<_, Option<DailyVisits>>::new();
    if interval == Interval::Day {
        let mut statement = lake.prepare(
            "SELECT day, coalesce(visitors, 0), coalesce(visits, 0), duration FROM
               (SELECT day, count(DISTINCT (host, visitor)) AS visitors
                FROM report_visits WHERE visitor IS NOT NULL GROUP BY day) v
             FULL JOIN (SELECT day, count(*) AS visits, avg(last_second - first_second) AS duration
                        FROM report_sessions GROUP BY day) s USING (day)",
        )?;
        let mut buckets = statement.query([])?;
        while let Some(row) = buckets.next()? {
            daily.insert(
                row.get(0)?,
                Some(DailyVisits {
                    unique_visitors: row.get(1)?,
                    total_visits: row.get(2)?,
                    visit_duration_seconds: row.get(3)?,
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
    }

    if rolled_up {
        return Ok((VisitMetrics::default(), daily));
    }
    let unique_visitors = lake.query_row(
        "SELECT count(DISTINCT (host, visitor)) FROM report_visits WHERE visitor IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    let (visits, views, bounces, duration): (i64, i64, i64, f64) = lake.query_row(
        "WITH sessions AS (
             SELECT sum(events) AS events, sum(views) AS views, max(last_second) - min(first_second) AS duration
             FROM report_sessions GROUP BY host, session
         )
         SELECT count(*), coalesce(sum(views), 0)::BIGINT,
                count(*) FILTER (WHERE events = 1 AND views = 1),
                coalesce(sum(duration), 0)::DOUBLE
         FROM sessions",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    Ok((
        VisitMetrics {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn report_queue_bounds_waiters_and_hands_off_slots_in_order() {
        let service = StatsService::new();
        let mut running = Vec::new();
        for _ in 0..REPORT_QUERY_SLOTS {
            running.push(service.acquire_report_slot().await.unwrap());
        }

        let mut queued = VecDeque::new();
        for _ in 0..REPORT_QUEUE_CAPACITY {
            let mut request = Box::pin(service.acquire_report_slot());
            tokio::select! {
                biased;
                _ = &mut request => panic!("request should be queued"),
                () = std::future::ready(()) => {}
            }
            queued.push_back(request);
        }
        assert!(service.acquire_report_slot().await.is_none());
        drop(queued.pop_front());
        assert_eq!(service.waiting.available_permits(), 1);
        drop(running.pop());
        for request in queued {
            drop(request.await.unwrap());
        }
        assert_eq!(service.waiting.available_permits(), REPORT_QUEUE_CAPACITY);
    }

    #[tokio::test]
    async fn report_queue_timeout_releases_its_place() {
        let service = StatsService::new();
        let _running = service
            .slots
            .acquire_many(REPORT_QUERY_SLOTS as u32)
            .await
            .unwrap();
        assert!(service.acquire_report_slot().await.is_none());
        assert_eq!(service.waiting.available_permits(), REPORT_QUEUE_CAPACITY);
    }

    #[test]
    fn poisoned_cache_is_bypassed_for_reads_and_writes() {
        let service = StatsService::new();
        let key = || CacheKey {
            site: SiteId::try_from("one".to_owned()).unwrap(),
            hosts_json: r#"["a.test","b.test"]"#.into(),
            range: Range {
                from: UnixSecond(0),
                to: UnixSecond(UTC_DAY_SECONDS),
                interval: Interval::Day,
            },
            archived_through: Sequence(0),
            retention_revision: 0,
            summary_after: 0,
            summary_first_seq: None,
            rolled_up: false,
        };
        let _ = std::panic::catch_unwind(|| {
            let _guard = service.cache.lock().unwrap();
            panic!("simulate a panic during cache update");
        });
        service.store(
            key(),
            Arc::new(ArchivedRows {
                counts: Arc::from([]),
            }),
        );
        let cache = service
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(cache.is_empty());
        drop(cache);
        assert!(service.cached(&key()).is_none());
    }

    #[test]
    fn daily_reports_keep_exact_distinct_counts_and_show_gaps() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (
                seq BIGINT, site VARCHAR, host VARCHAR, name VARCHAR,
                received_second BIGINT, details VARCHAR
             );
             INSERT INTO archive.events VALUES
                (1, 'one', 'a.test', 'pageview', 172801, '{\"visitor_id\":\"v1\",\"session_id\":\"s1\"}'),
                (2, 'one', 'a.test', 'pageview', 172802, '{\"visitor_id\":\"v1\",\"session_id\":\"s1\"}');",
        )?;
        lake.execute_batch("ALTER TABLE archive.events ADD COLUMN visitor_id UUID")?;
        lake.execute_batch(include_str!("event_columns.sql"))?;
        lake.execute_batch(include_str!("retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.daily_counts VALUES
                (0, 'one', 'a.test', 'pageviews', 'pageview', NULL, 2),
                (0, 'one', 'b.test', 'pageviews', 'pageview', NULL, 1),
                (86400, 'one', 'a.test', 'pageviews', 'pageview', NULL, 5);
             INSERT INTO archive.daily_visits VALUES
                (0, 'one', 'a.test', 2, 1, 2),
                (0, 'one', 'b.test', 1, 1, 1);",
        )?;
        let local = rusqlite::Connection::open_in_memory()?;
        local.execute_batch(
            "CREATE TABLE pending (seq INTEGER, site TEXT, host TEXT, name TEXT,
                                   received_second INTEGER, details TEXT);
             INSERT INTO pending VALUES
                (3, 'one', 'a.test', 'signup', 172803, '{\"visitor_id\":\"v1\",\"session_id\":\"s1\"}'),
                (4, 'one', 'a.test', 'signup', 172804, '{\"visitor_id\":\"v2\",\"session_id\":\"s2\"}');",
        )?;
        let key = CacheKey {
            site: SiteId::try_from("one".to_owned())?,
            hosts_json: r#"["a.test","b.test"]"#.into(),
            range: Range {
                from: UnixSecond(0),
                to: UnixSecond(3 * UTC_DAY_SECONDS),
                interval: Interval::Day,
            },
            archived_through: Sequence(2),
            retention_revision: 1,
            summary_after: 0,
            summary_first_seq: None,
            rolled_up: true,
        };
        let hosts = [
            Hostname::try_from("a.test".to_owned())?,
            Hostname::try_from("b.test".to_owned())?,
        ];
        let archived = query_archive(&lake, &key)?;
        let tail = query_tail(&local, &key, 4)?;
        stage_stats_tail(&lake, &local, &key, 4, "stats_tail")?;
        prepare_visits(&lake, &key, None, None)?;
        let (_, daily) = visit_metrics(
            &lake,
            Interval::Day,
            true,
            archived.counts.iter().chain(&tail),
        )?;
        let first = daily[&0].unwrap();
        assert_eq!((first.unique_visitors, first.total_visits), (2, 3));
        assert!(daily[&UTC_DAY_SECONDS].is_none());
        let last = daily[&(2 * UTC_DAY_SECONDS)].unwrap();
        assert_eq!((last.unique_visitors, last.total_visits), (2, 2));

        let report = summarize(
            key.site.clone(),
            hosts.to_vec(),
            key.range,
            true,
            archived.counts.iter(),
            VisitMetrics::default(),
            daily,
        );
        let json = serde_json::to_value(report)?;
        assert!(json["total_visits"].is_null());
        assert_eq!(json["series"][0]["total_visits"], 3);
        assert!(json["series"][1].get("total_visits").is_none());
        assert_eq!(json["series"][2]["unique_visitors"], 2);

        local.execute("UPDATE pending SET received_second = 5 WHERE seq = 3", [])?;
        let tail = query_tail(&local, &key, 4)?;
        stage_stats_tail(&lake, &local, &key, 4, "stats_tail")?;
        prepare_visits(&lake, &key, None, None)?;
        let (_, daily) = visit_metrics(
            &lake,
            Interval::Day,
            true,
            archived.counts.iter().chain(&tail),
        )?;
        assert!(daily[&0].is_none());
        Ok(())
    }

    #[test]
    fn daily_fragments_merge_with_legacy_rows_and_partial_day_edges() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR);
             CREATE TEMP TABLE stage AS SELECT * FROM archive.events LIMIT 0;
             INSERT INTO archive.events VALUES (1,'one','a.test',100,'pageview');
             INSERT INTO stage VALUES
                (2,'one','a.test',200,'pageview'),
                (3,'one','a.test',300,'signup'),
                (4,'one','a.test',86401,'pageview'),
                (5,'one','a.test',86500,'pageview'),
                (6,'other','b.test',210,'pageview');
             INSERT INTO archive.events SELECT * FROM stage;",
        )?;
        lake.execute_batch(include_str!("retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute(include_str!("recent_summary.sql"), [6])?;
        let mut key = CacheKey {
            site: SiteId::try_from("one".to_owned())?,
            hosts_json: r#"["a.test"]"#.into(),
            range: Range {
                from: UnixSecond(0),
                to: UnixSecond(86_450),
                interval: Interval::Day,
            },
            archived_through: Sequence(6),
            retention_revision: 0,
            summary_after: 0,
            summary_first_seq: Some(2),
            rolled_up: false,
        };
        let totals = |key: &CacheKey| -> Result<_> {
            let archive = query_archive(&lake, key)?;
            Ok(archive
                .counts
                .iter()
                .map(|row| row.counts)
                .fold((0, 0), |(events, views), row| {
                    (events + row.events, views + row.pageviews)
                }))
        };
        assert_eq!(totals(&key)?, (4, 3));
        key.summary_first_seq = None;
        key.archived_through = Sequence(2);
        assert_eq!(totals(&key)?, (2, 2));
        Ok(())
    }

    #[test]
    fn canonical_hostname_counts_include_historical_www_rows() {
        let bare = Hostname::try_from("example.com".to_owned()).unwrap();
        let www = Hostname::try_from("www.example.com".to_owned()).unwrap();
        let id = SiteId::try_from("one".to_owned()).unwrap();
        let sites = crate::model::Sites::from_ordered(vec![crate::model::Site {
            id: id.clone(),
            host: bare.clone(),
            goals: vec![],
            funnels: vec![],
        }])
        .unwrap();
        let mut report = summarize(
            id,
            vec![bare.clone(), www],
            Range {
                from: UnixSecond(0),
                to: UnixSecond(86_400),
                interval: Interval::Day,
            },
            false,
            std::iter::empty(),
            VisitMetrics::default(),
            HashMap::new(),
        );
        report.hosts[0].counts = Counts {
            events: 2,
            pageviews: 1,
        };
        report.hosts[1].counts = Counts {
            events: 3,
            pageviews: 2,
        };
        report.canonicalize_hosts(&sites);
        assert_eq!(report.hosts.len(), 1);
        assert_eq!(report.hosts[0].host, bare);
        assert_eq!(report.hosts[0].counts.events, 5);
        assert_eq!(report.hosts[0].counts.pageviews, 3);
    }

    #[test]
    fn merges_visits_across_archive_and_tail_without_adding_distinct_counts() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR, details VARCHAR);
             CREATE TEMP TABLE stats_tail (host VARCHAR, received_second BIGINT, name VARCHAR, details VARCHAR);
             INSERT INTO archive.events VALUES
                (1, 'one', 'a.test', 10, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s1')),
                (2, 'one', 'b.test', 10, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s1')),
                (3, 'one', 'b.test', 20, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s1'));
             INSERT INTO stats_tail VALUES
                ('a.test', 30, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s1')),
                ('a.test', 40, 'signup', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s1')),
                ('a.test', 60, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s2'));",
        )?;
        lake.execute_batch(
            &include_str!("recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "ALTER TABLE archive.events ADD COLUMN visitor_id UUID;
             UPDATE archive.events SET visitor_id = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',
                 details = json_merge_patch(details, '{\"visitor_id\":null}') WHERE seq IN (1,2);",
        )?;
        lake.execute_batch(include_str!("event_columns.sql"))?;
        let mut key = CacheKey {
            site: SiteId::try_from("one".to_owned())?,
            hosts_json: r#"["a.test"]"#.into(),
            range: Range {
                from: UnixSecond(0),
                to: UnixSecond(86_400),
                interval: Interval::Day,
            },
            archived_through: Sequence(3),
            retention_revision: 0,
            summary_after: 0,
            summary_first_seq: None,
            rolled_up: false,
        };
        prepare_visits(&lake, &key, None, None)?;
        let (selected, daily) = visit_metrics(&lake, Interval::Day, false, std::iter::empty())?;
        assert_eq!(selected.unique_visitors, Some(1));
        assert_eq!(selected.total_visits, Some(2));
        assert_eq!(selected.views_per_visit, Some(1.5));
        assert_eq!(selected.bounce_rate, Some(50.0));
        assert_eq!(selected.visit_duration_seconds, Some(15.0));
        assert_eq!(daily[&0].unwrap().visit_duration_seconds, Some(15.0));

        key.hosts_json = r#"["a.test","b.test"]"#.into();
        prepare_visits(&lake, &key, None, None)?;
        let (all, _) = visit_metrics(&lake, Interval::Day, false, std::iter::empty())?;
        assert_eq!(all.unique_visitors, Some(2));
        assert_eq!(all.total_visits, Some(3));

        lake.execute(
            "INSERT INTO stats_tail VALUES
                 ('a.test', 86401, 'pageview', json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s2'))",
            [],
        )?;
        key.range.to = UnixSecond(2 * UTC_DAY_SECONDS);
        prepare_visits(&lake, &key, None, None)?;
        let (all_days, daily) = visit_metrics(&lake, Interval::Day, false, std::iter::empty())?;
        assert_eq!(all_days.unique_visitors, Some(2));
        assert_eq!(all_days.total_visits, Some(3));
        assert_eq!(daily[&0].unwrap().unique_visitors, 2);
        assert_eq!(daily[&UTC_DAY_SECONDS].unwrap().unique_visitors, 1);
        assert_eq!(daily[&UTC_DAY_SECONDS].unwrap().total_visits, 1);
        assert_eq!(
            daily[&UTC_DAY_SECONDS].unwrap().visit_duration_seconds,
            Some(0.0)
        );

        lake.execute_batch(
            "CREATE TEMP TABLE stage AS SELECT seq, site, host, received_second, name, details FROM archive.events WHERE seq >= 2;",
        )?;
        lake.execute(include_str!("recent_session_metrics.sql"), [3])?;
        lake.execute(include_str!("recent_daily_visitors.sql"), [3])?;
        lake.execute_batch(
            "DELETE FROM stage;
             INSERT INTO stage VALUES
                (4,'one','a.test',86402,'signup',json_object('session_id','s1')),
                (5,'one','a.test',86403,'signup',json_object('session_id','custom-only')),
                (6,'one','a.test',86404,'pageview',json_object('visitor_id','anonymous-session')),
                (7,'one','b.test',25,'signup',json_object('session_id','s1'));
             INSERT INTO archive.events BY NAME SELECT * FROM stage WHERE seq > 3;",
        )?;
        lake.execute(include_str!("recent_session_metrics.sql"), [7])?;
        lake.execute(include_str!("recent_daily_visitors.sql"), [7])?;
        // Typed-only legacy events can be summarized during a backfill.
        lake.execute(
            "INSERT INTO archive.recent_daily_visitors VALUES
             (0,'one','b.test',3,'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',NULL)",
            [],
        )?;
        key.archived_through = Sequence(7);
        for (start, end) in [(0, 86403), (0, 2 * UTC_DAY_SECONDS), (10, 86403), (10, 26)] {
            key.range.from = UnixSecond(start);
            key.range.to = UnixSecond(end);
            let metrics = |first| -> Result<_> {
                prepare_visits(&lake, &key, first, first)?;
                let (metrics, daily) =
                    visit_metrics(&lake, Interval::Day, false, std::iter::empty())?;
                Ok((serde_json::to_value(metrics)?, serde_json::to_value(daily)?))
            };
            assert_eq!(metrics(Some(2))?, metrics(None)?);
        }
        lake.execute_batch("DELETE FROM report_visits; DELETE FROM report_sessions")?;
        let (empty, _) = visit_metrics(&lake, Interval::Day, false, std::iter::empty())?;
        assert_eq!(empty.total_visits, Some(0));
        assert_eq!(empty.bounce_rate, None);
        Ok(())
    }
}
