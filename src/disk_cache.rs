//! Reuse validated remote blocks across report connections. DuckDB owns eviction
//! and charges disk blocks to the same bounded temp directory as query spills.
use anyhow::Result;

pub(crate) fn configure(db: &duckdb::Connection) -> Result<()> {
    db.execute_batch(
        "SET enable_external_file_cache = true;
         SET validate_external_file_cache = 'VALIDATE_ALL';
         SET external_file_cache_spill = true;
         SET GLOBAL parquet_metadata_cache = true;",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_connections_share_validated_disk_cache() -> anyhow::Result<()> {
        let db = duckdb::Connection::open_in_memory()?;
        super::configure(&db)?;
        let report = db.try_clone()?;
        let configured: bool = report.query_row(
            "SELECT current_setting('external_file_cache_spill')
                AND current_setting('enable_external_file_cache')
                AND current_setting('parquet_metadata_cache')
                AND current_setting('validate_external_file_cache') = 'VALIDATE_ALL'",
            [],
            |row| row.get(0),
        )?;
        assert!(configured);
        Ok(())
    }
}
