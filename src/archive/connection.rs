//! Configure the shared DuckDB instance and initialize the DuckLake catalog.
use crate::config::{ArchiveConfig, ArchiveTuning, DUCKDB_EXTENSIONS_DIR, DUCKLAKE_CATALOG_FILE};
use anyhow::{Context, Result, ensure};
use duckdb::Connection;

pub fn connect(data_dir: &std::path::Path, config: &ArchiveConfig) -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    let extension_dir = data_dir.join(DUCKDB_EXTENSIONS_DIR);
    std::fs::create_dir_all(&extension_dir)?;
    let extension_dir = sql_string(
        extension_dir
            .to_str()
            .context("extension path must be UTF-8")?,
    );
    let catalog_path = data_dir.join(DUCKLAKE_CATALOG_FILE);
    let catalog_path = sql_string(&format!(
        "ducklake:{}",
        catalog_path
            .to_str()
            .context("catalog path must be UTF-8")?
    ));
    let data_path = sql_string(config.data_path.as_str());
    let endpoint =
        sql_string(&config.endpoint[url::Position::BeforeHost..url::Position::AfterPort]);
    let ssl = config.endpoint.scheme() == "https";
    let url_style = sql_string(config.url_style);
    // Report and archive connections share this DuckDB instance. Leave room for
    // allocations outside its buffer manager and for the rest of the process.
    let spill_dir = data_dir.join("duckdb-temp");
    let spill_dir = sql_string(spill_dir.to_str().context("spill path must be UTF-8")?);
    let ArchiveTuning {
        threads,
        memory_mib,
        ..
    } = config.tuning;
    crate::disk_cache::configure(&db)?;
    db.execute_batch(&format!(
        "SET memory_limit = '{memory_mib} MiB';
         SET threads = {threads};
         SET temp_directory = {spill_dir};
         SET max_temp_directory_size = '4 GiB';
         SET extension_directory = {extension_dir};
         INSTALL httpfs;
         LOAD httpfs;
         INSTALL aws;
         LOAD aws;
         INSTALL ducklake;
         LOAD ducklake;
         CREATE SECRET bucketstream_s3 (
             TYPE s3, PROVIDER credential_chain, REFRESH auto,
             ENDPOINT {endpoint}, URL_STYLE {url_style}, USE_SSL {ssl}
         );
         ATTACH {catalog_path} AS archive (DATA_PATH {data_path});"
    ))
    .context("attach DuckLake archive")?;
    initialize_archive(&mut db)?;
    Ok(db)
}

pub(super) fn initialize_archive(db: &mut Connection) -> Result<()> {
    initialize_events(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS archive.ingest_commits (
             last_seq BIGINT NOT NULL
         ) WITH (data_inlining_row_limit = 10);
         CREATE TABLE stage (
             seq BIGINT, event_id VARCHAR, site VARCHAR, host VARCHAR, name VARCHAR,
             path VARCHAR, received_second BIGINT, details VARCHAR
         );",
    )
    .context("initialize the DuckLake archive")?;
    db.execute_batch(include_str!("sql/schema/retention_schema.sql"))
        .context("initialize archive retention tables")?;
    db.execute_batch(include_str!("sql/schema/recent_summary_schema.sql"))
        .context("initialize hourly archive summaries")?;
    db.execute_batch(include_str!("sql/schema/recent_breakdown_schema.sql"))
        .context("initialize recent breakdown summaries")?;
    let compression_configured: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM archive.options()
         WHERE option_name = 'parquet_compression' AND
               (scope = 'GLOBAL' OR scope_entry IN ('main', 'main.recent_session_metrics')))",
        [],
        |row| row.get(0),
    )?;
    if !compression_configured {
        db.execute_batch(
            "CALL archive.set_option('parquet_compression', 'zstd', table_name => 'recent_session_metrics');",
        )
        .context("configure session-summary compression")?;
    }
    db.execute_batch(include_str!("sql/schema/recent_page_prefix_schema.sql"))
        .context("initialize hourly page prefixes")?;
    db.execute_batch(include_str!(
        "sql/schema/recent_prefix_shortlist_schema.sql"
    ))
    .context("initialize hourly page prefix shortlist")?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn create_test_events(db: &Connection) -> Result<()> {
    // In-memory fixtures use the production columns without DuckLake options.
    let (schema, _) = include_str!("sql/schema/events.sql")
        .split_once(" WITH (")
        .unwrap();
    db.execute_batch(schema)?;
    Ok(())
}

pub(super) fn initialize_events(db: &mut Connection) -> Result<()> {
    // The partition key identifies this format. Never mutate an incompatible archive.
    let (exists, current): (bool, bool) = db.query_row(
        "SELECT count(*) > 0, count(*) FILTER (WHERE column_name = 'received_day' AND data_type = 'DATE') > 0
         FROM information_schema.columns
         WHERE table_catalog = 'archive' AND table_schema = 'main' AND table_name = 'events'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if exists {
        ensure!(
            current,
            "incompatible archive format, use a fresh data directory and S3 prefix"
        );
        return Ok(());
    }
    let tx = db.transaction()?;
    tx.execute_batch(include_str!("sql/schema/events.sql"))
        .context("initialize partitioned archive events")?;
    tx.commit()?;
    Ok(())
}

pub(super) fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
