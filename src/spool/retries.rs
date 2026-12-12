//! Retry identity, restoration and expiry.
use crate::model::Sequence;
use anyhow::Result;
use rusqlite::{Connection, Transaction, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(super) const RETRY_WINDOW_SECONDS: i64 = 15 * 60;

pub(super) fn fingerprint(host: &str, name: &str, path: &str) -> [u8; 32] {
    let mut sha = Sha256::new();
    for field in [host, name, path] {
        sha.update(field.len().to_le_bytes());
        sha.update(field.as_bytes());
    }
    sha.finalize().into()
}

pub(super) fn seed_retry_index(
    local: &Transaction<'_>,
    archive: &duckdb::Connection,
    archived: Sequence,
    now: i64,
) -> Result<()> {
    let mut insert = local.prepare(
        "INSERT INTO retry_ids VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(site, event_id) DO UPDATE SET
             fingerprint=excluded.fingerprint, received_second=excluded.received_second, seq=excluded.seq
         WHERE excluded.seq > retry_ids.seq",
    )?;
    let mut history = archive.prepare(
        "SELECT site, event_id::VARCHAR, host, name, path, received_second, seq FROM archive.events
         WHERE received_second > ? AND seq <= ?",
    )?;
    let mut rows = history.query(duckdb::params![now - RETRY_WINDOW_SECONDS, archived.0])?;
    while let Some(row) = rows.next()? {
        let id = Uuid::parse_str(&row.get::<_, String>(1)?)?;
        let hash = fingerprint(
            &row.get::<_, String>(2)?,
            &row.get::<_, String>(3)?,
            &row.get::<_, String>(4)?,
        );
        insert.execute(params![
            row.get::<_, String>(0)?,
            id.as_bytes().as_slice(),
            hash.as_slice(),
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?
        ])?;
    }
    let mut pending = local
        .prepare("SELECT site, event_id, host, name, path, received_second, seq FROM pending")?;
    let mut rows = pending.query([])?;
    while let Some(row) = rows.next()? {
        let hash = fingerprint(
            &row.get::<_, String>(2)?,
            &row.get::<_, String>(3)?,
            &row.get::<_, String>(4)?,
        );
        insert.execute(params![
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            hash.as_slice(),
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?
        ])?;
    }
    Ok(())
}

pub(super) fn prune_retry_index(db: &Connection, now: i64) -> rusqlite::Result<()> {
    // Keep retries for pending events until their durable archive copy exists.
    db.execute(
        "DELETE FROM retry_ids WHERE received_second <= ?1
         AND seq < coalesce((SELECT min(seq) FROM pending), 9223372036854775807)",
        [now - RETRY_WINDOW_SECONDS],
    )?;
    Ok(())
}
