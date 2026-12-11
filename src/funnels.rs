//! Ordered, same-host session funnels evaluated over one consistent report snapshot.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::model::{EventName, Sequence};
use crate::reporting::sql::ReportPaths;
use crate::reporting::{Range, SiteScope, metric_sql};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum Step {
    Page(String),
    Event(EventName),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Funnel {
    pub name: EventName,
    pub steps: Vec<Step>,
}

impl Funnel {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(2..=8).contains(&self.steps.len()) {
            return Err("Choose between two and eight funnel steps");
        }
        for step in &self.steps {
            match step {
                Step::Page(path) if path.len() > crate::config::MAX_PAGE_PATH_BYTES => {
                    return Err("Page path exceeds the collector's 2048-byte limit");
                }
                Step::Page(path)
                    if !path.starts_with('/')
                        || path.contains(['?', '#'])
                        || path.chars().any(|c| c.is_control() || c.is_whitespace()) =>
                {
                    return Err(
                        "Use an exact page path starting with / and without a query or fragment",
                    );
                }
                Step::Event(name) if name.as_str() == EventName::PAGEVIEW => {
                    return Err("Use a page step to match a pageview");
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn prepare_for_save(&mut self) -> Result<(), &'static str> {
        self.validate()?; // Reject queries and fragments before URL parsing strips them.
        self.normalize_pages()?;
        self.validate() // Percent encoding can push a valid input over the byte limit.
    }

    // Use the same HTTP URL parser as the collector. Appending to a fixed
    // origin keeps a leading double slash part of the path.
    fn normalize_pages(&mut self) -> Result<(), &'static str> {
        for step in &mut self.steps {
            if let Step::Page(path) = step {
                let url = url::Url::parse(&format!("https://example.invalid{path}"))
                    .map_err(|_| "Invalid page path")?;
                *path = url.path().to_owned();
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct ResultRow {
    #[serde(flatten)]
    definition: Funnel,
    reached: Vec<u64>,
}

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

fn count_with_limit(
    lake: &duckdb::Connection,
    scope: &SiteScope,
    range: Range,
    watermark: Sequence,
    definitions: &[Funnel],
    limit: usize,
    paths: ReportPaths,
) -> Result<Option<Vec<ResultRow>>> {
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
    let mut tokens = Vec::new();
    let mut ids = HashMap::new();
    let mut programs = Vec::with_capacity(definitions.len());
    for result in &results {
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
    let source = match paths {
        ReportPaths::All | ReportPaths::Shortlist => "events",
        ReportPaths::Prefetched => {
            "(SELECT e.* EXCLUDE (path), p.session_path AS path
            FROM events e LEFT JOIN report_ranked_event_paths p USING (seq))"
        }
    };
    let sql = paths.events("")
        + &format!(
            include_str!("sql/reports/funnel_matches.sql"),
            source = source
        );
    let mut statement = lake.prepare(&metric_sql(&sql))?;
    let mut events = statement.query(duckdb::params![
        scope.site.as_str(),
        serde_json::to_string(&scope.hosts)?,
        range.from.0,
        range.to.0,
        watermark.0,
        serde_json::to_string(&tokens)?,
        (limit + 1) as i64
    ])?;
    let mut progress = vec![0; definitions.len()];
    let mut previous = None;
    while let Some(row) = events.next()? {
        if row.get::<_, i64>(3)? > limit as i64 {
            return Ok(None);
        }
        let session = (row.get::<_, String>(0)?, row.get::<_, String>(1)?);
        if previous.as_ref() != Some(&session) {
            progress.fill(0);
            previous = Some(session);
        }
        let token: i64 = row.get(2)?;
        for ((result, next), program) in results.iter_mut().zip(&mut progress).zip(&programs) {
            if program.get(*next) == Some(&token) {
                result.reached[*next] += 1;
                *next += 1;
            }
        }
    }
    Ok(Some(results))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::SiteId, reporting::ReportQuery};

    #[test]
    fn page_steps_use_collector_url_paths_and_encoded_byte_limits() -> Result<()> {
        let mut funnel: Funnel = serde_json::from_str(
            r#"{"name":"Checkout","steps":[{"kind":"page","value":"/shop/../café"},{"kind":"page","value":"//shop/%2F"}]}"#,
        )?;
        funnel.prepare_for_save().unwrap();
        assert_eq!(funnel.steps[0], Step::Page("/caf%C3%A9".into()));
        assert_eq!(funnel.steps[1], Step::Page("//shop/%2F".into()));
        funnel.steps[0] = Step::Page("/shop?ref=home".into());
        assert!(funnel.prepare_for_save().is_err());
        funnel.steps[0] = Step::Page(format!("/{}", "é".repeat(350)));
        assert!(funnel.validate().is_ok());
        assert!(funnel.prepare_for_save().is_err());
        Ok(())
    }

    #[test]
    fn counts_ordered_steps_across_archive_and_tail() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(r#"
          ATTACH ':memory:' AS archive;
          CREATE TABLE archive.events(seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR, name VARCHAR, received_second BIGINT, details VARCHAR);
          CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);
          INSERT INTO archive.events VALUES
          (1,'one','one.test','/pricing','pageview',10,'{"session_id":"x"}'),
          (2,'one','one.test','/pricing','signup',10,'{"session_id":"x"}'),
          (3,'one','one.test','/pricing','signup',10,'{"session_id":"y"}'),
          (4,'one','one.test','/pricing','pageview',10,'{"session_id":"y"}'),
          (5,'one','one.test','/pricing','pageview',10,'{}'),
          (6,'one','two.test','/pricing','pageview',10,'{"session_id":"x"}'),
          (7,'one','one.test','/pricing','pageview',5,'{"session_id":"early"}'),
          (8,'other','one.test','/pricing','pageview',10,'{"session_id":"other"}'),
          (9,'one','one.test','/pricing','click',10,'{"session_id":"event-only"}'),
          (12,'one','one.test','/pricing','pageview',10,'{"session_id":"past-watermark"}');
          INSERT INTO report_tail VALUES
          (10,'one.test','/else','click','{"session_id":"x"}'),
          (11,'one.test','/else','signup','{"session_id":"x"}'),
          (13,'one.test','/else','signup','{"session_id":"x"}'),
          (14,'one.test','/else','signup','{"session_id":"early"}'),
          (15,'one.test','/pricing','pageview','{"session_id":"partial"}'),
          (16,'one.test','/else','signup','{"session_id":"partial"}');
        "#)?;
        lake.execute_batch("ALTER TABLE archive.events ADD COLUMN visitor_id UUID")?;
        lake.execute_batch(include_str!("sql/schema/event_columns.sql"))?;
        let funnel: Funnel = serde_json::from_str(
            r#"{"name":"Signup","steps":[{"kind":"page","value":"/pricing"},{"kind":"event","value":"signup"},{"kind":"event","value":"signup"}]}"#,
        )?;
        let range = serde_json::from_str::<ReportQuery>(
            r#"{"from":"1970-01-01T00:00:10Z","to":"1970-01-02"}"#,
        )?
        .range()
        .unwrap();
        let scope = SiteScope {
            site: SiteId::try_from("one".to_owned())?,
            hosts: vec![
                "one.test".to_owned().try_into()?,
                "two.test".to_owned().try_into()?,
            ],
        };
        let definitions = [funnel];
        let mut legacy = definitions[0].clone();
        legacy.steps[0] = Step::Page("/shop/../pricing".into());
        let normalized = count(
            &lake,
            &scope,
            range,
            Sequence(9),
            &[legacy, definitions[0].clone()],
            ReportPaths::All,
        )?
        .unwrap();
        for row in normalized {
            assert_eq!(row.reached, [4, 2, 1]);
        }
        let result = count(
            &lake,
            &scope,
            range,
            Sequence(9),
            &definitions,
            ReportPaths::All,
        )?
        .expect("within budget");
        assert_eq!(
            count_with_limit(
                &lake,
                &scope,
                range,
                Sequence(9),
                &definitions,
                10,
                ReportPaths::All
            )?
            .unwrap()[0]
                .reached,
            [4, 2, 1]
        );
        assert!(
            count_with_limit(
                &lake,
                &scope,
                range,
                Sequence(9),
                &definitions,
                9,
                ReportPaths::All
            )?
            .is_none()
        );
        assert_eq!(result[0].reached, [4, 2, 1]);
        lake.execute_batch(
            "CREATE TEMP VIEW report_ranked_archive_events AS SELECT * FROM archive.events;
             CREATE TEMP TABLE report_ranked_event_paths AS
             SELECT seq, path AS session_path FROM archive.events WHERE name = 'pageview'
             UNION ALL
             SELECT seq, path FROM report_tail WHERE name = 'pageview'",
        )?;
        let preloaded = count(
            &lake,
            &scope,
            range,
            Sequence(9),
            &definitions,
            ReportPaths::Prefetched,
        )?
        .expect("within budget");
        assert_eq!(preloaded[0].reached, result[0].reached);
        let shortlisted = count(
            &lake,
            &scope,
            range,
            Sequence(9),
            &definitions,
            ReportPaths::Shortlist,
        )?
        .expect("within budget");
        assert_eq!(shortlisted[0].reached, result[0].reached);
        Ok(())
    }
    #[test]
    fn production_budget_preserves_exact_results_or_reports_overflow() -> Result<()> {
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch(r#"
            ATTACH ':memory:' AS archive;
            CREATE TABLE archive.events AS
            SELECT i AS seq, 'one' AS site,
                   CASE WHEN i % 4 < 2 THEN 'a.test' ELSE 'www.a.test' END AS host,
                   '/start' AS path, CASE WHEN i % 2 = 0 THEN 'pageview' ELSE '/start' END AS name,
                   i AS received_second, json_object('session_id', (i // 2)::VARCHAR)::VARCHAR AS details
            FROM range(0, 250002) r(i);
            CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);
        "#)?;
        lake.execute_batch("ALTER TABLE archive.events ADD COLUMN visitor_id UUID")?;
        lake.execute_batch(include_str!("sql/schema/event_columns.sql"))?;
        let funnel: Funnel = serde_json::from_str(
            r#"{"name":"Path and event share a label","steps":[{"kind":"page","value":"/start"},{"kind":"event","value":"/start"}]}"#,
        )?;
        let definitions = [funnel];
        let scope = SiteScope {
            site: SiteId::try_from("one".to_owned())?,
            hosts: vec![
                "a.test".to_owned().try_into()?,
                "www.a.test".to_owned().try_into()?,
            ],
        };
        let range =
            serde_json::from_str::<ReportQuery>(r#"{"from":"1970-01-01","to":"1970-01-04"}"#)?
                .range()
                .unwrap();
        let full = count(
            &lake,
            &scope,
            range,
            Sequence(249999),
            &definitions,
            ReportPaths::All,
        )?
        .expect("exactly at limit");
        assert_eq!(full[0].reached, [125000, 125000]);
        assert!(
            count(
                &lake,
                &scope,
                range,
                Sequence(250000),
                &definitions,
                ReportPaths::All
            )?
            .is_none()
        );
        let single = SiteScope {
            hosts: vec!["a.test".to_owned().try_into()?],
            ..scope
        };
        let filtered = count(
            &lake,
            &single,
            range,
            Sequence(250001),
            &definitions,
            ReportPaths::All,
        )?
        .expect("single host fits");
        assert_eq!(filtered[0].reached, [62501, 62501]);
        Ok(())
    }
}
