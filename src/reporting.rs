//! Shared historical report inputs, snapshot boundaries, and event metrics.

pub(crate) mod service;
pub(crate) mod sql;

use anyhow::Result;
use chrono::{DateTime, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::{
    archive::{self, Archive},
    config::{MAX_DAILY_REPORT_DAYS, MAX_HOURLY_REPORT_DAYS, UTC_DAY_SECONDS},
    model::{Hostname, Sequence, Site, SiteId, Sites, UnixSecond},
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
    pub(crate) fn seconds(self) -> i64 {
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
pub struct ReportQuery {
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
    pub(crate) interval: Interval,
}

#[derive(Debug)]
pub struct DailyRollupRange;

impl std::fmt::Display for DailyRollupRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("rolled-up history requires daily intervals and whole UTC days")
    }
}

impl std::error::Error for DailyRollupRange {}

impl ReportQuery {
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

// These labels also identify the two count buckets persisted by retention.
const PAGEVIEWS_BUCKET: &str = "pageviews";
const CUSTOM_EVENTS_BUCKET: &str = "events";

/// Expand internal metric tokens in SQL shared by raw reads, summaries, and retention.
pub(crate) fn metric_sql(sql: &str) -> String {
    use crate::model::EventName;
    // Report ranges use Unix seconds [$3, $4). Expose the corresponding
    // UTC days directly so DuckLake can prune monthly partitions.
    sql.replace(
        "{partition_range}",
        "received_day BETWEEN DATE '1970-01-01' + CAST(floor($3 / 86400) AS INTEGER)
                        AND DATE '1970-01-01' + CAST(floor(($4 - 1) / 86400) AS INTEGER)",
    )
    .replace("{is_pageview}", "name = '{pageview_name}'")
    .replace("{is_custom_event}", "name <> '{pageview_name}'")
    .replace("{pageview_name}", EventName::PAGEVIEW)
    .replace("{pageviews_bucket}", PAGEVIEWS_BUCKET)
    .replace("{custom_events_bucket}", CUSTOM_EVENTS_BUCKET)
}

/// Every accepted event contributes to events. Pageviews are the pageview subset,
/// and custom events are the remaining events.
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

impl Range {
    pub(crate) fn complete_hours(self, retained_from: i64) -> (i64, i64) {
        let hour = Interval::Hour.seconds();
        let start = self.from.0.max(retained_from);
        ((start + hour - 1) / hour * hour, self.to.0 / hour * hour)
    }
}

pub(crate) fn host_list(hosts: &[Hostname]) -> duckdb::types::Value {
    use duckdb::types::Value;
    Value::List(
        hosts
            .iter()
            .map(|host| Value::Text(host.as_str().to_owned()))
            .collect(),
    )
}

pub struct SiteScope {
    pub site: SiteId,
    pub hosts: Vec<Hostname>,
}

impl SiteScope {
    pub fn select(
        sites: &Sites,
        site_id: &SiteId,
        host: Option<&Hostname>,
    ) -> Result<Self, &'static str> {
        let site = sites.get(site_id).ok_or("site is not configured")?;
        if host.is_some_and(|host| sites.canonical_host(host) != site.host) {
            return Err("host is outside the site");
        }
        Ok(Self::from_site(site))
    }

    pub fn from_site(site: &Site) -> Self {
        Self {
            site: site.id.clone(),
            hosts: site.report_hosts(),
        }
    }

    fn includes_rollups(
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
            &metric_sql("SELECT min(day), max(day) FROM archive.daily_counts
             WHERE site = $1
               AND day >= $3 AND day < $4 AND dimension IN ('{pageviews_bucket}', '{custom_events_bucket}')
               AND host IN (SELECT unnest($2::VARCHAR[]))"),
            duckdb::params![
                self.site.as_str(),
                host_list(&self.hosts),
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

pub(crate) struct ReportSnapshot<'a> {
    pub lake: duckdb::Transaction<'a>,
    accepted: Sequence,
    archived: Sequence,
    retention: archive::Retention,
}

pub(crate) struct ScopedReport<'a> {
    pub lake: &'a duckdb::Connection,
    pub scope: SiteScope,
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

    pub(crate) fn for_site(&self, scope: SiteScope, range: Range) -> Result<ScopedReport<'_>> {
        let hosts_json = serde_json::to_string(&scope.hosts)?;
        let rolled_up = scope.includes_rollups(&self.lake, range, self.retention)?;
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

impl ScopedReport<'_> {
    /// All hourly summaries and the ingest watermark commit atomically.
    /// A snapshot pinned partway through a batch must use raw rows instead.
    pub(crate) fn summary_first_seq(&self) -> Result<Option<i64>> {
        if self.archived > self.accepted {
            return Ok(None);
        }
        Ok(self.lake.query_row(
            "SELECT min(first_seq) FROM archive.recent_hourly_state",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn pending(&self) -> PendingScope<'_> {
        PendingScope {
            site: self.scope.site.as_str(),
            hosts_json: &self.hosts_json,
            range: self.range,
            archived_through: self.watermark,
            accepted_through: self.accepted,
        }
    }
}

pub(crate) const PENDING_FILTER: &str = "FROM pending
    WHERE site = ?1 AND host IN (SELECT value FROM json_each(?2))
      AND received_second >= ?3 AND received_second < ?4 AND seq > ?5 AND seq <= ?6";

pub(crate) struct PendingScope<'a> {
    pub site: &'a str,
    pub hosts_json: &'a str,
    pub range: Range,
    pub archived_through: Sequence,
    pub accepted_through: Sequence,
}

impl PendingScope<'_> {
    pub(crate) fn params(&self) -> [&dyn rusqlite::ToSql; 6] {
        [
            &self.site,
            &self.hosts_json,
            &self.range.from.0,
            &self.range.to.0,
            &self.archived_through.0,
            &self.accepted_through.0,
        ]
    }
}
