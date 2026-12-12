use std::{collections::BTreeMap, sync::LazyLock};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{
    config::{BREAKDOWN_RANK_LIMIT, UTC_DAY_SECONDS},
    reporting::{PENDING_FILTER, Range, ScopedReport, metric_sql},
};

#[derive(Clone, Copy, Debug, Ord, PartialOrd, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Channels,
    Sources,
    Referrers,
    Campaigns,
    CampaignSources,
    CampaignMedia,
    CampaignContent,
    CampaignTerms,
    Pages,
    EntryPages,
    ExitPages,
    Countries,
    Regions,
    Cities,
    Browsers,
    OperatingSystems,
    Devices,
    Events,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    #[default]
    All,
    Visible,
    #[serde(untagged)]
    Single(Dimension),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    #[default]
    Visitors,
    Count,
}

impl TryFrom<String> for Dimension {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        match value.as_str() {
            "channels" => Ok(Self::Channels),
            "sources" => Ok(Self::Sources),
            "referrers" => Ok(Self::Referrers),
            "campaigns" => Ok(Self::Campaigns),
            "campaign_sources" => Ok(Self::CampaignSources),
            "campaign_media" => Ok(Self::CampaignMedia),
            "campaign_content" => Ok(Self::CampaignContent),
            "campaign_terms" => Ok(Self::CampaignTerms),
            "pages" => Ok(Self::Pages),
            "entry_pages" => Ok(Self::EntryPages),
            "exit_pages" => Ok(Self::ExitPages),
            "countries" => Ok(Self::Countries),
            "regions" => Ok(Self::Regions),
            "cities" => Ok(Self::Cities),
            "browsers" => Ok(Self::Browsers),
            "operating_systems" => Ok(Self::OperatingSystems),
            "devices" => Ok(Self::Devices),
            "events" => Ok(Self::Events),
            _ => anyhow::bail!("unknown breakdown dimension"),
        }
    }
}

#[derive(Serialize)]
struct Row {
    label: String,
    country: Option<String>,
    count: i64,
    visitors: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_host: Option<String>,
}

#[derive(Default, Serialize)]
struct ReferrerCoverage {
    recorded_pageviews: i64,
    total_pageviews: i64,
}

const EXACT_PAGEVIEW_LIMIT: i64 = 250_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum VisitorAccuracy {
    Exact,
    Estimated,
    Unavailable,
}

impl VisitorAccuracy {
    fn for_pageviews(pageviews: i64) -> Self {
        if pageviews > EXACT_PAGEVIEW_LIMIT {
            Self::Estimated
        } else {
            Self::Exact
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Self::Estimated => &ESTIMATED_SQL,
            Self::Exact | Self::Unavailable => &EXACT_SQL,
        }
    }
}

#[derive(Serialize)]
pub struct Report {
    visitor_count_accuracy: VisitorAccuracy,
    funnel_limit_reached: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    funnels: Vec<crate::funnels::ResultRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    funnel_raw_from: Option<i64>,
    rolled_up: bool,
    sections: BTreeMap<Dimension, Vec<Row>>,
    referrer_coverage: ReferrerCoverage,
}

impl Report {
    pub fn resolve_source_icons(&mut self, resolve: impl Fn(&str) -> Option<String>) {
        for dimension in [Dimension::Sources, Dimension::Referrers] {
            for row in self.sections.get_mut(&dimension).into_iter().flatten() {
                row.icon_host = resolve(&row.label);
            }
        }
    }
}

const VISIBLE: &[Dimension] = &[
    Dimension::Channels,
    Dimension::Countries,
    Dimension::Browsers,
    Dimension::Campaigns,
    Dimension::Events,
];

impl Dimension {
    // All interpolated identifiers and SQL literals originate in this closed enum.
    fn column(self) -> (&'static str, &'static str) {
        match self {
            Self::Pages => ("pages", "path"),
            Self::Channels => ("channels", "channel"),
            Self::Sources => ("sources", "source"),
            Self::Referrers => ("referrers", "referrer_host"),
            Self::Campaigns => ("campaigns", "campaign"),
            Self::Countries => ("countries", "country_name"),
            Self::Regions => ("regions", "region"),
            Self::Cities => ("cities", "city"),
            Self::Browsers => ("browsers", "browser"),
            Self::Devices => ("devices", "device"),
            Self::OperatingSystems => ("operating_systems", "operating_system"),
            Self::CampaignSources => ("campaign_sources", "campaign_source"),
            Self::CampaignMedia => ("campaign_media", "campaign_medium"),
            Self::CampaignContent => ("campaign_content", "campaign_content"),
            Self::CampaignTerms => ("campaign_terms", "campaign_term"),
            Self::Events => ("events", "name"),
            Self::EntryPages => ("entry_pages", "entry"),
            Self::ExitPages => ("exit_pages", "exit"),
        }
    }
}

use crate::reporting::sql::ReportPaths;

fn report_sql(section: Section, measure: Measure, accuracy: VisitorAccuracy) -> String {
    report_sql_with_page_prefixes(section, measure, accuracy, ReportPaths::All)
}

fn report_sql_with_page_prefixes(
    section: Section,
    measure: Measure,
    accuracy: VisitorAccuracy,
    paths: ReportPaths,
) -> String {
    use Dimension::*;
    let prune_pages = paths != ReportPaths::All;
    let dimensions = match &section {
        Section::All => &[][..],
        Section::Visible => VISIBLE,
        Section::Single(dimension) => std::slice::from_ref(dimension),
    };
    let includes = |d| section == Section::All || dimensions.contains(&d);
    let visitors = measure == Measure::Visitors && accuracy != VisitorAccuracy::Unavailable;
    // Exclude covered archive rows before loading their metadata for count-only reports.
    let events = paths.events(if visitors {
        ""
    } else {
        "AND NOT coalesce(seq >= $9 AND received_second >= $10 AND received_second < $11, false)"
    });
    let mut dimension_sql = paths.dimensions();
    let mut filter = String::from("true");
    if section != Section::All {
        let mut names: Vec<_> = dimensions
            .iter()
            .map(|d| format!("'{}'", d.column().0))
            .collect();
        if includes(Referrers) {
            names.extend(["'_referrer_coverage'".into(), "'_referrer_total'".into()]);
        }
        filter = format!("dimension IN ({})", names.join(","));
        let labels: Vec<_> = dimensions
            .iter()
            .filter(|d| !matches!(d, Events | EntryPages | ExitPages))
            .collect();
        let tuple = |d: &Dimension| {
            let (dimension, column) = d.column();
            let column = if *d == Pages {
                paths.dimension_path()
            } else {
                column
            };
            let country = if matches!(d, Countries | Regions | Cities) {
                "country_name"
            } else {
                "NULL::VARCHAR"
            };
            format!("('{dimension}', {column}, {country})")
        };
        let projection = match labels.as_slice() {
            [] => "('pages', NULL::VARCHAR, NULL::VARCHAR)".into(),
            [d] => tuple(d),
            _ => format!(
                "unnest([{}])",
                labels
                    .iter()
                    .map(|d| tuple(d))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        dimension_sql.clear();
        dimension_sql.push_str(&format!("page_dimensions AS (
            SELECT seq, host, bucket, visitor_id AS visitor, attr[1] AS dimension, attr[2] AS label, attr[3] AS country
            FROM (SELECT seq, host, bucket, visitor_id, {projection} AS attr FROM pageviews)
            WHERE attr[2] IS NOT NULL),"));
    }
    let count = if !visitors {
        "NULL::BIGINT"
    } else if accuracy == VisitorAccuracy::Estimated {
        "approx_count_distinct((host, visitor)) FILTER (WHERE visitor IS NOT NULL)"
    } else {
        "count(DISTINCT (host, visitor)) FILTER (WHERE visitor IS NOT NULL)"
    };
    if prune_pages {
        let labels = if paths == ReportPaths::Shortlist {
            "label IN (SELECT label FROM report_short_page_totals)"
        } else {
            "left(label, 16) IN (SELECT prefix FROM report_page_prefixes)"
        };
        filter = format!("({filter}) AND (dimension <> 'pages' OR {labels})");
    }
    let raw_coverage = if prune_pages {
        "raw_pageview_coverage"
    } else {
        "pageviews"
    };
    let visitor_rank = if visitors {
        "OR (visitors > 0 AND row_number() OVER (PARTITION BY dimension ORDER BY visitors DESC, label, country) <= $6)"
    } else {
        ""
    };
    let short_page_counts = if prune_pages {
        "UNION ALL SELECT 'pages', label, NULL, total, 0 FROM report_short_page_totals"
    } else {
        ""
    };
    let page_count_guard = if paths == ReportPaths::Shortlist {
        "AND dimension <> 'pages'"
    } else {
        ""
    };
    let body = format!(
        include_str!("sql/reports/breakdowns.sql"),
        page_count_guard = page_count_guard,
        short_page_counts = short_page_counts,
        visitor_rank = visitor_rank,
        coverage_input = raw_coverage,
        visitor_count = count,
        with_visitors = visitors,
        page_labels = !matches!(section, Section::Single(Events | EntryPages | ExitPages)),
        sessions = includes(EntryPages) || includes(ExitPages),
        coverage = includes(Referrers),
        custom_events = includes(Events),
        section_filter = filter
    );
    let columns = paths.pageviews(section == Section::Single(Pages));
    let coverage_columns = if prune_pages {
        "raw_pageview_coverage AS NOT MATERIALIZED (
            SELECT seq, bucket, coalesce(typed_attributes.referrer_host_recorded,
                    json_extract_string(details, '$.referrer_host_recorded')) AS referrer_host_recorded
            FROM events WHERE {is_pageview}
        ),"
    } else {
        ""
    };
    metric_sql(&(events + coverage_columns + &columns + &dimension_sql + &body))
}

const PAGE_PREFIXES_SQL: &str = concat!(
    "CREATE TEMP TABLE report_page_prefixes AS ",
    include_str!("sql/reports/breakdown_page_prefixes.sql"),
);
const ROLLED_PAGE_PREFIXES_SQL: &str = "INSERT INTO report_page_prefix_fragments
     SELECT first_seq, prefix, CASE WHEN $6 THEN 0 ELSE pageviews END,
            pageviews, complete_label, $7 AND has_visitor, $8 AND has_session
     FROM archive.recent_hourly_page_prefixes
     WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
       AND bucket >= $3 AND bucket < $4 AND batch_end >= $9 AND batch_end <= $5";
const CREATE_PAGE_PREFIX_FRAGMENTS_SQL: &str = "CREATE TEMP TABLE report_page_prefix_fragments (
        first_seq BIGINT, prefix VARCHAR, total BIGINT, labels BIGINT, complete_label BOOLEAN,
        has_visitor BOOLEAN, has_session_edge BOOLEAN
    )";
static PAGE_PREFIX_FRAGMENT_SQL: LazyLock<String> = LazyLock::new(|| {
    [
        "INSERT INTO report_page_prefix_fragments ",
        &ReportPaths::All.events(""),
        include_str!("sql/reports/breakdown_page_prefix_fragments.sql"),
    ]
    .concat()
});
const SHORT_PAGE_TOTALS_SQL: &str = "CREATE TEMP TABLE report_short_page_totals AS
     SELECT f.prefix AS label, sum(f.total)::BIGINT AS total
     FROM report_page_prefix_fragments f JOIN report_page_prefixes p USING (prefix)
     GROUP BY f.prefix
     HAVING bool_and(f.complete_label) AND NOT bool_or(f.has_visitor OR f.has_session_edge)";
const CREATE_RANKED_EVENT_PATHS_SQL: &str = "CREATE TEMP TABLE report_ranked_event_paths (seq BIGINT, session_path VARCHAR, ranked_path VARCHAR)";
static RANKED_EVENT_PATHS_SQL: LazyLock<String> = LazyLock::new(|| {
    [
        "INSERT INTO report_ranked_event_paths ",
        &ReportPaths::All.events(""),
        include_str!("sql/reports/breakdown_ranked_event_paths.sql"),
    ]
    .concat()
});
const PAGE_PREFIX_BATCH_SIZE: i64 = 65_536;

static EXACT_SQL: LazyLock<String> =
    LazyLock::new(|| report_sql(Section::All, Measure::Visitors, VisitorAccuracy::Exact));
static ESTIMATED_SQL: LazyLock<String> =
    LazyLock::new(|| report_sql(Section::All, Measure::Visitors, VisitorAccuracy::Estimated));

type SequenceBounds = (Option<i64>, Option<i64>);

struct HourlyReportScope {
    first: i64,
    partial: SequenceBounds,
    visitors: SequenceBounds,
    pageviews: i64,
}

fn merge_bounds(a: SequenceBounds, b: SequenceBounds) -> SequenceBounds {
    (
        a.0.into_iter().chain(b.0).min(),
        a.1.into_iter().chain(b.1).max(),
    )
}

fn sequence_filter(first: i64, bounds: SequenceBounds) -> String {
    match bounds {
        (Some(lo), Some(hi)) if first <= 1 => format!("seq BETWEEN {lo} AND {hi}"),
        (Some(lo), Some(hi)) => format!("(seq < {first} OR seq BETWEEN {lo} AND {hi})"),
        _ => format!("seq < {first}"),
    }
}

fn load_hourly_report_scope(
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

fn stage_page_shortlist(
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

pub(crate) fn stage_tail(report: &ScopedReport<'_>, pending: &rusqlite::Connection) -> Result<()> {
    let lake = report.lake;
    lake.execute_batch(
        "CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);",
    )?;
    let filter = report.pending();
    let mut statement = pending.prepare(&format!(
        "SELECT seq,host,path,name,details {PENDING_FILTER}"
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
        ])?;
    }
    appender.flush()?;
    Ok(())
}

pub(crate) fn compute(
    report: &ScopedReport<'_>,
    goals: &[crate::model::EventName],
    definitions: &[crate::funnels::Funnel],
    selection: (Section, Measure),
) -> Result<Report> {
    let ScopedReport {
        lake: snapshot,
        scope,
        range,
        watermark,
        retention,
        rolled_up,
        ..
    } = report;
    let hosts = &crate::reporting::host_list(&scope.hosts);
    let (range, watermark, rolled_up) = (*range, *watermark, *rolled_up);
    // Summary fragments cover complete committed batches and whole UTC hours.
    let first_summary = report.summary_first_seq()?;
    let (complete_from, complete_before) = range.complete_hours(retention.before);
    let sql_timer = crate::metrics::report_sql_timer("breakdowns");

    let (section, measure) = selection;
    let wide_pages = range.to.0 - range.from.0 > UTC_DAY_SECONDS
        && matches!(section, Section::All | Section::Single(Dimension::Pages));
    let hourly_scope = if let Some(first) = first_summary.filter(|_| wide_pages && !rolled_up) {
        Some(load_hourly_report_scope(
            snapshot,
            scope.site.as_str(),
            hosts,
            range,
            watermark.0,
            first,
            (complete_from, complete_before),
        )?)
    } else {
        None
    };
    let (visitor_count_accuracy, all_pages_covered) = if rolled_up {
        (VisitorAccuracy::Unavailable, false)
    } else if let Some(hourly) = &hourly_scope {
        let filter = sequence_filter(hourly.first, hourly.partial);
        let uncovered: i64 = snapshot.query_row(
            &metric_sql(&format!(
                "SELECT (SELECT count(*) FROM archive.events
                WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
                  AND {{partition_range}} AND received_second >= $3 AND received_second < $4 AND seq <= $5
                  AND {{is_pageview}} AND {filter}
                  AND NOT (seq >= $6 AND received_second >= $7 AND received_second < $8))
                  + (SELECT count(*) FROM report_tail WHERE {{is_pageview}})"
            )),
            duckdb::params![
                scope.site.as_str(),
                hosts,
                range.from.0,
                range.to.0,
                watermark.0,
                hourly.first,
                complete_from,
                complete_before
            ],
            |row| row.get(0),
        )?;
        (
            VisitorAccuracy::for_pageviews(hourly.pageviews + uncovered),
            uncovered == 0,
        )
    } else {
        let pageviews = snapshot.query_row(
            &metric_sql(include_str!("sql/reports/breakdown_pageview_count.sql")),
            duckdb::params![
                scope.site.as_str(),
                hosts,
                range.from.0,
                range.to.0,
                watermark.0,
                first_summary,
                complete_from,
                complete_before
            ],
            |row| row.get::<_, i64>(0),
        )?;
        (VisitorAccuracy::for_pageviews(pageviews), false)
    };

    let mut referrer_coverage = ReferrerCoverage::default();
    let prune_pages = wide_pages && visitor_count_accuracy == VisitorAccuracy::Estimated;
    let mut report_paths = ReportPaths::All;
    if prune_pages {
        // Reserve buffer-manager space for wide Parquet row groups during spills.
        // operator_memory_limit affects only this report connection.
        snapshot.execute_batch("SET operator_memory_limit = '128 MiB';")?;
        let use_shortlist = match &hourly_scope {
            Some(hourly) if all_pages_covered => stage_page_shortlist(
                snapshot,
                scope.site.as_str(),
                hosts,
                watermark.0,
                (complete_from, complete_before),
                hourly.first,
                BREAKDOWN_RANK_LIMIT,
            )?,
            _ => false,
        };
        let ranked = if use_shortlist {
            report_paths = ReportPaths::Shortlist;
            snapshot.execute(
                "CREATE TEMP TABLE report_short_page_totals AS
                 SELECT prefix AS label, CASE WHEN $1 THEN 0 ELSE sum(pageviews)::BIGINT END AS total
                 FROM report_page_shortlist WHERE prefix IS NOT NULL GROUP BY prefix",
                [first_summary.is_some()],
            )?;
            snapshot.execute_batch("DROP TABLE report_page_shortlist;")?;
            (None, None)
        } else {
            report_paths = ReportPaths::Prefetched;
            snapshot.execute_batch(CREATE_PAGE_PREFIX_FRAGMENTS_SQL)?;
            if let Some(first) = first_summary {
                snapshot.execute(
                    ROLLED_PAGE_PREFIXES_SQL,
                    duckdb::params![
                        scope.site.as_str(),
                        hosts,
                        complete_from,
                        complete_before,
                        watermark.0,
                        first_summary.is_some(),
                        measure == Measure::Visitors,
                        !definitions.is_empty() || first_summary.is_none(),
                        first,
                    ],
                )?;
            }
            let batches = {
                let sequence_guard = match &hourly_scope {
                    Some(hourly) => {
                        let filter = sequence_filter(hourly.first, hourly.partial);
                        format!("AND {filter}")
                    }
                    _ => String::new(),
                };
                let mut query = snapshot.prepare(
                    &metric_sql(&format!("SELECT DISTINCT (seq - 1) // $6 AS batch FROM archive.events
                     WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
                       AND {{partition_range}} AND received_second >= $3 AND received_second < $4 AND seq <= $5 AND {{is_pageview}}
                       AND NOT coalesce(seq >= $7 AND received_second >= $8 AND received_second < $9, false)
                       {sequence_guard}
                     UNION
                     SELECT DISTINCT (seq - 1) // $6 FROM report_tail WHERE {{is_pageview}}
                     ORDER BY 1")),
                )?;
                query
                    .query_map(
                        duckdb::params![
                            scope.site.as_str(),
                            hosts,
                            range.from.0,
                            range.to.0,
                            watermark.0,
                            PAGE_PREFIX_BATCH_SIZE,
                            first_summary,
                            complete_from,
                            complete_before,
                        ],
                        |row| row.get::<_, i64>(0),
                    )?
                    .collect::<duckdb::Result<Vec<_>>>()?
            };
            let mut fragment = snapshot.prepare(&metric_sql(&PAGE_PREFIX_FRAGMENT_SQL))?;
            for batch in batches {
                let first = batch * PAGE_PREFIX_BATCH_SIZE + 1;
                let last = first.saturating_add(PAGE_PREFIX_BATCH_SIZE - 1);
                fragment.execute(duckdb::params![
                    scope.site.as_str(),
                    hosts,
                    range.from.0,
                    range.to.0,
                    watermark.0,
                    first_summary,
                    complete_from,
                    complete_before,
                    measure == Measure::Visitors,
                    first,
                    last,
                    !definitions.is_empty(),
                    first_summary,
                ])?;
            }

            // A prefix's count bounds every label within it. Seed the cutoff with
            // prefixes known to contain one label, and retain every visitor-bearing
            // prefix so count ranking cannot discard a visitor-ranked result.
            snapshot.execute(
                PAGE_PREFIXES_SQL,
                duckdb::params![
                    scope.site.as_str(),
                    hosts,
                    range.from.0,
                    range.to.0,
                    watermark.0,
                    BREAKDOWN_RANK_LIMIT,
                    rolled_up,
                    first_summary,
                    complete_from,
                    complete_before,
                ],
            )?;

            // A complete prefix is the exact label. When it has neither visitors
            // nor session edges, its weighted count is sufficient for the report.
            snapshot.execute_batch(SHORT_PAGE_TOTALS_SQL)?;
            snapshot.execute_batch(CREATE_RANKED_EVENT_PATHS_SQL)?;
            let ranked_batches = {
                let mut query = snapshot.prepare(
                    "SELECT DISTINCT f.first_seq
                     FROM report_page_prefix_fragments f LEFT JOIN report_page_prefixes p USING (prefix)
                     LEFT JOIN report_short_page_totals short ON short.label = f.prefix
                     WHERE f.has_session_edge OR (p.prefix IS NOT NULL AND short.label IS NULL) ORDER BY 1",
                )?;
                query
                    .query_map([], |row| row.get::<_, i64>(0))?
                    .collect::<duckdb::Result<Vec<_>>>()?
            };
            let mut paths = snapshot.prepare(&metric_sql(&RANKED_EVENT_PATHS_SQL))?;
            for first in ranked_batches {
                paths.execute(duckdb::params![
                    scope.site.as_str(),
                    hosts,
                    range.from.0,
                    range.to.0,
                    watermark.0,
                    first_summary,
                    complete_from,
                    complete_before,
                    first,
                    first.saturating_add(PAGE_PREFIX_BATCH_SIZE - 1),
                    !definitions.is_empty(),
                ])?;
            }
            snapshot.execute_batch("DROP TABLE report_page_prefix_fragments;")?;
            snapshot.query_row(
                "SELECT min(seq), max(seq) FROM report_ranked_event_paths",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
        };
        // The shortlist supplies exact page counts. The scoped scan keeps all
        // telemetry and uncovered rows, plus any paths the fallback prefetched.
        let archive_filter = if let Some(hourly) = &hourly_scope {
            let bounds = merge_bounds(hourly.partial, ranked);
            let bounds = if measure == Measure::Visitors {
                merge_bounds(bounds, hourly.visitors)
            } else {
                bounds
            };
            format!(" WHERE {}", sequence_filter(hourly.first, bounds))
        } else {
            String::new()
        };
        snapshot.execute_batch(&format!(
            "CREATE TEMP VIEW report_ranked_archive_events AS SELECT * FROM archive.events{archive_filter}"
        ))?;
    }

    let sections = {
        let scoped;
        let sql = if prune_pages {
            scoped = report_sql_with_page_prefixes(
                section,
                measure,
                visitor_count_accuracy,
                report_paths,
            );
            &scoped
        } else if section == Section::All && measure == Measure::Visitors {
            visitor_count_accuracy.sql()
        } else {
            scoped = report_sql(section, measure, visitor_count_accuracy);
            &scoped
        };
        let mut statement = snapshot.prepare(sql)?;
        let mut rows = statement.query(duckdb::params![
            scope.site.as_str(),
            hosts,
            range.from.0,
            range.to.0,
            watermark.0,
            BREAKDOWN_RANK_LIMIT,
            rolled_up,
            serde_json::to_string(goals)?,
            first_summary,
            complete_from,
            complete_before,
        ])?;
        let mut sections = BTreeMap::<_, Vec<_>>::new();
        while let Some(row) = rows.next()? {
            let dimension: String = row.get(0)?;
            if dimension == "_referrer_total" {
                referrer_coverage.total_pageviews += row.get::<_, i64>(3)?;
                continue;
            }
            if dimension == "_referrer_coverage" {
                if row.get::<_, String>(1)? == "recorded" {
                    referrer_coverage.recorded_pageviews += row.get::<_, i64>(3)?;
                }
                continue;
            }
            let dimension = Dimension::try_from(dimension)?;
            sections.entry(dimension).or_default().push(Row {
                label: row.get(1)?,
                country: row.get(2)?,
                count: row.get(3)?,
                visitors: row.get(4)?,
                icon_host: None,
            });
        }
        sections
    };
    let funnels = if rolled_up {
        Some(Vec::new())
    } else {
        crate::funnels::count(snapshot, scope, range, watermark, definitions, report_paths)?
    };
    drop(sql_timer);
    Ok(Report {
        visitor_count_accuracy,
        funnel_limit_reached: funnels.is_none(),
        funnels: funnels.unwrap_or_default(),
        funnel_raw_from: (rolled_up && !definitions.is_empty()).then_some(retention.before),
        rolled_up,
        sections,
        referrer_coverage,
    })
}

#[cfg(test)]
mod tests {
    fn host_filter(names: &[&str]) -> duckdb::types::Value {
        use duckdb::types::Value;
        Value::List(
            names
                .iter()
                .map(|name| Value::Text((*name).to_owned()))
                .collect(),
        )
    }

    use super::*;

    #[test]
    fn shortlist_distinguishes_an_exact_label_from_a_longer_path_with_the_same_prefix() -> Result<()>
    {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &concat!(
                include_str!("sql/schema/recent_page_prefix_schema.sql"),
                include_str!("sql/schema/recent_prefix_shortlist_schema.sql")
            )
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "CREATE TEMP VIEW page_prefix_events AS
             SELECT seq, 'one' AS site, 'a.test' AS host, 0::BIGINT AS bucket, path,
                    'pageview' AS name, NULL::UUID AS visitor, NULL::VARCHAR AS session_id
             FROM (VALUES (1, '/0123456789abcde'), (2, '/0123456789abcde'),
                          (3, '/0123456789abcde-extra')) t(seq,path)",
        )?;
        lake.execute(
            &metric_sql(concat!(
                "CREATE TEMP TABLE page_prefix_batch AS ",
                include_str!("sql/summaries/recent_page_prefixes.sql")
            )),
            [3_i64],
        )?;
        lake.execute_batch(include_str!("sql/summaries/store_page_prefixes.sql"))?;
        lake.execute_batch(include_str!("sql/summaries/recent_prefix_shortlist.sql"))?;
        let totals: (i64, i64, bool) = lake.query_row(
            "SELECT (SELECT pageviews FROM archive.recent_hourly_prefix_shortlist WHERE prefix IS NOT NULL),
                    (SELECT pageviews FROM archive.recent_hourly_prefix_shortlist WHERE prefix IS NULL),
                    (SELECT complete_label FROM archive.recent_hourly_page_prefixes)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(totals, (2, 1, false));
        Ok(())
    }

    #[test]
    fn shortlist_rejects_ties_and_identity_paths() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_prefix_shortlist_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.recent_hourly_prefix_shortlist VALUES
               (0,'one','a.test',1,10,'/alpha',8,false,false),
               (0,'one','a.test',1,10,'/beta',5,false,false),
               (0,'one','a.test',1,10,NULL,1,false,false),
               (86400,'one','a.test',1,20,NULL,2,false,false);",
        )?;
        let shortlist = |watermark| {
            stage_page_shortlist(
                &lake,
                "one",
                &host_filter(&["a.test"]),
                watermark,
                (0, 172800),
                1,
                2,
            )
        };
        assert!(!shortlist(9)?);
        assert!(shortlist(20)?);
        lake.execute_batch("DROP TABLE report_page_shortlist")?;
        // Individually both fragments are below the cutoff, but together they tie it.
        lake.execute_batch(
            "UPDATE archive.recent_hourly_prefix_shortlist SET pageviews = 4 WHERE bucket = 86400",
        )?;
        assert!(!shortlist(20)?);
        lake.execute_batch(
            "UPDATE archive.recent_hourly_prefix_shortlist SET pageviews = 2, has_visitor = true
             WHERE bucket = 86400",
        )?;
        assert!(!shortlist(20)?);
        lake.execute_batch(
            "UPDATE archive.recent_hourly_prefix_shortlist SET has_visitor = false, has_session = true
             WHERE bucket = 86400",
        )?;
        assert!(!shortlist(20)?);
        Ok(())
    }

    #[test]
    fn hourly_report_scope_keeps_partial_hours_and_checks_the_watermark() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.recent_hourly_counts VALUES
                (0,'one','a.test',8,4,4,5,8,NULL,NULL),
                (3600,'one','a.test',18,10,6,9,18,11,15),
                (3600,'one','b.test',18,50,50,9,18,9,18),
                (7200,'one','a.test',23,4,4,20,23,NULL,NULL);",
        )?;
        let range = serde_json::from_str::<crate::reporting::ReportQuery>(
            r#"{"from":"1970-01-01T00:01:00Z","to":"1970-01-01T02:01:00Z"}"#,
        )?
        .range()
        .unwrap();
        let complete = range.complete_hours(0);
        let scope_at = |watermark| {
            load_hourly_report_scope(
                &lake,
                "one",
                &host_filter(&["a.test"]),
                range,
                watermark,
                5,
                complete,
            )
        };
        assert_eq!(scope_at(22)?.partial, (Some(5), Some(8)));
        let scope = scope_at(23)?;
        assert_eq!(scope.pageviews, 6);
        assert_eq!(scope.partial, (Some(5), Some(23)));
        assert_eq!(scope.visitors, (Some(11), Some(15)));
        assert_eq!(
            sequence_filter(scope.first, scope.partial),
            "(seq < 5 OR seq BETWEEN 5 AND 23)"
        );
        Ok(())
    }

    #[test]
    fn threshold_uses_scoped_whole_hours_raw_edges_and_pending_pageviews() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR);
             CREATE TEMP TABLE report_tail (name VARCHAR);
             INSERT INTO archive.events VALUES
                 (1,'one','a.test',200,'pageview'), (2,'one','a.test',201,'pageview'),
                 (3,'one','a.test',3601,'pageview'), (4,'one','a.test',3610,'pageview'),
                 (5,'one','b.test',3601,'pageview'), (6,'other','a.test',3601,'pageview'),
                 (7,'one','a.test',3601,'signup'), (9,'one','a.test',3601,'pageview');
             ALTER TABLE archive.events ADD COLUMN received_day DATE DEFAULT DATE '1970-01-01';",
        )?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.recent_hourly_counts VALUES
                 (0,'one','a.test',2,300000,249997,2,2,NULL,NULL),
                 (0,'one','a.test',9,100,100,9,9,NULL,NULL);
             INSERT INTO report_tail VALUES ('signup');",
        )?;
        let count = |first: Option<i64>| -> duckdb::Result<i64> {
            lake.query_row(
                &metric_sql(include_str!("sql/reports/breakdown_pageview_count.sql")),
                duckdb::params!["one", &host_filter(&["a.test"]), 0, 3610, 8, first, 0, 3600],
                |row| row.get(0),
            )
        };
        assert_eq!(count(None)?, 3);
        for (pageviews, accuracy) in [(249999, "exact"), (250000, "exact"), (250001, "estimated")] {
            assert_eq!(count(Some(2))?, pageviews);
            assert_eq!(
                serde_json::to_value(VisitorAccuracy::for_pageviews(pageviews))?,
                accuracy
            );
            lake.execute("INSERT INTO report_tail VALUES ('pageview')", [])?;
        }
        Ok(())
    }

    fn archive_fixture(lake: &duckdb::Connection) -> Result<()> {
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TEMP TABLE fixture (seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR,
                name VARCHAR, received_second BIGINT, details VARCHAR);
             CREATE TEMP TABLE report_tail (seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);",
        )?;
        lake.execute_batch(include_str!("sql/schema/retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_breakdown_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        Ok(())
    }

    fn ingest_fixture(lake: &duckdb::Connection) -> Result<()> {
        lake.execute_batch("CREATE TEMP TABLE stage AS SELECT *, uuid() AS event_id FROM fixture")?;
        lake.execute_batch(include_str!("sql/ingest/archive_events.sql"))?;
        lake.execute_batch("CREATE TABLE archive.events AS SELECT * FROM batch")?;
        Ok(())
    }

    #[test]
    fn breakdown_fragments_preserve_distinct_visitors_and_session_edges() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        archive_fixture(&lake)?;
        lake.execute_batch(
            "INSERT INTO fixture VALUES
                (1,'one','example.com','/first','pageview',100,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
                (2,'one','example.com','/shared','pageview',150,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1','source','Direct')),
                (3,'one','example.com','/shared','pageview',86401,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1','source','Direct')),
                (4,'one','example.com','/edge','pageview',86410,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
                (5,'one','example.com','/outside','pageview',86500,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
                (6,'one','example.com','/edge','signup',86415,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1')),
                (7,'other','other.test','/private','pageview',100,NULL),
                (9,'one','alias.test','/shared','pageview',150,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee')),
                (10,'one','alias.test','/shared','pageview',151,NULL);
             INSERT INTO report_tail VALUES
                (8,'example.com','/pending','pageview',json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','1'));",
        )?;
        ingest_fixture(&lake)?;
        let counts_sql = &crate::reporting::sql::summary_counts(
            include_str!("sql/summaries/recent_breakdown_events.sql"),
            include_str!("sql/summaries/recent_breakdown_counts.sql"),
        );
        for (start, end) in [(2_i64, 3_i64), (4, 10)] {
            lake.execute("DELETE FROM batch", [])?;
            lake.execute(
                "INSERT INTO batch SELECT * FROM archive.events WHERE seq BETWEEN ? AND ?",
                [start, end],
            )?;
            lake.execute(counts_sql, [end])?;
            lake.execute(
                &metric_sql(include_str!("sql/summaries/recent_session_pages.sql")),
                [end],
            )?;
        }
        let read = |sql: &str, first: Option<i64>, end: i64, whole_end: i64| -> Result<_> {
            let mut query = lake.prepare(sql)?;
            let mut rows = query.query(duckdb::params![
                "one",
                &host_filter(&["example.com", "alias.test"]),
                0_i64,
                end,
                10_i64,
                100_i64,
                false,
                "[]",
                first,
                0_i64,
                whole_end
            ])?;
            let mut report = BTreeMap::<(String, String), (i64, Option<i64>)>::new();
            while let Some(row) = rows.next()? {
                report.insert((row.get(0)?, row.get(1)?), (row.get(3)?, row.get(4)?));
            }
            Ok(report)
        };
        for (end, whole_end) in [(86_420, 86_400), (172_800, 172_800)] {
            let summarized = read(VisitorAccuracy::Exact.sql(), Some(2), end, whole_end)?;
            assert_eq!(
                summarized,
                read(VisitorAccuracy::Exact.sql(), None, end, whole_end)?
            );
            for dimension in [
                Dimension::Pages,
                Dimension::EntryPages,
                Dimension::ExitPages,
                Dimension::Sources,
                Dimension::Events,
            ] {
                for measure in [Measure::Visitors, Measure::Count] {
                    let sql =
                        report_sql(Section::Single(dimension), measure, VisitorAccuracy::Exact);
                    let scoped = read(&sql, Some(2), end, whole_end)?;
                    let expected = summarized
                        .iter()
                        .filter(|((name, _), _)| name == dimension.column().0)
                        .map(|(key, (total, visitors))| {
                            (
                                key.clone(),
                                (
                                    *total,
                                    if measure == Measure::Count {
                                        None
                                    } else {
                                        *visitors
                                    },
                                ),
                            )
                        })
                        .collect();
                    assert_eq!(scoped, expected, "{dimension:?} {measure:?}");
                }
            }
            let estimated = read(VisitorAccuracy::Estimated.sql(), Some(2), end, whole_end)?;
            assert_eq!(estimated[&("pages".into(), "/shared".into())], (4, Some(2)));
            assert_eq!(
                summarized[&("pages".into(), "/shared".into())],
                (4, Some(2))
            );
            for (dimension, label) in [
                ("entry_pages", "/first"),
                ("exit_pages", "/pending"),
                ("events", "signup"),
            ] {
                let key = (dimension.into(), label.into());
                assert_eq!(summarized[&key], (1, None));
                assert_eq!(estimated[&key], (1, None));
            }
        }
        Ok(())
    }

    #[test]
    fn prefix_pruning_preserves_count_ties_and_visitor_rankings() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        archive_fixture(&lake)?;
        lake.execute_batch(
            "INSERT INTO fixture
             SELECT seq, 'one', 'a.test', path, 'pageview', 100, details
             FROM (VALUES
                (1, '/aaa', NULL), (2, '/aaa', NULL),
                (3, '/bbb', NULL), (4, '/bbb', NULL),
                (5, '/ccccccccccccccc-one', NULL), (6, '/ccccccccccccccc-two', NULL),
                (7, '/zz-visitor', '{\"visitor_id\":\"00000000-0000-0000-0000-000000000001\",\"session_id\":\"1\"}'),
                (8, '/zz-visitor', '{\"visitor_id\":\"00000000-0000-0000-0000-000000000002\",\"session_id\":\"2\"}'),
                (9, '/discard', NULL), (10, '/ddddddddddddddd-later', NULL)
             ) t(seq, path, details);
             INSERT INTO report_tail VALUES (12,'a.test','/pending','signup',NULL), (11,'a.test','/pending','pageview','{\"visitor_id\":\"00000000-0000-0000-0000-000000000003\",\"session_id\":\"1\"}');",
        )?;
        ingest_fixture(&lake)?;
        lake.execute_batch(
            &include_str!("sql/schema/recent_page_prefix_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "CREATE TEMP VIEW page_prefix_events AS
             SELECT seq,site,host,0::BIGINT AS bucket,path,name,
                    visitor_id AS visitor, session_id
             FROM archive.events",
        )?;
        lake.execute(
            &metric_sql(concat!(
                "CREATE TEMP TABLE page_prefix_batch AS ",
                include_str!("sql/summaries/recent_page_prefixes.sql")
            )),
            [10_i64],
        )?;
        lake.execute_batch(include_str!("sql/summaries/store_page_prefixes.sql"))?;

        lake.execute_batch(
            "CREATE TEMP VIEW report_ranked_archive_events AS SELECT * FROM archive.events",
        )?;
        let read = |sql: &str| -> Result<_> {
            let mut query = lake.prepare(sql)?;
            let mut rows = query.query(duckdb::params![
                "one",
                &host_filter(&["a.test"]),
                0_i64,
                172800_i64,
                10_i64,
                2_i64,
                false,
                "[]",
                None::<i64>,
                0_i64,
                172800_i64,
            ])?;
            let mut report = Vec::<(String, String, i64, Option<i64>)>::new();
            while let Some(row) = rows.next()? {
                report.push((row.get(0)?, row.get(1)?, row.get(3)?, row.get(4)?));
            }
            Ok(report)
        };

        for (measure, first_prefix) in [
            (Measure::Visitors, None),
            (Measure::Count, None),
            (Measure::Visitors, Some(1_i64)),
            (Measure::Count, Some(1_i64)),
        ] {
            lake.execute_batch(
                "DROP TABLE IF EXISTS report_page_prefixes;
                                DROP TABLE IF EXISTS report_page_prefix_fragments;
                                DROP TABLE IF EXISTS report_ranked_event_paths;
                                DROP TABLE IF EXISTS report_short_page_totals;",
            )?;
            lake.execute_batch(CREATE_PAGE_PREFIX_FRAGMENTS_SQL)?;
            if let Some(first) = first_prefix {
                lake.execute(
                    ROLLED_PAGE_PREFIXES_SQL,
                    duckdb::params![
                        "one",
                        &host_filter(&["a.test"]),
                        0_i64,
                        172800_i64,
                        10_i64,
                        false,
                        measure == Measure::Visitors,
                        true,
                        first,
                    ],
                )?;
            }
            for (first, last) in [(1_i64, 5_i64), (6, 12)] {
                lake.execute(
                    &metric_sql(&PAGE_PREFIX_FRAGMENT_SQL),
                    duckdb::params![
                        "one",
                        &host_filter(&["a.test"]),
                        0_i64,
                        172800_i64,
                        10_i64,
                        None::<i64>,
                        0_i64,
                        172800_i64,
                        measure == Measure::Visitors,
                        first,
                        last,
                        false,
                        first_prefix,
                    ],
                )?;
            }
            lake.execute(
                PAGE_PREFIXES_SQL,
                duckdb::params![
                    "one",
                    &host_filter(&["a.test"]),
                    0_i64,
                    172800_i64,
                    10_i64,
                    2_i64,
                    false,
                    None::<i64>,
                    0_i64,
                    172800_i64,
                ],
            )?;
            lake.execute_batch(SHORT_PAGE_TOTALS_SQL)?;
            assert_eq!(
                lake.query_row(
                    "SELECT total FROM report_short_page_totals WHERE label = '/aaa'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?,
                2
            );
            lake.execute_batch(CREATE_RANKED_EVENT_PATHS_SQL)?;
            lake.execute(
                &metric_sql(&RANKED_EVENT_PATHS_SQL),
                duckdb::params![
                    "one",
                    &host_filter(&["a.test"]),
                    0_i64,
                    172800_i64,
                    10_i64,
                    None::<i64>,
                    0_i64,
                    172800_i64,
                    1_i64,
                    11_i64,
                    false,
                ],
            )?;
            let kept = lake.query_row(
                "SELECT count(*) FROM report_page_prefixes WHERE prefix = '/discard'",
                [],
                |row| row.get::<_, i64>(0),
            )?;
            assert_eq!(kept, 0);

            for section in [Section::All, Section::Single(Dimension::Pages)] {
                let plain = report_sql(section, measure, VisitorAccuracy::Estimated);
                let pruned = report_sql_with_page_prefixes(
                    section,
                    measure,
                    VisitorAccuracy::Estimated,
                    ReportPaths::Prefetched,
                );
                assert_eq!(read(&pruned)?, read(&plain)?, "{section:?} {measure:?}");
            }
        }
        lake.execute_batch(
            "DELETE FROM report_tail WHERE name = 'pageview';
             DROP TABLE report_ranked_event_paths;
             DROP TABLE report_short_page_totals;
             CREATE TEMP TABLE report_short_page_totals AS
             SELECT path AS label, count(*) AS total
             FROM archive.events WHERE length(path) <= 16 GROUP BY path;",
        )?;
        for section in [Section::All, Section::Single(Dimension::Pages)] {
            for measure in [Measure::Visitors, Measure::Count] {
                let plain = report_sql(section, measure, VisitorAccuracy::Estimated);
                let shortlisted = report_sql_with_page_prefixes(
                    section,
                    measure,
                    VisitorAccuracy::Estimated,
                    ReportPaths::Shortlist,
                );
                assert_eq!(
                    read(&shortlisted)?,
                    read(&plain)?,
                    "{section:?} {measure:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn referrer_counts_and_partial_coverage_survive_rollups() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        archive_fixture(&lake)?;
        lake.execute_batch(
            "INSERT INTO fixture VALUES
                (1,'one','example.com','/','pageview',1,'{\"source\":\"Google\",\"referrer_host\":\"www.google.de\",\"referrer_host_recorded\":true}'),
                (2,'one','example.com','/','pageview',2,'{\"source\":\"Direct\",\"referrer_host_recorded\":true}'),
                (3,'one','example.com','/','pageview',3,'{\"source\":\"Google\"}');"
        )?;
        ingest_fixture(&lake)?;
        // A historical rollup has pageview totals but no referrer coverage metadata.
        lake.execute_batch(
            "INSERT INTO archive.daily_counts VALUES
            (0,'one','example.com','pageviews','pageview',NULL,5),
            (0,'one','example.com','sources','Old source',NULL,5);",
        )?;
        let read = || -> Result<BTreeMap<(String, String), i64>> {
            let mut statement = lake.prepare(VisitorAccuracy::Exact.sql())?;
            let mut rows = statement.query(duckdb::params![
                "one",
                &host_filter(&["example.com"]),
                0_i64,
                86400_i64,
                3_i64,
                100_i64,
                true,
                "[]",
                None::<i64>,
                0_i64,
                86400_i64
            ])?;
            let mut result = BTreeMap::new();
            while let Some(row) = rows.next()? {
                result.insert((row.get(0)?, row.get(1)?), row.get(3)?);
            }
            Ok(result)
        };
        let before = read()?;
        assert_eq!(before[&("sources".into(), "Google".into())], 2);
        assert_eq!(before[&("referrers".into(), "www.google.de".into())], 1);
        assert_eq!(before[&("_referrer_coverage".into(), "recorded".into())], 2);
        assert_eq!(before[&("_referrer_total".into(), "pageview".into())], 8);
        lake.execute(
            &crate::reporting::sql::summary_counts(
                include_str!("sql/retention/retention_events.sql"),
                include_str!("sql/retention/retention_counts.sql"),
            ),
            duckdb::params![0_i64, 86400_i64],
        )?;
        lake.execute("DELETE FROM archive.events", [])?;
        assert_eq!(before, read()?);

        // A saved goal below the normal ranking cutoff still needs an exact count.
        lake.execute_batch(
            "INSERT INTO archive.daily_counts VALUES
            (0,'one','example.com','events','common',NULL,10),
            (0,'one','example.com','events','signup',NULL,2),
            (0,'one','example.com','events','other',NULL,3)",
        )?;
        let mut statement = lake.prepare(VisitorAccuracy::Exact.sql())?;
        let rows = statement.query_map(
            duckdb::params![
                "one",
                &host_filter(&["example.com"]),
                0_i64,
                86400_i64,
                3_i64,
                1_i64,
                true,
                r#"["signup"]"#,
                None::<i64>,
                0_i64,
                86400_i64
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )?;
        let mut events = Vec::new();
        for row in rows {
            let (dimension, label, count) = row?;
            if dimension == "events" {
                events.push((label, count));
            }
        }
        assert_eq!(events, vec![("common".into(), 10), ("signup".into(), 2)]);
        Ok(())
    }

    #[test]
    fn resolves_presentation_metadata_without_changing_counts() {
        let mut report = Report {
            visitor_count_accuracy: VisitorAccuracy::Exact,
            funnel_limit_reached: false,
            funnels: vec![],
            funnel_raw_from: None,
            rolled_up: true,
            referrer_coverage: ReferrerCoverage::default(),
            sections: BTreeMap::from([(
                Dimension::Sources,
                vec![Row {
                    label: "Google".into(),
                    country: None,
                    count: 42,
                    visitors: None,
                    icon_host: None,
                }],
            )]),
        };
        report.resolve_source_icons(|_| Some("google.com".into()));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["sections"]["sources"][0]["icon_host"], "google.com");
        assert_eq!(json["sections"]["sources"][0]["count"], 42);
        assert_eq!(json["sections"]["sources"][0]["label"], "Google");
    }
}
