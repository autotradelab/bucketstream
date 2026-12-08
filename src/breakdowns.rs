use std::{collections::BTreeMap, path::Path, sync::LazyLock};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{
    archive::Archive,
    config::{BREAKDOWN_RANK_LIMIT, UTC_DAY_SECONDS},
    spool,
    stats::{Range, ReportSnapshot, ScopedReport, StatsScope},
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportPaths {
    All,
    Prefetched,
    Shortlist,
}

fn report_sql(section: Section, measure: Measure, accuracy: VisitorAccuracy) -> String {
    report_sql_with_page_prefixes(section, measure, accuracy, ReportPaths::All, None)
}

fn report_sql_with_page_prefixes(
    section: Section,
    measure: Measure,
    accuracy: VisitorAccuracy,
    paths: ReportPaths,
    report_scope_first: Option<i64>,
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
    let events = include_str!("breakdown_events.sql").replace("/* archive_filter */", if visitors { "" } else {
        "AND NOT coalesce(seq >= $9 AND received_second >= $10 AND received_second < $11, false)"
    });
    let mut dimension_sql = include_str!("page_dimensions.sql").to_owned();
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
            SELECT seq, host, day, visitor_id AS visitor, attr[1] AS dimension, attr[2] AS label, attr[3] AS country
            FROM (SELECT seq, host, day, visitor_id, {projection} AS attr FROM pageviews)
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
        dimension_sql = dimension_sql
            .replace("[path,channel,", "[ranked_path,channel,")
            .replace("('pages', path,", "('pages', ranked_path,");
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
    let daily_count_guard = report_scope_first.map_or_else(String::new, |first| {
        format!("AND NOT coalesce(seq >= {first} AND day >= $10 AND day < $11, false)")
    });
    let daily_counts = if report_scope_first.is_some() {
        include_str!("breakdown_rolled_event_counts.sql")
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
    let body = include_str!("breakdowns.sql")
        .replace("{page_count_guard}", page_count_guard)
        .replace("{short_page_counts}", short_page_counts)
        .replace("{daily_count_guard}", &daily_count_guard)
        .replace("{daily_counts}", daily_counts)
        .replace("{coverage_input}", raw_coverage)
        .replace("{visitor_count}", count)
        .replace("{with_visitors}", &visitors.to_string())
        .replace(
            "{page_labels}",
            &(!matches!(section, Section::Single(Events | EntryPages | ExitPages))).to_string(),
        )
        .replace(
            "{sessions}",
            &(includes(EntryPages) || includes(ExitPages)).to_string(),
        )
        .replace("{coverage}", &includes(Referrers).to_string())
        .replace("{custom_events}", &includes(Events).to_string())
        .replace("{section_filter}", &filter);
    let columns = if section == Section::Single(Pages) {
        "pageviews AS (SELECT seq,host,day,path,visitor AS visitor_id,NULL::VARCHAR AS session_id,
             NULL::VARCHAR AS referrer_host_recorded FROM events WHERE name='pageview'),"
    } else {
        include_str!("pageview_columns.sql")
    };
    let columns = if paths == ReportPaths::Shortlist {
        // Exact page totals come from the shortlist. Keep raw paths only for
        // shortlisted visitors and session edges outside legacy summaries.
        let ranked = "CASE WHEN visitor IS NOT NULL AND path IN (SELECT label FROM report_short_page_totals) THEN path END AS ranked_path";
        if section == Section::Single(Pages) {
            columns.replace(
                "host,day,path,visitor",
                &format!("host,day,NULL::VARCHAR AS path,{ranked},visitor"),
            )
        } else {
            columns.replace(
                "host, day, path,\n",
                &format!(
                    "host, day, CASE WHEN NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false)
                       AND coalesce(typed_attributes.session_id, meta[1]) IS NOT NULL THEN path END AS path,
                     {ranked},\n"
                ),
            )
        }
    } else if paths == ReportPaths::Prefetched {
        if section == Section::Single(Pages) {
            columns
                .replace(
                    "host,day,path,visitor",
                    "host,day,NULL::VARCHAR AS path,p.ranked_path,visitor",
                )
                .replace(
                    "FROM events WHERE",
                    "FROM events LEFT JOIN report_ranked_event_paths p USING (seq) WHERE p.ranked_path IS NOT NULL AND",
                )
        } else {
            // Path strings are fetched only for ranked pages and session edges.
            columns
                .replace(
                    "host, day, path, visitor",
                    "host, day, p.session_path AS path, p.ranked_path, visitor",
                )
                .replace(
                    "FROM events WHERE",
                    "FROM events LEFT JOIN report_ranked_event_paths p USING (seq)
                     WHERE (p.ranked_path IS NOT NULL OR p.session_path IS NOT NULL
                            OR details IS NOT NULL OR typed_attributes IS NOT NULL OR visitor IS NOT NULL) AND",
                )
                .replace("host, day, path,\n", "host, day, path, ranked_path,\n")
        }
    } else {
        columns.to_owned()
    };
    let coverage_columns = if prune_pages {
        "raw_pageview_coverage AS NOT MATERIALIZED (
            SELECT seq, day, coalesce(typed_attributes.referrer_host_recorded,
                    json_extract_string(details, '$.referrer_host_recorded')) AS referrer_host_recorded
            FROM events WHERE name = 'pageview'
        ),"
    } else {
        ""
    };
    let events = if prune_pages {
        events.replace("FROM archive.events", "FROM report_ranked_archive_events")
    } else {
        events
    };
    events + coverage_columns + &columns + &dimension_sql + &body
}

const PAGE_PREFIXES_SQL: &str = concat!(
    "CREATE TEMP TABLE report_page_prefixes AS ",
    include_str!("breakdown_page_prefixes.sql"),
);
const ROLLED_PAGE_PREFIXES_SQL: &str = "INSERT INTO report_page_prefix_fragments
     SELECT first_seq, prefix, CASE WHEN $6 THEN 0 ELSE pageviews END,
            pageviews, complete_label, $7 AND has_visitor, $8 AND has_session
     FROM archive.recent_daily_page_prefixes
     WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
       AND day >= $3 AND day < $4 AND batch_end >= $9 AND batch_end <= $5";
const CREATE_PAGE_PREFIX_FRAGMENTS_SQL: &str = "CREATE TEMP TABLE report_page_prefix_fragments (
        first_seq BIGINT, prefix VARCHAR, total BIGINT, labels BIGINT, complete_label BOOLEAN,
        has_visitor BOOLEAN, has_session_edge BOOLEAN
    )";
const PAGE_PREFIX_FRAGMENT_SQL: &str = concat!(
    "INSERT INTO report_page_prefix_fragments ",
    include_str!("breakdown_events.sql"),
    include_str!("breakdown_page_prefix_fragments.sql"),
);
const SHORT_PAGE_TOTALS_SQL: &str = "CREATE TEMP TABLE report_short_page_totals AS
     SELECT f.prefix AS label, sum(f.total)::BIGINT AS total
     FROM report_page_prefix_fragments f JOIN report_page_prefixes p USING (prefix)
     GROUP BY f.prefix
     HAVING bool_and(f.complete_label) AND NOT bool_or(f.has_visitor OR f.has_session_edge)";
const CREATE_RANKED_EVENT_PATHS_SQL: &str = "CREATE TEMP TABLE report_ranked_event_paths (seq BIGINT, session_path VARCHAR, ranked_path VARCHAR)";
const RANKED_EVENT_PATHS_SQL: &str = concat!(
    "INSERT INTO report_ranked_event_paths ",
    include_str!("breakdown_events.sql"),
    include_str!("breakdown_ranked_event_paths.sql"),
);
const PAGE_PREFIX_BATCH_SIZE: i64 = 65_536;

static EXACT_SQL: LazyLock<String> =
    LazyLock::new(|| report_sql(Section::All, Measure::Visitors, VisitorAccuracy::Exact));
static ESTIMATED_SQL: LazyLock<String> =
    LazyLock::new(|| report_sql(Section::All, Measure::Visitors, VisitorAccuracy::Estimated));

type SequenceBounds = (Option<i64>, Option<i64>);

struct DailyReportScope {
    first: i64,
    partial: SequenceBounds,
    details: SequenceBounds,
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

fn load_daily_report_scope(
    lake: &duckdb::Connection,
    site: &str,
    hosts: &str,
    range: Range,
    watermark: i64,
    first_summary: Option<i64>,
    complete: (i64, i64),
) -> Result<Option<DailyReportScope>> {
    let first: Option<i64> = lake.query_row(
        "SELECT min(first_seq) FROM archive.recent_report_scope_progress
         WHERE last_seq = $1 AND ($2 IS NULL OR first_seq >= $2)",
        duckdb::params![watermark, first_summary],
        |row| row.get(0),
    )?;
    let Some(first) = first else { return Ok(None) };
    lake.execute(
        "CREATE TEMP TABLE report_daily_counts AS
         SELECT name, first_seq, last_seq, first_detail_seq, last_detail_seq, total, recorded,
                day >= $3 AND day < $4 AS complete
         FROM archive.recent_daily_report_counts
         WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
           AND day >= ($5 // 86400) * 86400 AND day < $6
           AND batch_end >= $7 AND batch_end <= $8",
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
    )?;
    let (partial, details, pageviews) = lake.query_row(
        "SELECT min(first_seq) FILTER (WHERE NOT complete),
                max(last_seq) FILTER (WHERE NOT complete),
                min(first_detail_seq), max(last_detail_seq),
                coalesce(sum(total) FILTER (WHERE complete AND name = 'pageview'), 0)::BIGINT
         FROM report_daily_counts",
        [],
        |row| {
            Ok((
                (row.get(0)?, row.get(1)?),
                (row.get(2)?, row.get(3)?),
                row.get(4)?,
            ))
        },
    )?;
    Ok(Some(DailyReportScope {
        first,
        partial,
        details,
        pageviews,
    }))
}

fn stage_page_shortlist(
    lake: &duckdb::Connection,
    site: &str,
    hosts: &str,
    watermark: i64,
    complete: (i64, i64),
    coverage_first: i64,
    rank_limit: i64,
) -> Result<bool> {
    let covered: bool = lake.query_row(
        "SELECT EXISTS(SELECT 1 FROM archive.recent_prefix_shortlist_progress
                       WHERE last_seq = ?1 AND first_seq <= ?2)",
        [watermark, coverage_first],
        |row| row.get(0),
    )?;
    if !covered {
        return Ok(false);
    }
    lake.execute(
        "CREATE TEMP TABLE report_page_shortlist AS
         SELECT first_seq, prefix, pageviews, has_visitor, has_session
         FROM archive.recent_daily_prefix_shortlist
         WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
           AND day >= $3 AND day < $4 AND batch_end >= $5 AND batch_end <= $6",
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

pub fn query(
    spool_path: &Path,
    archive: &Archive,
    scope: StatsScope,
    range: Range,
    goals: &[crate::model::EventName],
    definitions: &[crate::funnels::Funnel],
    selection: (Section, Measure),
) -> Result<Report> {
    let mut lake = archive.connection()?;
    let mut local = spool::open(spool_path)?;
    let (snapshot, pending) = ReportSnapshot::pin(archive, &mut lake, &mut local)?;
    let scoped = snapshot.for_site(scope, range)?;
    stage_tail(&scoped, &pending)?;
    pending.commit()?;
    let report = compute(&scoped, goals, definitions, selection)?;
    snapshot.lake.commit()?;
    Ok(report)
}

pub(crate) fn stage_tail(report: &ScopedReport<'_>, pending: &rusqlite::Connection) -> Result<()> {
    let ScopedReport {
        lake,
        scope,
        hosts_json,
        range,
        watermark,
        accepted,
        ..
    } = report;
    lake.execute_batch(
        "CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);",
    )?;
    let mut statement = pending.prepare(
        "SELECT seq,host,path,name,details FROM pending
         WHERE site = ?1 AND host IN (SELECT value FROM json_each(?2))
           AND received_second >= ?3 AND received_second < ?4 AND seq > ?5 AND seq <= ?6",
    )?;
    let mut rows = statement.query(rusqlite::params![
        scope.site.as_str(),
        hosts_json.as_str(),
        range.from.0,
        range.to.0,
        watermark.0,
        accepted.0
    ])?;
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
        hosts_json,
        range,
        archived,
        accepted,
        watermark,
        retention,
        rolled_up,
    } = report;
    let (range, watermark, rolled_up) = (*range, *watermark, *rolled_up);
    // Summary fragments cover complete committed batches and whole UTC days.
    let first_summary = if archived <= accepted {
        snapshot.query_row(
            "SELECT min(first_seq) FROM archive.recent_breakdown_state",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )?
    } else {
        None
    };
    let complete_from = ((range.from.0 + UTC_DAY_SECONDS - 1) / UTC_DAY_SECONDS * UTC_DAY_SECONDS)
        .max(retention.before);
    let complete_before = range.to.0 / UTC_DAY_SECONDS * UTC_DAY_SECONDS;
    let sql_timer = crate::metrics::report_sql_timer("breakdowns");

    let (section, measure) = selection;
    let wide_pages = range.to.0 - range.from.0 > UTC_DAY_SECONDS
        && matches!(section, Section::All | Section::Single(Dimension::Pages));
    let daily_scope = if wide_pages && !rolled_up && archived <= accepted {
        load_daily_report_scope(
            snapshot,
            scope.site.as_str(),
            hosts_json,
            range,
            watermark.0,
            first_summary,
            (complete_from, complete_before),
        )?
    } else {
        None
    };
    let (visitor_count_accuracy, all_pages_covered) = if rolled_up {
        (VisitorAccuracy::Unavailable, false)
    } else if let Some(daily) = &daily_scope {
        let filter = sequence_filter(daily.first, daily.partial);
        let uncovered: i64 = snapshot.query_row(
            &format!(
                "SELECT (SELECT count(*) FROM archive.events
                WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
                  AND received_second >= $3 AND received_second < $4 AND seq <= $5
                  AND name = 'pageview' AND {filter}
                  AND NOT (seq >= $6 AND received_second >= $7 AND received_second < $8))
                  + (SELECT count(*) FROM report_tail WHERE name = 'pageview')"
            ),
            duckdb::params![
                scope.site.as_str(),
                hosts_json,
                range.from.0,
                range.to.0,
                watermark.0,
                daily.first,
                complete_from,
                complete_before
            ],
            |row| row.get(0),
        )?;
        (
            VisitorAccuracy::for_pageviews(daily.pageviews + uncovered),
            uncovered == 0,
        )
    } else {
        let pageviews = snapshot.query_row(
            include_str!("breakdown_pageview_count.sql"),
            duckdb::params![
                scope.site.as_str(),
                hosts_json,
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
        // A recovered or older writer may have advanced the archive without
        // these summaries. Only use coverage that matches the pinned watermark.
        let first_prefix = if archived <= accepted {
            snapshot.query_row(
                "SELECT min(first_seq) FROM archive.recent_page_prefix_progress
                 WHERE last_seq = $1 AND ($2 IS NULL OR first_seq >= $2)",
                duckdb::params![watermark.0, first_summary],
                |row| row.get::<_, Option<i64>>(0),
            )?
        } else {
            None
        };
        let use_shortlist = match (&daily_scope, first_prefix) {
            (Some(daily), Some(first)) if all_pages_covered && first <= daily.first => {
                stage_page_shortlist(
                    snapshot,
                    scope.site.as_str(),
                    hosts_json,
                    watermark.0,
                    (complete_from, complete_before),
                    daily.first,
                    BREAKDOWN_RANK_LIMIT,
                )?
            }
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
            if let Some(first) = first_prefix {
                snapshot.execute(
                    ROLLED_PAGE_PREFIXES_SQL,
                    duckdb::params![
                        scope.site.as_str(),
                        hosts_json,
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
                let sequence_guard = match (&daily_scope, first_prefix) {
                    (Some(daily), Some(first)) => {
                        let filter = sequence_filter(first.max(daily.first), daily.partial);
                        format!("AND {filter}")
                    }
                    _ => String::new(),
                };
                let mut query = snapshot.prepare(
                    &format!("SELECT DISTINCT (seq - 1) // $6 AS batch FROM archive.events
                     WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
                       AND received_second >= $3 AND received_second < $4 AND seq <= $5 AND name = 'pageview'
                       AND NOT coalesce(seq >= $7 AND received_second >= $8 AND received_second < $9, false)
                       {sequence_guard}
                     UNION
                     SELECT DISTINCT (seq - 1) // $6 FROM report_tail WHERE name = 'pageview'
                     ORDER BY 1"),
                )?;
                query
                    .query_map(
                        duckdb::params![
                            scope.site.as_str(),
                            hosts_json,
                            range.from.0,
                            range.to.0,
                            watermark.0,
                            PAGE_PREFIX_BATCH_SIZE,
                            first_prefix,
                            complete_from,
                            complete_before,
                        ],
                        |row| row.get::<_, i64>(0),
                    )?
                    .collect::<duckdb::Result<Vec<_>>>()?
            };
            let mut fragment = snapshot.prepare(PAGE_PREFIX_FRAGMENT_SQL)?;
            for batch in batches {
                let first = batch * PAGE_PREFIX_BATCH_SIZE + 1;
                let last = first.saturating_add(PAGE_PREFIX_BATCH_SIZE - 1);
                fragment.execute(duckdb::params![
                    scope.site.as_str(),
                    hosts_json,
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
                    first_prefix,
                ])?;
            }

            // A prefix's count bounds every label within it. Seed the cutoff with
            // prefixes known to contain one label, and retain every visitor-bearing
            // prefix so count ranking cannot discard a visitor-ranked result.
            snapshot.execute(
                PAGE_PREFIXES_SQL,
                duckdb::params![
                    scope.site.as_str(),
                    hosts_json,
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
            let mut paths = snapshot.prepare(RANKED_EVENT_PATHS_SQL)?;
            for first in ranked_batches {
                paths.execute(duckdb::params![
                    scope.site.as_str(),
                    hosts_json,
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
        let archive_filter = if let Some(daily) = &daily_scope {
            let bounds = merge_bounds(merge_bounds(daily.partial, daily.details), ranked);
            format!(" WHERE {}", sequence_filter(daily.first, bounds))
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
                daily_scope.as_ref().map(|daily| daily.first),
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
            hosts_json,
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
    use super::*;

    #[test]
    fn shortlist_distinguishes_an_exact_label_from_a_longer_path_with_the_same_prefix() -> Result<()>
    {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &concat!(
                include_str!("recent_page_prefix_schema.sql"),
                include_str!("recent_prefix_shortlist_schema.sql")
            )
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "CREATE TEMP VIEW page_prefix_events AS
             SELECT seq, 'one' AS site, 'a.test' AS host, 0::BIGINT AS day, path,
                    'pageview' AS name, NULL::VARCHAR AS visitor, NULL::VARCHAR AS session_id
             FROM (VALUES (1, '/0123456789abcde'), (2, '/0123456789abcde'),
                          (3, '/0123456789abcde-extra')) t(seq,path)",
        )?;
        lake.execute(
            concat!(
                "CREATE TEMP TABLE page_prefix_batch AS ",
                include_str!("recent_page_prefixes.sql")
            ),
            [3_i64],
        )?;
        lake.execute_batch(include_str!("store_page_prefixes.sql"))?;
        lake.execute_batch(include_str!("recent_prefix_shortlist.sql"))?;
        let totals: (i64, i64, bool) = lake.query_row(
            "SELECT (SELECT pageviews FROM archive.recent_daily_prefix_shortlist WHERE prefix IS NOT NULL),
                    (SELECT pageviews FROM archive.recent_daily_prefix_shortlist WHERE prefix IS NULL),
                    (SELECT complete_label FROM archive.recent_daily_page_prefixes)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(totals, (2, 1, false));
        Ok(())
    }

    #[test]
    fn shortlist_rejects_ties_identity_paths_and_stale_coverage() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &include_str!("recent_prefix_shortlist_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.recent_prefix_shortlist_progress VALUES (1, 20);
             INSERT INTO archive.recent_daily_prefix_shortlist VALUES
               (0,'one','a.test',1,10,'/alpha',8,false,false),
               (0,'one','a.test',1,10,'/beta',5,false,false),
               (0,'one','a.test',1,10,NULL,1,false,false),
               (86400,'one','a.test',1,20,NULL,2,false,false);",
        )?;
        let shortlist = |watermark| {
            stage_page_shortlist(&lake, "one", r#"["a.test"]"#, watermark, (0, 172800), 1, 2)
        };
        assert!(!shortlist(21)?);
        assert!(shortlist(20)?);
        lake.execute_batch("DROP TABLE report_page_shortlist")?;
        // Individually both fragments are below the cutoff, but together they tie it.
        lake.execute_batch(
            "UPDATE archive.recent_daily_prefix_shortlist SET pageviews = 4 WHERE day = 86400",
        )?;
        assert!(!shortlist(20)?);
        lake.execute_batch(
            "UPDATE archive.recent_daily_prefix_shortlist SET pageviews = 2, has_visitor = true
             WHERE day = 86400",
        )?;
        assert!(!shortlist(20)?);
        lake.execute_batch(
            "UPDATE archive.recent_daily_prefix_shortlist SET has_visitor = false, has_session = true
             WHERE day = 86400",
        )?;
        assert!(!shortlist(20)?);
        Ok(())
    }

    #[test]
    fn daily_report_scope_keeps_partial_days_and_checks_the_watermark() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &include_str!("recent_report_scope_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.recent_report_scope_progress VALUES (5, 23);
             INSERT INTO archive.recent_daily_report_counts VALUES
                (0,'one','a.test','pageview',8,5,8,NULL,NULL,4,0),
                (86400,'one','a.test','pageview',18,9,18,11,15,10,2),
                (86400,'one','b.test','pageview',18,9,18,9,18,50,5),
                (172800,'one','a.test','pageview',23,20,23,NULL,NULL,4,0);",
        )?;
        let range = serde_json::from_str::<crate::stats::StatsQuery>(
            r#"{"from":"1970-01-01T00:01:00Z","to":"1970-01-03T00:01:00Z"}"#,
        )?
        .range()
        .unwrap();
        let complete = (86_400, 172_800);
        assert!(
            load_daily_report_scope(&lake, "one", r#"["a.test"]"#, range, 22, None, complete,)?
                .is_none()
        );
        let scope =
            load_daily_report_scope(&lake, "one", r#"["a.test"]"#, range, 23, None, complete)?
                .expect("scope covers the pinned archive");
        assert_eq!(scope.pageviews, 10);
        assert_eq!(scope.partial, (Some(5), Some(23)));
        assert_eq!(scope.details, (Some(11), Some(15)));
        assert_eq!(
            sequence_filter(scope.first, scope.partial),
            "(seq < 5 OR seq BETWEEN 5 AND 23)"
        );
        Ok(())
    }

    #[test]
    fn threshold_uses_scoped_whole_days_raw_edges_and_pending_pageviews() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR);
             CREATE TEMP TABLE report_tail (name VARCHAR);
             INSERT INTO archive.events VALUES
                 (1,'one','a.test',200,'pageview'), (2,'one','a.test',201,'pageview'),
                 (3,'one','a.test',86401,'pageview'), (4,'one','a.test',86410,'pageview'),
                 (5,'one','b.test',86401,'pageview'), (6,'other','a.test',86401,'pageview'),
                 (7,'one','a.test',86401,'signup'), (9,'one','a.test',86401,'pageview');",
        )?;
        lake.execute_batch(
            &include_str!("recent_breakdown_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "INSERT INTO archive.recent_daily_breakdowns VALUES
                 (0,'one','a.test',2,'_referrer_total','pageview',NULL,249997),
                 (0,'one','a.test',2,'pages','/',NULL,249997),
                 (0,'one','a.test',9,'_referrer_total','pageview',NULL,100);
             INSERT INTO report_tail VALUES ('signup');",
        )?;
        let count = |first: Option<i64>| -> duckdb::Result<i64> {
            lake.query_row(
                include_str!("breakdown_pageview_count.sql"),
                duckdb::params!["one", r#"["a.test"]"#, 0, 86410, 8, first, 0, 86400],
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

    #[test]
    fn breakdown_fragments_preserve_distinct_visitors_and_session_edges() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR,
                name VARCHAR, received_second BIGINT, details VARCHAR);
             CREATE TEMP TABLE stage AS SELECT * FROM archive.events LIMIT 0;
             CREATE TEMP TABLE report_tail AS SELECT seq,site,host,path,name,details FROM archive.events;
             INSERT INTO archive.events VALUES
                (1,'one','example.com','/legacy','pageview',100,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s'));
             INSERT INTO stage VALUES
                (2,'one','example.com','/shared','pageview',150,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s','source','Direct')),
                (3,'one','example.com','/shared','pageview',86401,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s','source','Direct')),
                (4,'one','example.com','/edge','pageview',86410,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s')),
                (5,'one','example.com','/outside','pageview',86500,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s')),
                (6,'one','example.com','/edge','signup',86430,NULL),
                (7,'other','other.test','/private','pageview',100,NULL),
                (9,'one','alias.test','/shared','pageview',150,json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee')),
                (10,'one','alias.test','/shared','pageview',151,NULL);
             INSERT INTO archive.events SELECT * FROM stage;
             INSERT INTO report_tail VALUES
                (8,'one','example.com','/pending','pageview',json_object('visitor_id','aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee','session_id','s'));",
        )?;
        // A typed row, legacy JSON rows and the pending row share a visitor.
        lake.execute_batch(
            "ALTER TABLE archive.events ADD COLUMN visitor_id UUID;
             UPDATE archive.events SET visitor_id = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',
                 details = json_merge_patch(details, '{\"visitor_id\":null}') WHERE seq IN (2,9);",
        )?;
        lake.execute_batch(include_str!("event_columns.sql"))?;
        lake.execute_batch(include_str!("retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("recent_breakdown_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        let counts_sql = concat!(
            include_str!("recent_breakdown_events.sql"),
            include_str!("pageview_columns.sql"),
            include_str!("page_dimensions.sql"),
            include_str!("recent_breakdown_counts.sql")
        );
        for (start, end) in [(2_i64, 3_i64), (4, 10)] {
            lake.execute("DELETE FROM stage", [])?;
            lake.execute(
                "INSERT INTO stage SELECT seq,site,host,path,name,received_second,details FROM archive.events WHERE seq BETWEEN ? AND ?",
                [start, end],
            )?;
            lake.execute(counts_sql, [end])?;
            lake.execute(include_str!("recent_session_pages.sql"), [end])?;
        }
        let read = |sql: &str, first: Option<i64>, end: i64, whole_end: i64| -> Result<_> {
            let mut query = lake.prepare(sql)?;
            let mut rows = query.query(duckdb::params![
                "one",
                r#"["example.com","alias.test"]"#,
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
            assert_eq!(summarized[&("entry_pages".into(), "/legacy".into())].0, 1);
            assert_eq!(summarized[&("exit_pages".into(), "/pending".into())].0, 1);
        }
        Ok(())
    }

    #[test]
    fn prefix_pruning_preserves_count_ties_and_visitor_rankings() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR,
                name VARCHAR, received_second BIGINT, details VARCHAR, visitor_id UUID);
             CREATE TEMP TABLE report_tail (seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);
             INSERT INTO archive.events
             SELECT seq, 'one', 'a.test', path, 'pageview', 100, details, NULL
             FROM (VALUES
                (1, '/aaa', NULL), (2, '/aaa', NULL),
                (3, '/bbb', NULL), (4, '/bbb', NULL),
                (5, '/ccccccccccccccc-one', NULL), (6, '/ccccccccccccccc-two', NULL),
                (7, '/zz-visitor', '{\"visitor_id\":\"v1\",\"session_id\":\"s1\"}'),
                (8, '/zz-visitor', '{\"visitor_id\":\"v2\",\"session_id\":\"s2\"}'),
                (9, '/discard', NULL), (10, '/ddddddddddddddd-later', NULL)
             ) t(seq, path, details);
             INSERT INTO report_tail VALUES (11,'a.test','/pending','pageview','{\"visitor_id\":\"v3\",\"session_id\":\"s1\"}');",
        )?;
        lake.execute_batch(include_str!("event_columns.sql"))?;
        lake.execute_batch(include_str!("retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("recent_breakdown_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;

        lake.execute_batch(
            &include_str!("recent_page_prefix_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "CREATE TEMP VIEW page_prefix_events AS
             SELECT seq,site,host,0::BIGINT AS day,path,name,
                    json_extract_string(details,'$.visitor_id') AS visitor,
                    json_extract_string(details,'$.session_id') AS session_id
             FROM archive.events",
        )?;
        lake.execute(
            concat!(
                "CREATE TEMP TABLE page_prefix_batch AS ",
                include_str!("recent_page_prefixes.sql")
            ),
            [10_i64],
        )?;
        lake.execute_batch(include_str!("store_page_prefixes.sql"))?;

        lake.execute_batch(
            "CREATE TEMP VIEW report_ranked_archive_events AS SELECT * FROM archive.events",
        )?;
        let read = |sql: &str| -> Result<_> {
            let mut query = lake.prepare(sql)?;
            let mut rows = query.query(duckdb::params![
                "one",
                r#"["a.test"]"#,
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
                        r#"["a.test"]"#,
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
            for (first, last) in [(1_i64, 5_i64), (6, 11)] {
                lake.execute(
                    PAGE_PREFIX_FRAGMENT_SQL,
                    duckdb::params![
                        "one",
                        r#"["a.test"]"#,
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
                    r#"["a.test"]"#,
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
                RANKED_EVENT_PATHS_SQL,
                duckdb::params![
                    "one",
                    r#"["a.test"]"#,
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
                    None,
                );
                assert_eq!(read(&pruned)?, read(&plain)?, "{section:?} {measure:?}");
            }
        }
        lake.execute_batch(
            "DELETE FROM report_tail;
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
                    None,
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
        lake.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR,
                name VARCHAR, received_second BIGINT, details VARCHAR);
             CREATE TEMP TABLE report_tail AS SELECT seq,site,host,path,name,details FROM archive.events;
             INSERT INTO archive.events VALUES
                (1,'one','example.com','/','pageview',1,'{\"source\":\"Google\",\"referrer_host\":\"www.google.de\",\"referrer_host_recorded\":true}'),
                (2,'one','example.com','/','pageview',2,'{\"source\":\"Direct\",\"referrer_host_recorded\":true}'),
                (3,'one','example.com','/','pageview',3,'{\"source\":\"Google\"}');"
        )?;
        lake.execute_batch("ALTER TABLE archive.events ADD COLUMN visitor_id UUID")?;
        lake.execute_batch(include_str!("event_columns.sql"))?;
        lake.execute_batch(include_str!("retention_schema.sql"))?;
        lake.execute_batch(
            &include_str!("recent_breakdown_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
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
                r#"["example.com"]"#,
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
            concat!(
                include_str!("retention_events.sql"),
                include_str!("pageview_columns.sql"),
                include_str!("page_dimensions.sql"),
                include_str!("retention_counts.sql")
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
                r#"["example.com"]"#,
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
