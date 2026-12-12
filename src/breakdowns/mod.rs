//! Historical breakdowns. Plan the scan once and share its page paths with funnels.
mod dimensions;
mod paths;
mod query;
#[cfg(test)]
mod tests;
mod types;

use crate::reporting::{PENDING_FILTER, Range, ScopedReport};
use anyhow::Result;
pub use dimensions::{Dimension, Measure, Section};
pub use types::Report;
use types::{ReferrerCoverage, Row, VisitorAccuracy};

struct BreakdownQuery<'a> {
    lake: &'a duckdb::Connection,
    site: &'a str,
    hosts: duckdb::types::Value,
    range: Range,
    watermark: i64,
    rolled_up: bool,
    first_summary: Option<i64>,
    complete_from: i64,
    complete_before: i64,
    section: Section,
    measure: Measure,
}

impl<'a> BreakdownQuery<'a> {
    fn new(report: &'a ScopedReport<'_>, (section, measure): (Section, Measure)) -> Result<Self> {
        let (complete_from, complete_before) = report.range.complete_hours(report.retention.before);
        Ok(Self {
            lake: report.lake,
            site: report.scope.site.as_str(),
            hosts: crate::reporting::host_list(&report.scope.hosts),
            range: report.range,
            watermark: report.watermark.0,
            rolled_up: report.rolled_up,
            first_summary: report.summary_first_seq()?,
            complete_from,
            complete_before,
            section,
            measure,
        })
    }
}

pub(crate) fn compute(
    report: &ScopedReport<'_>,
    goals: &[crate::model::EventName],
    definitions: &[crate::funnels::Funnel],
    selection: (Section, Measure),
) -> Result<Report> {
    let query = BreakdownQuery::new(report, selection)?;
    let sql_timer = crate::metrics::report_sql_timer("breakdowns");
    let (visitor_count_accuracy, paths) = query.prepare_paths(!definitions.is_empty())?;
    let (sections, referrer_coverage) =
        query.load_sections(goals, visitor_count_accuracy, paths)?;
    let rolled_up = report.rolled_up;
    let funnels = if rolled_up {
        Some(Vec::new())
    } else {
        crate::funnels::count(
            report.lake,
            &report.scope,
            report.range,
            report.watermark,
            definitions,
            paths,
        )?
    };
    drop(sql_timer);
    Ok(Report {
        visitor_count_accuracy,
        funnel_limit_reached: funnels.is_none(),
        funnels: funnels.unwrap_or_default(),
        funnel_raw_from: (rolled_up && !definitions.is_empty()).then_some(report.retention.before),
        rolled_up,
        sections,
        referrer_coverage,
    })
}

pub(crate) fn stage_tail(report: &ScopedReport<'_>, pending: &rusqlite::Connection) -> Result<()> {
    let lake = report.lake;
    lake.execute_batch(
        "CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR, received_second BIGINT);",
    )?;
    if report.accepted <= report.watermark {
        return Ok(());
    }
    let filter = report.pending();
    let mut statement = pending.prepare(&format!(
        "SELECT seq,host,path,name,details,received_second {PENDING_FILTER}"
    ))?;
    let mut rows = statement.query(filter.params())?;
    let mut appender = lake.appender_to_catalog_and_db("report_tail", "temp", "main")?;
    while let Some(row) = rows.next()? {
        appender.append_row(duckdb::params![
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, i64>(5)?,
        ])?;
    }
    appender.flush()?;
    Ok(())
}
