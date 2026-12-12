//! Pin the SQLite and DuckLake snapshots and scope reads to a single site.
use super::{DailyRollupRange, Interval, Range, SiteScope, host_list, metric_sql};
use crate::{
    archive::{self, Archive},
    config::UTC_DAY_SECONDS,
    model::Sequence,
    spool,
};
use anyhow::Result;

impl SiteScope {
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
