//! Restore sequence numbers, retry IDs and live counts before opening admission.
use super::{accepted_sequence, open, retries::seed_retry_index};
use crate::{
    config::REALTIME_WINDOW_SECONDS,
    model::{EventName, Sequence, UnixSecond},
};
use anyhow::Result;
use rusqlite::{Connection, Transaction, params};
use std::path::Path;

pub(super) const PENDING_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS pending (
        seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id BLOB NOT NULL,
        site TEXT NOT NULL, host TEXT NOT NULL, name TEXT NOT NULL,
        path TEXT NOT NULL, received_second INTEGER NOT NULL, details TEXT
    ) STRICT;";

pub(super) fn ensure_pending_index(db: &Connection) -> rusqlite::Result<()> {
    // seq aliases SQLite's rowid, so each site's index entries are ordered by seq.
    // The writer must still be able to drain a full spool using the original scan.
    match db.execute_batch("CREATE INDEX IF NOT EXISTS pending_site ON pending(site)") {
        Err(error) if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) => {
            eprintln!("no space for pending_site index; retrying on next startup");
            Ok(())
        }
        result => result,
    }
}

pub(crate) fn initialize(
    path: &Path,
    archived: Sequence,
    archive: &duckdb::Connection,
) -> Result<Connection> {
    let mut db = open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    let has_retry_index: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'retry_ids')",
        [],
        |row| row.get(0),
    )?;
    db.execute_batch(PENDING_SCHEMA)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS live_counts (
            site TEXT NOT NULL, host TEXT NOT NULL, received_second INTEGER NOT NULL,
            events INTEGER NOT NULL, pageviews INTEGER NOT NULL,
            PRIMARY KEY (site, host, received_second)
        ) STRICT, WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS live_expiry ON live_counts(received_second);
        CREATE TABLE IF NOT EXISTS active_sessions (
            visitor_id BLOB PRIMARY KEY, session_id BLOB NOT NULL,
            last_seen INTEGER NOT NULL, acquisition TEXT NOT NULL
        ) STRICT, WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS session_expiry ON active_sessions(last_seen);",
    )?;
    // A replacement cache must allocate sequences beyond the restored archive.
    let needs_retry_seed = !has_retry_index || accepted_sequence(&db)?.0 < archived.0;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS retry_ids (
            site TEXT NOT NULL, event_id BLOB NOT NULL, fingerprint BLOB NOT NULL,
            received_second INTEGER NOT NULL, seq INTEGER NOT NULL,
            PRIMARY KEY (site, event_id)
        ) STRICT, WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS retry_expiry ON retry_ids(received_second);
        DROP TABLE IF EXISTS accepted_ids;",
    )?;
    if needs_retry_seed {
        let now = UnixSecond::now().0;
        seed_retry_index(&tx, archive, archived, now)?;
        seed_live_counts(&tx, archive, archived, now)?;
    }
    tx.execute("INSERT INTO sqlite_sequence(name,seq) SELECT 'pending', ?1 WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='pending')", [archived.0])?;
    tx.execute(
        "UPDATE sqlite_sequence SET seq=max(seq, ?1) WHERE name='pending'",
        [archived.0],
    )?;
    tx.commit()?;
    // Allow at most 2 GiB of SQLite pages. Reserve the rest for catalog and spill.
    let page_size: i64 = db.pragma_query_value(None, "page_size", |r| r.get(0))?;
    db.pragma_update(None, "max_page_count", (2_i64 << 30) / page_size)?;
    ensure_pending_index(&db)?;
    Ok(db)
}

pub(super) fn seed_live_counts(
    local: &Transaction<'_>,
    archive: &duckdb::Connection,
    archived: Sequence,
    now: i64,
) -> Result<()> {
    let cutoff = now - REALTIME_WINDOW_SECONDS;
    local.execute("DELETE FROM live_counts", [])?;
    let mut history = archive.prepare(
        "SELECT site, host, received_second, count(*), count_if(name = $4)
         FROM archive.events WHERE received_second > $1 AND received_second <= $2 AND seq <= $3
         GROUP BY site, host, received_second",
    )?;
    {
        let mut rows = history.query(duckdb::params![
            cutoff,
            now,
            archived.0,
            EventName::PAGEVIEW
        ])?;
        let mut insert = local.prepare("INSERT INTO live_counts VALUES (?1,?2,?3,?4,?5)")?;
        while let Some(row) = rows.next()? {
            insert.execute(params![
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?
            ])?;
        }
    }
    local.execute(
        "INSERT INTO live_counts
         SELECT site, host, received_second, count(*), sum(name = ?4)
         FROM pending WHERE received_second > ?1 AND received_second <= ?2 AND seq > ?3
         GROUP BY site, host, received_second
         ON CONFLICT(site,host,received_second) DO UPDATE SET
            events = events + excluded.events, pageviews = pageviews + excluded.pageviews",
        params![cutoff, now, archived.0, EventName::PAGEVIEW],
    )?;
    Ok(())
}
