use super::query::count_with_limit;
use super::*;
use crate::{
    model::Sequence,
    reporting::{SiteScope, sql::ReportPaths},
};
use crate::{model::SiteId, reporting::ReportQuery};
use anyhow::Result;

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
      CREATE TABLE archive.events(seq BIGINT, site VARCHAR, host VARCHAR, path VARCHAR, name VARCHAR, received_second BIGINT, session_id UBIGINT);
      CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);
      INSERT INTO archive.events VALUES
      (1,'one','one.test','/pricing','pageview',10,1),
      (2,'one','one.test','/pricing','signup',10,1),
      (3,'one','one.test','/pricing','signup',10,2),
      (4,'one','one.test','/pricing','pageview',10,2),
      (5,'one','one.test','/pricing','pageview',10,NULL),
      (6,'one','two.test','/pricing','pageview',10,1),
      (7,'one','one.test','/pricing','pageview',5,3),
      (8,'other','one.test','/pricing','pageview',10,4),
      (9,'one','one.test','/pricing','click',10,5),
      (12,'one','one.test','/pricing','pageview',10,6);
      ALTER TABLE archive.events ADD COLUMN received_day DATE DEFAULT DATE '1970-01-01';
      INSERT INTO report_tail VALUES
      (10,'one.test','/else','click','{"session_id":1}'),
      (11,'one.test','/else','signup','{"session_id":1}'),
      (13,'one.test','/else','signup','{"session_id":1}'),
      (14,'one.test','/else','signup','{"session_id":3}'),
      (15,'one.test','/pricing','pageview','{"session_id":7}'),
      (16,'one.test','/else','signup','{"session_id":7}');
    "#)?;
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
        "CREATE TEMP TABLE report_ranked_event_paths AS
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
               i AS received_second, DATE '1970-01-01' + (i // 86400)::INTEGER AS received_day, (i // 2)::UBIGINT AS session_id
        FROM range(0, 250002) r(i);
        CREATE TEMP TABLE report_tail(seq BIGINT, host VARCHAR, path VARCHAR, name VARCHAR, details VARCHAR);
    "#)?;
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
    let range = serde_json::from_str::<ReportQuery>(r#"{"from":"1970-01-01","to":"1970-01-04"}"#)?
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
