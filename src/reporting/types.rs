use crate::{
    config::{MAX_DAILY_REPORT_DAYS, MAX_HOURLY_REPORT_DAYS, UTC_DAY_SECONDS},
    model::{Hostname, Site, SiteId, Sites, UnixSecond},
};
use chrono::{DateTime, NaiveDate};
use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(schemars::JsonSchema))]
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

/// Every accepted event contributes to events. Pageviews are the pageview subset,
/// and custom events are the remaining events.
#[cfg_attr(test, derive(schemars::JsonSchema))]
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
}
