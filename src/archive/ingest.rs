//! Commit each batch, its summaries and the watermark atomically before reclaiming SQLite rows.
use super::watermark;
use crate::{
    catalog_checkpoint::CatalogCheckpoint,
    model::{Sequence, UnixSecond},
    reporting::metric_sql,
    spool,
};
use anyhow::{Result, ensure};
use duckdb::{Connection, params};

pub(super) fn drain_pending(
    local: &rusqlite::Connection,
    lake: &mut Connection,
    checkpoint: &mut Option<CatalogCheckpoint>,
    batch_size: u32,
) -> Result<()> {
    // Finish publishing a previously committed batch before discarding its retry copy.
    let archived = watermark(lake)?;
    if let Some(checkpoint) = checkpoint.as_mut() {
        checkpoint.sync(lake, archived)?;
    }
    spool::reclaim(local, archived)?;
    // Only chase rows visible at the beginning of this pass. Otherwise a
    // perpetually full spool can starve retention and compaction. The final
    // pass runs after the SQLite writer has stopped, so it drains everything.
    let through = spool::accepted_sequence(local)?;
    let mut cursor = archived;
    while cursor < through {
        let events = spool::batch(local, i64::from(batch_size), through)?;
        let Some(&(last, _)) = events.last() else {
            break;
        };
        crate::metrics::operation("archive_flush", || {
            flush_batch(local, lake, &events, last, checkpoint.as_mut())
        })?;
        cursor = last;
    }
    Ok(())
}

pub(super) fn flush_batch(
    local: &rusqlite::Connection,
    lake: &mut Connection,
    events: &[(Sequence, crate::model::Event)],
    last: Sequence,
    checkpoint: Option<&mut CatalogCheckpoint>,
) -> Result<()> {
    stage_events(lake, events)?;
    let tx = lake.transaction()?;
    // Decode the SQLite payload once for the archive and all projections.
    tx.execute_batch(include_str!("sql/ingest/archive_events.sql"))?;
    let count = tx.execute("INSERT INTO archive.events BY NAME SELECT * FROM batch", [])?;
    ensure!(
        count == events.len(),
        "archive wrote {count} of {} events",
        events.len()
    );

    write_hourly_summaries(&tx, last)?;
    tx.execute("INSERT INTO archive.ingest_commits VALUES (?)", [last.0])?;
    tx.commit()?;

    if let Some(checkpoint) = checkpoint {
        checkpoint.sync(lake, last)?;
    }
    if let Some(metrics) = crate::metrics::get() {
        metrics.archived_events.inc_by(count as u64);
        metrics.archive_last_success.set(UnixSecond::now().0);
    }
    spool::reclaim(local, last)?;
    println!("archived {count} events through sequence {}", last.0);
    Ok(())
}

fn stage_events(lake: &Connection, events: &[(Sequence, crate::model::Event)]) -> Result<()> {
    lake.execute("DELETE FROM stage", [])?;
    let mut appender = lake.appender("stage")?;
    for (seq, event) in events {
        appender.append_row(params![
            seq.0,
            event.id.0.to_string(),
            event.site.as_str(),
            event.host.as_str(),
            event.name.as_str(),
            event.path,
            event.received.0,
            event.details
        ])?;
    }
    appender.flush()?;

    Ok(())
}

fn write_hourly_summaries(tx: &duckdb::Transaction<'_>, last: Sequence) -> Result<()> {
    tx.execute(
        "INSERT INTO archive.recent_hourly_state
         SELECT min(seq) FROM stage HAVING NOT EXISTS (SELECT 1 FROM archive.recent_hourly_state)",
        [],
    )?;
    tx.execute(
        &metric_sql(include_str!("sql/summaries/recent_summary.sql")),
        [last.0],
    )?;
    tx.execute(
        &crate::reporting::sql::summary_counts(
            include_str!("sql/summaries/recent_breakdown_events.sql"),
            include_str!("sql/summaries/recent_breakdown_counts.sql"),
        ),
        [last.0],
    )?;
    tx.execute(
        &metric_sql(include_str!("sql/summaries/recent_session_metrics.sql")),
        [last.0],
    )?;
    tx.execute(
        include_str!("sql/summaries/recent_hourly_visitors.sql"),
        [last.0],
    )?;
    crate::sketch::write(tx, last.0)?;
    tx.execute(
        &metric_sql(include_str!("sql/summaries/recent_session_pages.sql")),
        [last.0],
    )?;
    tx.execute_batch(
        "CREATE OR REPLACE TEMP VIEW page_prefix_events AS
         SELECT seq, site, host, received_second // 3600 * 3600 AS bucket, path, name,
                visitor_id AS visitor, session_id
         FROM batch;",
    )?;
    tx.execute(
        &metric_sql(concat!(
            "CREATE TEMP TABLE page_prefix_batch AS ",
            include_str!("sql/summaries/recent_page_prefixes.sql")
        )),
        [last.0],
    )?;
    tx.execute_batch(include_str!("sql/summaries/store_page_prefixes.sql"))?;
    tx.execute_batch(include_str!("sql/summaries/recent_prefix_shortlist.sql"))?;
    tx.execute_batch(
        "DROP TABLE page_prefix_batch; DROP VIEW page_prefix_events; DROP TABLE batch;",
    )?;
    Ok(())
}
