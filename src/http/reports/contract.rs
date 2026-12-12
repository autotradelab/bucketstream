//! Test-only index of response types. Each endpoint returns its own schema.
use schemars::{JsonSchema, generate::SchemaSettings};

#[derive(JsonSchema)]
#[allow(dead_code)]
struct Reports {
    dashboard: crate::reporting::service::Dashboard,
    overview: super::response::Overview<'static>,
    realtime: super::realtime::Realtime,
    sites: Vec<crate::model::Site>,
    dimensions: Vec<crate::breakdowns::Dimension>,
}

#[test]
fn report_contract() {
    let schema = SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<Reports>();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/reports.schema.json");
    let expected = format!("{}\n", serde_json::to_string_pretty(&schema).unwrap());
    if std::env::var_os("UPDATE_REPORT_SCHEMA").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    assert!(
        std::fs::read_to_string(path).is_ok_and(|actual| actual == expected),
        "Run UPDATE_REPORT_SCHEMA=1 cargo test report_contract and regenerate the web validators"
    );
}
