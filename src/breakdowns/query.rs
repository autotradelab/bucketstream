use super::{
    BreakdownQuery, Dimension, Measure, ReferrerCoverage, Row, Section, VisitorAccuracy,
    dimensions::VISIBLE,
};
use crate::{
    config::BREAKDOWN_RANK_LIMIT,
    reporting::{metric_sql, sql::ReportPaths},
};
use anyhow::Result;
use std::{collections::BTreeMap, sync::LazyLock};

type Sections = BTreeMap<Dimension, Vec<Row>>;

impl BreakdownQuery<'_> {
    pub(super) fn load_sections(
        &self,
        goals: &[crate::model::EventName],
        accuracy: VisitorAccuracy,
        paths: ReportPaths,
    ) -> Result<(Sections, ReferrerCoverage)> {
        let scoped;
        let sql = if paths == ReportPaths::All
            && self.section == Section::All
            && self.measure == Measure::Visitors
        {
            accuracy.sql()
        } else {
            scoped = report_sql_with_page_prefixes(self.section, self.measure, accuracy, paths);
            &scoped
        };
        let mut referrer_coverage = ReferrerCoverage::default();
        let mut statement = self.lake.prepare(sql)?;
        let mut rows = statement.query(duckdb::params![
            self.site,
            &self.hosts,
            self.range.from.0,
            self.range.to.0,
            self.watermark,
            BREAKDOWN_RANK_LIMIT,
            self.rolled_up,
            serde_json::to_string(goals)?,
            self.first_summary,
            self.complete_from,
            self.complete_before,
        ])?;
        let mut sections = Sections::new();
        while let Some(row) = rows.next()? {
            let dimension: String = row.get("dimension")?;
            if dimension == "_referrer_total" {
                referrer_coverage.total_pageviews += row.get::<_, i64>("total")?;
                continue;
            }
            if dimension == "_referrer_coverage" {
                if row.get::<_, String>("label")? == "recorded" {
                    referrer_coverage.recorded_pageviews += row.get::<_, i64>("total")?;
                }
                continue;
            }
            let dimension = Dimension::try_from(dimension)?;
            sections.entry(dimension).or_default().push(Row {
                label: row.get("label")?,
                country: row.get("country")?,
                count: row.get("total")?,
                visitors: row.get("visitors")?,
                icon_host: None,
            });
        }
        Ok((sections, referrer_coverage))
    }
}

static EXACT_SQL: LazyLock<String> =
    LazyLock::new(|| report_sql(Section::All, Measure::Visitors, VisitorAccuracy::Exact));
static ESTIMATED_SQL: LazyLock<String> =
    LazyLock::new(|| report_sql(Section::All, Measure::Visitors, VisitorAccuracy::Estimated));

impl VisitorAccuracy {
    pub(super) fn sql(self) -> &'static str {
        match self {
            Self::Estimated => &ESTIMATED_SQL,
            Self::Exact | Self::Unavailable => &EXACT_SQL,
        }
    }
}

pub(super) fn report_sql(section: Section, measure: Measure, accuracy: VisitorAccuracy) -> String {
    report_sql_with_page_prefixes(section, measure, accuracy, ReportPaths::All)
}

pub(super) fn report_sql_with_page_prefixes(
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

    let (dimension_sql, mut filter) = dimension_projection(section, dimensions, paths);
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

    metric_sql(&format!(
        include_str!("query.sql"),
        events = events,
        coverage_columns = coverage_columns,
        pageviews = columns,
        dimensions = dimension_sql,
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
    ))
}

fn dimension_projection(
    section: Section,
    dimensions: &[Dimension],
    paths: ReportPaths,
) -> (String, String) {
    use Dimension::*;
    if section == Section::All {
        return (paths.dimensions(), "true".into());
    }
    let mut names: Vec<_> = dimensions
        .iter()
        .map(|d| format!("'{}'", d.column().0))
        .collect();
    if dimensions.contains(&Referrers) {
        names.extend(["'_referrer_coverage'".into(), "'_referrer_total'".into()]);
    }
    let filter = format!("dimension IN ({})", names.join(","));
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

    let sql = format!("page_dimensions AS (
            SELECT seq, host, bucket, visitor_id AS visitor, attr[1] AS dimension, attr[2] AS label, attr[3] AS country
            FROM (SELECT seq, host, bucket, visitor_id, {projection} AS attr FROM pageviews)
            WHERE attr[2] IS NOT NULL),");
    (sql, filter)
}
