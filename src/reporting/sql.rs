//! SQL inputs for the three page-path plans used by breakdowns and funnels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportPaths {
    All,
    Prefetched,
    Shortlist,
}

impl ReportPaths {
    pub(crate) fn events(self, archive_filter: &str) -> String {
        let archive_source = match self {
            Self::All => "archive.events",
            Self::Prefetched | Self::Shortlist => "report_ranked_archive_events",
        };
        format!(
            include_str!("../sql/reports/breakdown_events.sql"),
            archive_source = archive_source,
            archive_filter = archive_filter
        )
    }

    pub(crate) fn dimension_path(self) -> &'static str {
        match self {
            Self::All => "path",
            Self::Prefetched | Self::Shortlist => "ranked_path",
        }
    }

    pub(crate) fn dimensions(self) -> String {
        format!(
            include_str!("../sql/shared/page_dimensions.sql"),
            dimension_path = self.dimension_path()
        )
    }

    pub(crate) fn pageviews(self, pages_only: bool) -> String {
        const JOINED: &str = "events LEFT JOIN report_ranked_event_paths p USING (seq)";
        const SHORT_RANK: &str = "CASE WHEN visitor IS NOT NULL AND path IN (SELECT label FROM report_short_page_totals) THEN path END AS ranked_path";
        const SHORT_SESSION: &str =
            "CASE WHEN NOT coalesce(seq >= $9 AND bucket >= $10 AND bucket < $11, false)
            AND coalesce(typed_attributes.session_id, meta[1]::UBIGINT) IS NOT NULL THEN path END AS path";
        if pages_only {
            let (source, paths, guard) = match self {
                Self::All => ("events", "path".to_owned(), ""),
                Self::Shortlist => ("events", format!("NULL::VARCHAR AS path, {SHORT_RANK}"), ""),
                Self::Prefetched => (
                    JOINED,
                    "NULL::VARCHAR AS path, p.ranked_path".to_owned(),
                    "AND p.ranked_path IS NOT NULL",
                ),
            };
            return format!(
                "pageviews AS (SELECT seq, host, bucket, {paths}, visitor AS visitor_id,
                NULL::UBIGINT AS session_id, NULL::VARCHAR AS referrer_host_recorded
                FROM {source} WHERE {{is_pageview}} {guard}),"
            );
        }
        let (source, input_paths, output_paths, guard) = match self {
            Self::All => ("events", "path", "path".to_owned(), ""),
            Self::Shortlist => (
                "events",
                "path",
                format!("{SHORT_SESSION}, {SHORT_RANK}"),
                "",
            ),
            Self::Prefetched => (
                JOINED,
                "p.session_path AS path, p.ranked_path",
                "path, ranked_path".to_owned(),
                "AND (p.ranked_path IS NOT NULL OR p.session_path IS NOT NULL OR details IS NOT NULL OR typed_attributes IS NOT NULL OR visitor IS NOT NULL)",
            ),
        };
        format!(
            include_str!("../sql/shared/pageview_columns.sql"),
            source = source,
            input_paths = input_paths,
            output_paths = output_paths,
            guard = guard
        )
    }
}

/// Archive summaries and raw reports use the same dimension and pageview projections.
pub(crate) fn summary_counts(input: &str, counts: &str) -> String {
    super::metric_sql(
        &[
            input,
            "pageviews AS (SELECT *, country AS country_name FROM events WHERE {is_pageview}),",
            &ReportPaths::All.dimensions(),
            counts,
        ]
        .concat(),
    )
}
