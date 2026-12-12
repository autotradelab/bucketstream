//! Sparse HyperLogLog, p=12. Persist only nonempty registers. The hash must be
//! stable across DuckDB upgrades and include the host just like exact counts.
use anyhow::Result;
use duckdb::Connection;

// Low 12 bits select the register. A sentinel at bit 52 caps the rank at 53.
// xor(n, n-1) has one more set bit than the number of trailing zeroes in n.
const REGISTERS: &str = "
    SELECT *, (digest & 4095)::USMALLINT AS slot,
           ((digest >> 12) | 4503599627370496::UBIGINT) AS bits,
           bit_count(xor(bits, bits - 1))::UTINYINT AS rank
    FROM (SELECT *, md5_number_lower(host || visitor::VARCHAR) AS digest
          FROM identities WHERE visitor IS NOT NULL)";

pub(crate) fn write(lake: &Connection, last: i64) -> Result<()> {
    lake.execute(
        &format!(
            "INSERT INTO archive.visitor_sketches
            WITH identities AS (
                SELECT received_second // 3600 * 3600 AS hour_start, site, host,
                       visitor_id AS visitor FROM batch
            )
            SELECT hour_start, site, host, $1, slot, max(rank)
            FROM ({REGISTERS}) GROUP BY hour_start, site, host, slot"
        ),
        [last],
    )?;
    Ok(())
}

pub(crate) fn prepare(
    lake: &Connection,
    site: &str,
    hosts: &duckdb::types::Value,
    watermark: i64,
    from: i64,
    to: i64,
) -> Result<()> {
    // Merge both across hours and across the archive/SQLite boundary before
    // estimating. Linear counting corrects small sets with many empty slots.
    lake.execute(
        &format!(
            "CREATE OR REPLACE TEMP TABLE report_estimates AS
            WITH identities AS (SELECT day, host, visitor FROM report_visits),
            fragments AS (
                SELECT day, slot, rank FROM ({REGISTERS})
                UNION ALL
                SELECT hour_start // 86400 * 86400, slot, rank
                FROM archive.visitor_sketches
                WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
                  AND batch_end <= $3 AND hour_start >= $4 AND hour_start < $5
            ), merged AS (
                SELECT day, slot, max(rank) AS rank FROM fragments
                GROUP BY GROUPING SETS ((day, slot), (slot))
            ), estimates AS (
                SELECT day, 4096 - count(*) AS empty_slots,
                       (0.7213 / (1 + 1.079 / 4096)) * 4096 * 4096
                         / (empty_slots + sum(pow(2, -rank::INTEGER))) AS estimate
                FROM merged GROUP BY day
            )
            SELECT day, CASE WHEN empty_slots > 0 AND estimate <= 10240
                        THEN 4096 * ln(4096.0 / empty_slots)
                        ELSE estimate END::BIGINT AS visitors
            FROM estimates"
        ),
        duckdb::params![site, hosts, watermark, from, to],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_respects_host_time_watermark_and_repeated_visitors() -> Result<()> {
        let lake = Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        lake.execute_batch(
            &include_str!("archive/sql/schema/recent_summary_schema.sql")
                .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        lake.execute_batch(
            "CREATE TABLE batch AS
            SELECT 'one' AS site, 'a' AS host, 3600 AS received_second,
                   md5(i::VARCHAR)::UUID AS visitor_id
            FROM range(20000) r(i);
            CREATE TEMP TABLE report_visits AS
            SELECT 86400 AS day, 'a' AS host, md5('0')::UUID AS visitor
            UNION ALL SELECT 86400, 'b', md5('0')::UUID;",
        )?;
        write(&lake, 20000)?;
        lake.execute_batch("UPDATE batch SET received_second = 7200")?;
        write(&lake, 40000)?;
        let total = |watermark, from, names: &[&str]| -> Result<i64> {
            let hosts = &duckdb::types::Value::List(
                names
                    .iter()
                    .map(|name| duckdb::types::Value::Text(name.to_string()))
                    .collect(),
            );
            prepare(&lake, "one", hosts, watermark, from, 10800)?;
            Ok(lake.query_row(
                "SELECT visitors FROM report_estimates WHERE day IS NULL",
                [],
                |r| r.get(0),
            )?)
        };
        let merged = total(40000, 0, &["a", "b"])?;
        assert!((19000..21000).contains(&merged), "{merged}");
        assert_eq!(total(20000, 0, &["a", "b"])?, merged);
        assert_eq!(total(19999, 0, &["a", "b"])?, 2);
        assert_eq!(total(40000, 10800, &["a", "b"])?, 2);
        assert_eq!(total(40000, 0, &["b"])?, 2);
        Ok(())
    }
}
