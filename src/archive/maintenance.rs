//! Bounded compaction, daily retention and checkpoint-safe file cleanup.
use super::{retention, watermark};
use crate::{
    catalog_checkpoint::CatalogCheckpoint,
    config::{ArchiveTuning, UTC_DAY_SECONDS},
};
use anyhow::{Context, Result};
use duckdb::{Connection, params};
use std::{
    sync::RwLock,
    time::{Duration, Instant},
};

// Keep retention and file maintenance aligned when adding a summary.
const HOURLY_TABLES: &[(&str, &str)] = &[
    ("visitor_sketches", "hour_start"),
    ("recent_hourly_counts", "hour_start"),
    ("recent_hourly_breakdowns", "bucket"),
    ("recent_session_pages", "bucket"),
    ("recent_session_metrics", "hour_start"),
    ("recent_hourly_visitors", "hour_start"),
    ("recent_hourly_page_prefixes", "bucket"),
    ("recent_hourly_prefix_shortlist", "bucket"),
];

fn archive_tables() -> impl Iterator<Item = &'static str> {
    std::iter::once("events").chain(HOURLY_TABLES.iter().map(|&(table, _)| table))
}

pub(super) fn compaction_delay(interval: Duration, catching_up: bool) -> Duration {
    if catching_up {
        (interval / 4).max(Duration::from_secs(1))
    } else {
        interval
    }
}

// A saturated pass may leave more small files. Shorten the next delay while
// still returning control to ingestion and shutdown between bounded passes.
pub(super) fn compact(lake: &Connection, tuning: ArchiveTuning) -> Result<bool> {
    let started = Instant::now();
    let ArchiveTuning {
        target_mib,
        max_files,
        ..
    } = tuning;
    lake.execute_batch(&format!(
        "SET ducklake_target_file_size = '{target_mib} MiB'"
    ))?;
    let mut saturated = false;
    let result = archive_tables().try_for_each(|table| {
        let (processed, created): (i64, i64) = lake
            .query_row(
                &format!(
                    "SELECT coalesce(sum(files_processed), 0)::BIGINT,
                        coalesce(sum(files_created), 0)::BIGINT
                 FROM ducklake_merge_adjacent_files('archive', '{table}',
                     max_compacted_files => {max_files})"
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .with_context(|| format!("compact archived {table} files"))?;
        saturated |= processed >= i64::from(max_files);
        if processed > 0 {
            println!(
                "compacted {processed} {table} files into {created} in {:.2}s",
                started.elapsed().as_secs_f64()
            );
        }
        Ok::<_, anyhow::Error>(())
    });
    let reset = lake.execute_batch("RESET ducklake_target_file_size");
    result?;
    reset?;
    Ok(saturated)
}

pub(super) fn retain_day(
    lake: &mut Connection,
    rollup_before: Option<i64>,
    discard_before: Option<i64>,
    commit_lock: &RwLock<()>,
) -> Result<bool> {
    let Some(raw_cutoff) = rollup_before.max(discard_before) else {
        return Ok(false);
    };
    let oldest: Option<i64> = lake.query_row(
        "SELECT min(oldest) FROM (
             SELECT min(received_second) AS oldest FROM archive.events WHERE received_second < $1
             UNION ALL
             SELECT min(day) FROM archive.daily_counts WHERE day < $2
             UNION ALL
             SELECT min(day) FROM archive.daily_visits WHERE day < $2
         )",
        params![raw_cutoff, discard_before],
        |row| row.get(0),
    )?;
    let Some(oldest) = oldest else {
        return Ok(false);
    };
    let day = oldest.div_euclid(UTC_DAY_SECONDS) * UTC_DAY_SECONDS;
    let end = day + UTC_DAY_SECONDS;
    let tx = lake.transaction()?;
    let previous = retention(&tx)?;
    let discard = discard_before.is_some_and(|cutoff| day < cutoff);
    let rolled_up_before = if discard {
        tx.execute("DELETE FROM archive.daily_counts WHERE day = ?", [day])?;
        tx.execute("DELETE FROM archive.daily_visits WHERE day = ?", [day])?;
        previous.before
    } else {
        tx.execute(
            &crate::reporting::sql::summary_counts(
                include_str!("sql/retention/retention_events.sql"),
                include_str!("sql/retention/retention_counts.sql"),
            ),
            params![day, end],
        )
        .context("write daily archive counts")?;
        tx.execute(
            "INSERT INTO archive.daily_visits
             SELECT $1, site, host, count(*),
                    count(DISTINCT visitor_id), count(DISTINCT session_id)
             FROM archive.events
             WHERE received_second >= $1 AND received_second < $2
             GROUP BY site, host",
            params![day, end],
        )
        .context("write daily visitor and session counts")?;
        previous.before.max(end)
    };
    let purged = tx
        .execute(
            "DELETE FROM archive.events WHERE received_second >= ? AND received_second < ?",
            [day, end],
        )
        .context("delete rolled-up archive events")?;
    for (table, time) in HOURLY_TABLES {
        tx.execute(
            &format!("DELETE FROM archive.{table} WHERE {time} >= ? AND {time} < ?"),
            [day, end],
        )
        .with_context(|| format!("delete hourly summaries from {table}"))?;
    }
    tx.execute("DELETE FROM archive.retention_state", [])?;
    tx.execute(
        "INSERT INTO archive.retention_state VALUES (?, ?)",
        [rolled_up_before, previous.revision + 1],
    )?;
    {
        // A report must pin both its SQLite and DuckLake snapshots on the
        // same side of this commit. Rollups no longer have individual seqs.
        let _commit = commit_lock
            .write()
            .map_err(|_| anyhow::anyhow!("retention lock poisoned"))?;
        tx.commit().context("commit archive retention")?;
    }
    if discard {
        println!("discarded {purged} archived raw events and daily summaries for UTC day {day}");
    } else {
        println!("rolled up {purged} archived events for UTC day {day}");
    }
    Ok(true)
}

pub(super) fn clean_retention_files(
    lake: &Connection,
    checkpoint: Option<&mut CatalogCheckpoint>,
) -> Result<()> {
    for table in archive_tables().chain(["daily_counts", "daily_visits"]) {
        lake.execute_batch(&format!(
            "CALL ducklake_rewrite_data_files('archive', '{table}',
                delete_threshold => 0, max_compacted_files => 4);"
        ))
        .with_context(|| format!("rewrite deleted rows in {table}"))?;
    }
    lake.execute_batch(
        "CALL ducklake_expire_snapshots('archive', older_than => now() - INTERVAL '7 days');",
    )
    .context("expire DuckLake snapshots")?;
    if let Some(checkpoint) = checkpoint {
        // The checkpoint must stop referencing obsolete files before they can be deleted.
        checkpoint.sync_before_cleanup(lake, watermark(lake)?)?;
    }
    lake.execute_batch(
        "CALL ducklake_cleanup_old_files('archive', older_than => now() - INTERVAL '2 days');",
    )
    .context("reclaim expired DuckLake files")?;
    println!("completed DuckLake file cleanup");
    Ok(())
}
