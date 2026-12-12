//! Compile distinct steps once, then stream the ordered matches by session.
use super::{Funnel, ResultRow, Step};
use crate::model::Sequence;
use crate::reporting::{Range, SiteScope, metric_sql, sql::ReportPaths};
use anyhow::{Context, Result};
use std::collections::HashMap;

// Bound both the sort and the number of per-funnel state transitions. The extra
// row detects overflow so the API never publishes a partial completion rate.
const MAX_MATCHING_ROWS: usize = 250_000;
const MAX_STEP_CHECKS: usize = 4_000_000;

pub fn count(
    lake: &duckdb::Connection,
    scope: &SiteScope,
    range: Range,
    watermark: Sequence,
    definitions: &[Funnel],
    paths: ReportPaths,
) -> Result<Option<Vec<ResultRow>>> {
    if definitions.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let limit = MAX_MATCHING_ROWS.min(MAX_STEP_CHECKS / definitions.len());
    count_with_limit(lake, scope, range, watermark, definitions, limit, paths)
}

pub(super) fn count_with_limit(
    lake: &duckdb::Connection,
    scope: &SiteScope,
    range: Range,
    watermark: Sequence,
    definitions: &[Funnel],
    limit: usize,
    paths: ReportPaths,
) -> Result<Option<Vec<ResultRow>>> {
    let mut results = normalize(definitions)?;
    let (tokens, programs) = compile_steps(&results);
    let mut statement = lake.prepare(&matches_sql(paths))?;
    let mut events = statement.query(duckdb::params![
        scope.site.as_str(),
        crate::reporting::host_list(&scope.hosts),
        range.from.0,
        range.to.0,
        watermark.0,
        serde_json::to_string(&tokens)?,
        (limit + 1) as i64
    ])?;

    // Resolve column names once, outside the loop over up to 250,000 matches.
    let columns = events.as_ref().context("missing funnel result columns")?;
    let matched = columns.column_index("matched")?;
    let host = columns.column_index("host")?;
    let session_id = columns.column_index("session_id")?;
    let token_id = columns.column_index("token")?;
    let mut progress = vec![0; definitions.len()];
    let mut previous = None;
    while let Some(row) = events.next()? {
        if row.get::<_, i64>(matched)? > limit as i64 {
            return Ok(None);
        }
        let session = (row.get::<_, String>(host)?, row.get::<_, u64>(session_id)?);
        if previous.as_ref() != Some(&session) {
            progress.fill(0);
            previous = Some(session);
        }
        let token: i64 = row.get(token_id)?;
        for ((result, next), program) in results.iter_mut().zip(&mut progress).zip(&programs) {
            if program.get(*next) == Some(&token) {
                result.reached[*next] += 1;
                *next += 1;
            }
        }
    }
    Ok(Some(results))
}

fn normalize(definitions: &[Funnel]) -> Result<Vec<ResultRow>> {
    // Older manifests can contain unencoded paths. Normalize the report copy
    // before assigning tokens, so equivalent steps join to each event once.
    let mut results = Vec::with_capacity(definitions.len());
    for mut definition in definitions.iter().cloned() {
        definition.normalize_pages().map_err(anyhow::Error::msg)?;
        results.push(ResultRow {
            reached: vec![0; definition.steps.len()],
            definition,
        });
    }

    Ok(results)
}

fn compile_steps(results: &[ResultRow]) -> (Vec<&Step>, Vec<Vec<i64>>) {
    let mut tokens = Vec::new();
    let mut ids = HashMap::new();
    let mut programs = Vec::with_capacity(results.len());
    for result in results {
        let funnel = &result.definition;
        let mut program = Vec::with_capacity(funnel.steps.len());
        for step in &funnel.steps {
            let key = match step {
                Step::Page(path) => (true, path.as_str()),
                Step::Event(name) => (false, name.as_str()),
            };
            let id = ids.entry(key).or_insert_with(|| {
                tokens.push(step);
                (tokens.len() - 1) as i64
            });
            program.push(*id);
        }
        programs.push(program);
    }

    (tokens, programs)
}

fn matches_sql(paths: ReportPaths) -> String {
    // Read only funnel columns. Reuse page paths already fetched for breakdowns.
    let (archive_path, path_join, page_path) = match paths {
        ReportPaths::All | ReportPaths::Shortlist => ("path", "", "path"),
        ReportPaths::Prefetched => (
            "NULL::VARCHAR",
            "LEFT JOIN report_ranked_event_paths USING (seq)",
            "session_path",
        ),
    };
    let sql = format!(
        include_str!("matches.sql"),
        archive_path = archive_path,
        path_join = path_join,
        page_path = page_path
    );

    metric_sql(&sql)
}
