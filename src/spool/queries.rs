//! Report reads and archive batch boundaries.
use crate::config::{MAX_PENDING_EVENTS, REALTIME_WINDOW_SECONDS, SQLITE_BUSY_TIMEOUT};
use crate::model::{Event, EventId, EventName, Hostname, Sequence, SiteId, UnixSecond};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::{path::Path, time::Duration};
use uuid::Uuid;

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(SQLITE_BUSY_TIMEOUT)?;
    db.pragma_update(None, "synchronous", "FULL")?;
    Ok(db)
}

pub(crate) fn has_pending_capacity(path: &Path) -> rusqlite::Result<bool> {
    below_limit(path, MAX_PENDING_EVENTS)
}

pub(crate) fn below_limit(path: &Path, limit: i64) -> rusqlite::Result<bool> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(100))?;
    Ok(pending_count(&db)? < limit)
}

pub(crate) fn pending_count(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT count(*) FROM pending", [], |row| row.get(0))
}

pub fn realtime(
    path: &Path,
    site: &SiteId,
    hosts: &[Hostname],
    now: UnixSecond,
) -> Result<Vec<(Hostname, i64, i64)>> {
    let mut db = open(path)?;
    let tx = db.transaction()?;
    let mut query = tx.prepare_cached(
        "SELECT coalesce(sum(events),0), coalesce(sum(pageviews),0) FROM live_counts
         WHERE site = ?1 AND host = ?2 AND received_second > ?3 AND received_second <= ?4",
    )?;
    let mut counts = Vec::with_capacity(hosts.len());
    for host in hosts {
        let (events, pageviews) = query.query_row(
            params![
                site.as_str(),
                host.as_str(),
                now.0 - REALTIME_WINDOW_SECONDS,
                now.0
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        counts.push((host.clone(), events, pageviews));
    }
    Ok(counts)
}

pub fn batch(db: &Connection, limit: i64, through: Sequence) -> Result<Vec<(Sequence, Event)>> {
    let mut query = db.prepare_cached(
        "SELECT seq,event_id,site,host,name,path,received_second,details
         FROM pending WHERE seq <= ?1 ORDER BY seq LIMIT ?2",
    )?;
    let mut rows = query.query([through.0, limit])?;
    let mut batch = Vec::new();
    while let Some(row) = rows.next()? {
        batch.push((
            Sequence(row.get(0)?),
            Event {
                id: EventId(Uuid::from_slice(&row.get::<_, Vec<u8>>(1)?)?),
                site: SiteId::try_from(row.get::<_, String>(2)?)?,
                host: Hostname::try_from(row.get::<_, String>(3)?)?,
                name: EventName::try_from(row.get::<_, String>(4)?)?,
                path: row.get(5)?,
                received: UnixSecond(row.get(6)?),
                details: row.get(7)?,
            },
        ));
    }
    Ok(batch)
}

pub fn reclaim(db: &Connection, through: Sequence) -> Result<()> {
    db.execute("DELETE FROM pending WHERE seq <= ?1", [through.0])?;
    Ok(())
}

pub fn accepted_sequence(db: &Connection) -> rusqlite::Result<Sequence> {
    db.query_row(
        "SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'pending'), 0)",
        [],
        |row| Ok(Sequence(row.get(0)?)),
    )
}
