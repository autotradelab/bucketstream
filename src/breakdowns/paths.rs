//! Choose between scanning all paths, an hourly shortlist and batched prefix pruning.
use super::{BreakdownQuery, Dimension, Measure, Section, VisitorAccuracy};
use crate::{
    config::{BREAKDOWN_RANK_LIMIT, UTC_DAY_SECONDS},
    reporting::{Range, metric_sql, sql::ReportPaths},
};
use anyhow::Result;
use std::sync::LazyLock;

impl BreakdownQuery<'_> {
    pub(super) fn prepare_paths(
        &self,
        has_funnels: bool,
    ) -> Result<(VisitorAccuracy, ReportPaths)> {
        if self.rolled_up {
            return Ok((VisitorAccuracy::Unavailable, ReportPaths::All));
        }
        let wide_pages = self.range.to.0 - self.range.from.0 > UTC_DAY_SECONDS
            && matches!(
                self.section,
                Section::All | Section::Single(Dimension::Pages)
            );
        let hourly_scope = if let Some(first) = self.first_summary.filter(|_| wide_pages) {
            Some(load_hourly_report_scope(
                self.lake,
                self.site,
                &self.hosts,
                self.range,
                self.watermark,
                first,
                (self.complete_from, self.complete_before),
            )?)
        } else {
            None
        };

        let (accuracy, all_pages_covered) = self.visitor_accuracy(hourly_scope.as_ref())?;
        if !wide_pages || accuracy != VisitorAccuracy::Estimated {
            return Ok((accuracy, ReportPaths::All));
        }
        // Reserve buffer-manager space for wide Parquet row groups during spills.
        // operator_memory_limit affects only this report connection.
        self.lake
            .execute_batch("SET operator_memory_limit = '128 MiB';")?;
        let use_shortlist = match &hourly_scope {
            Some(hourly) if all_pages_covered => stage_page_shortlist(
                self.lake,
                self.site,
                &self.hosts,
                self.watermark,
                (self.complete_from, self.complete_before),
                hourly.first,
                BREAKDOWN_RANK_LIMIT,
            )?,
            _ => false,
        };

        let (paths, ranked) = if use_shortlist {
            self.lake.execute(
                "CREATE TEMP TABLE report_short_page_totals AS
                 SELECT prefix AS label, CASE WHEN $1 THEN 0 ELSE sum(pageviews)::BIGINT END AS total
                 FROM report_page_shortlist WHERE prefix IS NOT NULL GROUP BY prefix",
                [self.first_summary.is_some()],
            )?;
            self.lake
                .execute_batch("DROP TABLE report_page_shortlist;")?;

            (ReportPaths::Shortlist, (None, None))
        } else {
            (
                ReportPaths::Prefetched,
                self.prefetch_paths(hourly_scope.as_ref(), has_funnels)?,
            )
        };
        // The shortlist supplies exact page counts. The scoped scan keeps all
        // telemetry and uncovered rows, plus any paths the fallback prefetched.
        let archive_filter = if let Some(hourly) = &hourly_scope {
            let bounds = merge_bounds(hourly.partial, ranked);
            let bounds = if self.measure == Measure::Visitors {
                merge_bounds(bounds, hourly.visitors)
            } else {
                bounds
            };
            format!(" WHERE {}", sequence_filter(hourly.first, bounds))
        } else {
            String::new()
        };
        self.lake.execute_batch(&format!(
            "CREATE TEMP VIEW report_ranked_archive_events AS SELECT * FROM archive.events{archive_filter}"
        ))?;

        Ok((accuracy, paths))
    }

    fn visitor_accuracy(
        &self,
        hourly: Option<&HourlyReportScope>,
    ) -> Result<(VisitorAccuracy, bool)> {
        if let Some(hourly) = hourly {
            let filter = sequence_filter(hourly.first, hourly.partial);
            let sql = format!(include_str!("uncovered_pageviews.sql"), filter = filter);
            let uncovered: i64 = self.lake.query_row(
                &metric_sql(&sql),
                duckdb::params![
                    self.site,
                    &self.hosts,
                    self.range.from.0,
                    self.range.to.0,
                    self.watermark,
                    hourly.first,
                    self.complete_from,
                    self.complete_before,
                ],
                |row| row.get(0),
            )?;
            Ok((
                VisitorAccuracy::for_pageviews(hourly.pageviews + uncovered),
                uncovered == 0,
            ))
        } else {
            let pageviews = self.lake.query_row(
                &metric_sql(include_str!("pageview_count.sql")),
                duckdb::params![
                    self.site,
                    &self.hosts,
                    self.range.from.0,
                    self.range.to.0,
                    self.watermark,
                    self.first_summary,
                    self.complete_from,
                    self.complete_before
                ],
                |row| row.get::<_, i64>(0),
            )?;
            Ok((VisitorAccuracy::for_pageviews(pageviews), false))
        }
    }

    fn prefetch_paths(
        &self,
        hourly_scope: Option<&HourlyReportScope>,
        has_funnels: bool,
    ) -> Result<SequenceBounds> {
        self.stage_prefixes(hourly_scope, has_funnels)?;
        // A prefix's count bounds every label within it. Seed the cutoff with
        // prefixes known to contain one label, and retain every visitor-bearing
        // prefix so count ranking cannot discard a visitor-ranked result.
        self.lake.execute(
            PAGE_PREFIXES_SQL,
            duckdb::params![
                self.site,
                &self.hosts,
                self.range.from.0,
                self.range.to.0,
                self.watermark,
                BREAKDOWN_RANK_LIMIT,
                self.rolled_up,
                self.first_summary,
                self.complete_from,
                self.complete_before,
            ],
        )?;

        // A complete prefix is the exact label. When it has neither visitors
        // nor session edges, its weighted count is sufficient for the report.
        self.lake.execute_batch(SHORT_PAGE_TOTALS_SQL)?;
        self.lake.execute_batch(CREATE_RANKED_EVENT_PATHS_SQL)?;
        let ranked_batches = {
            let mut query = self.lake.prepare(
                "SELECT DISTINCT f.first_seq
                 FROM report_page_prefix_fragments f LEFT JOIN report_page_prefixes p USING (prefix)
                 LEFT JOIN report_short_page_totals short ON short.label = f.prefix
                 WHERE f.has_session_edge OR (p.prefix IS NOT NULL AND short.label IS NULL) ORDER BY 1",
            )?;
            query
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<duckdb::Result<Vec<_>>>()?
        };
        let mut paths = self.lake.prepare(&metric_sql(&RANKED_EVENT_PATHS_SQL))?;
        for first in ranked_batches {
            paths.execute(duckdb::params![
                self.site,
                &self.hosts,
                self.range.from.0,
                self.range.to.0,
                self.watermark,
                self.first_summary,
                self.complete_from,
                self.complete_before,
                first,
                first.saturating_add(PAGE_PREFIX_BATCH_SIZE - 1),
                has_funnels,
            ])?;
        }
        self.lake
            .execute_batch("DROP TABLE report_page_prefix_fragments;")?;
        Ok(self.lake.query_row(
            "SELECT min(seq), max(seq) FROM report_ranked_event_paths",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    fn stage_prefixes(
        &self,
        hourly_scope: Option<&HourlyReportScope>,
        has_funnels: bool,
    ) -> Result<()> {
        self.lake.execute_batch(CREATE_PAGE_PREFIX_FRAGMENTS_SQL)?;
        if let Some(first) = self.first_summary {
            self.lake.execute(
                ROLLED_PAGE_PREFIXES_SQL,
                duckdb::params![
                    self.site,
                    &self.hosts,
                    self.complete_from,
                    self.complete_before,
                    self.watermark,
                    true, // Counts already come from the hourly summaries.
                    self.measure == Measure::Visitors,
                    has_funnels,
                    first,
                ],
            )?;
        }
        let batches = self.uncovered_batches(hourly_scope)?;
        let mut fragment = self.lake.prepare(&metric_sql(&PAGE_PREFIX_FRAGMENT_SQL))?;
        for batch in batches {
            let first = batch * PAGE_PREFIX_BATCH_SIZE + 1;
            let last = first.saturating_add(PAGE_PREFIX_BATCH_SIZE - 1);
            fragment.execute(duckdb::params![
                self.site,
                &self.hosts,
                self.range.from.0,
                self.range.to.0,
                self.watermark,
                self.first_summary,
                self.complete_from,
                self.complete_before,
                self.measure == Measure::Visitors,
                first,
                last,
                has_funnels,
                self.first_summary,
            ])?;
        }

        Ok(())
    }

    fn uncovered_batches(&self, hourly_scope: Option<&HourlyReportScope>) -> Result<Vec<i64>> {
        let sequence_guard = hourly_scope.map_or_else(String::new, |hourly| {
            format!("AND {}", sequence_filter(hourly.first, hourly.partial))
        });
        let sql = format!(
            include_str!("uncovered_batches.sql"),
            sequence_guard = sequence_guard
        );
        let mut query = self.lake.prepare(&metric_sql(&sql))?;
        Ok(query
            .query_map(
                duckdb::params![
                    self.site,
                    &self.hosts,
                    self.range.from.0,
                    self.range.to.0,
                    self.watermark,
                    PAGE_PREFIX_BATCH_SIZE,
                    self.first_summary,
                    self.complete_from,
                    self.complete_before,
                ],
                |row| row.get(0),
            )?
            .collect::<duckdb::Result<_>>()?)
    }
}
pub(super) const PAGE_PREFIXES_SQL: &str = concat!(
    "CREATE TEMP TABLE report_page_prefixes AS ",
    include_str!("page_prefixes.sql"),
);
pub(super) const ROLLED_PAGE_PREFIXES_SQL: &str = "INSERT INTO report_page_prefix_fragments
     SELECT first_seq, prefix, CASE WHEN $6 THEN 0 ELSE pageviews END,
            pageviews, complete_label, $7 AND has_visitor, $8 AND has_session
     FROM archive.recent_hourly_page_prefixes
     WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
       AND bucket >= $3 AND bucket < $4 AND batch_end >= $9 AND batch_end <= $5";
pub(super) const CREATE_PAGE_PREFIX_FRAGMENTS_SQL: &str =
    "CREATE TEMP TABLE report_page_prefix_fragments (
        first_seq BIGINT, prefix VARCHAR, total BIGINT, labels BIGINT, complete_label BOOLEAN,
        has_visitor BOOLEAN, has_session_edge BOOLEAN
    )";
pub(super) static PAGE_PREFIX_FRAGMENT_SQL: LazyLock<String> = LazyLock::new(|| {
    [
        "INSERT INTO report_page_prefix_fragments ",
        &ReportPaths::All.events(""),
        include_str!("page_prefix_fragments.sql"),
    ]
    .concat()
});
pub(super) const SHORT_PAGE_TOTALS_SQL: &str = "CREATE TEMP TABLE report_short_page_totals AS
     SELECT f.prefix AS label, sum(f.total)::BIGINT AS total
     FROM report_page_prefix_fragments f JOIN report_page_prefixes p USING (prefix)
     GROUP BY f.prefix
     HAVING bool_and(f.complete_label) AND NOT bool_or(f.has_visitor OR f.has_session_edge)";
pub(super) const CREATE_RANKED_EVENT_PATHS_SQL: &str = "CREATE TEMP TABLE report_ranked_event_paths (seq BIGINT, session_path VARCHAR, ranked_path VARCHAR)";
pub(super) static RANKED_EVENT_PATHS_SQL: LazyLock<String> = LazyLock::new(|| {
    [
        "INSERT INTO report_ranked_event_paths ",
        &ReportPaths::All.events(""),
        include_str!("ranked_event_paths.sql"),
    ]
    .concat()
});
const PAGE_PREFIX_BATCH_SIZE: i64 = 65_536;

type SequenceBounds = (Option<i64>, Option<i64>);

pub(super) struct HourlyReportScope {
    pub(super) first: i64,
    pub(super) partial: SequenceBounds,
    pub(super) visitors: SequenceBounds,
    pub(super) pageviews: i64,
}

fn merge_bounds(a: SequenceBounds, b: SequenceBounds) -> SequenceBounds {
    (
        a.0.into_iter().chain(b.0).min(),
        a.1.into_iter().chain(b.1).max(),
    )
}

pub(super) fn sequence_filter(first: i64, bounds: SequenceBounds) -> String {
    match bounds {
        (Some(lo), Some(hi)) if first <= 1 => format!("seq BETWEEN {lo} AND {hi}"),
        (Some(lo), Some(hi)) => format!("(seq < {first} OR seq BETWEEN {lo} AND {hi})"),
        _ => format!("seq < {first}"),
    }
}

pub(super) fn load_hourly_report_scope(
    lake: &duckdb::Connection,
    site: &str,
    hosts: &duckdb::types::Value,
    range: Range,
    watermark: i64,
    first: i64,
    complete: (i64, i64),
) -> Result<HourlyReportScope> {
    Ok(lake.query_row(
        "WITH fragments AS (
             SELECT *, hour_start >= $3 AND hour_start < $4 AS complete
             FROM archive.recent_hourly_counts
             WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
               AND hour_start >= ($5 // 3600) * 3600 AND hour_start < $6
               AND batch_end >= $7 AND batch_end <= $8
         )
         SELECT min(first_seq) FILTER (WHERE NOT complete),
                max(last_seq) FILTER (WHERE NOT complete),
                min(first_visitor_seq), max(last_visitor_seq),
                coalesce(sum(pageviews) FILTER (WHERE complete), 0)::BIGINT
         FROM fragments",
        duckdb::params![
            site,
            hosts,
            complete.0,
            complete.1,
            range.from.0,
            range.to.0,
            first,
            watermark
        ],
        |row| {
            Ok(HourlyReportScope {
                first,
                partial: (row.get(0)?, row.get(1)?),
                visitors: (row.get(2)?, row.get(3)?),
                pageviews: row.get(4)?,
            })
        },
    )?)
}

pub(super) fn stage_page_shortlist(
    lake: &duckdb::Connection,
    site: &str,
    hosts: &duckdb::types::Value,
    watermark: i64,
    complete: (i64, i64),
    coverage_first: i64,
    rank_limit: i64,
) -> Result<bool> {
    lake.execute(
        "CREATE TEMP TABLE report_page_shortlist AS
         SELECT first_seq, prefix, pageviews, has_visitor, has_session
         FROM archive.recent_hourly_prefix_shortlist
         WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
           AND bucket >= $3 AND bucket < $4 AND batch_end >= $5 AND batch_end <= $6",
        duckdb::params![
            site,
            hosts,
            complete.0,
            complete.1,
            coverage_first,
            watermark
        ],
    )?;
    // The sum of fragment maxima bounds every omitted prefix across the range.
    // A strict cutoff preserves ties, and identity-bearing paths need the full scan.
    let sufficient: bool = lake.query_row(
        "WITH cutoff AS (
             SELECT sum(pageviews) AS total FROM report_page_shortlist WHERE prefix IS NOT NULL
             GROUP BY prefix ORDER BY total DESC LIMIT 1 OFFSET (?1 - 1)
         )
         SELECT coalesce((SELECT total FROM cutoff) > coalesce(sum(pageviews), 0)
                         AND NOT coalesce(bool_or(has_visitor OR has_session), false), false)
         FROM report_page_shortlist WHERE prefix IS NULL",
        [rank_limit],
        |row| row.get(0),
    )?;
    if !sufficient {
        lake.execute_batch("DROP TABLE report_page_shortlist;")?;
    }
    Ok(sufficient)
}
