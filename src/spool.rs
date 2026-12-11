use std::{
    fs::File,
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::config::{
    INGEST_QUEUE_CAPACITY, MAX_PENDING_EVENTS, REALTIME_WINDOW_SECONDS, SESSION_IDLE_SECONDS,
    SPOOL_BATCH_DELAY, SPOOL_COMMIT_BATCH_SIZE, SQLITE_BUSY_TIMEOUT, UTC_DAY_SECONDS,
};
use crate::model::{Event, EventId, EventName, Hostname, Sequence, SiteId, UnixSecond};
use crate::telemetry::{Acquisition, Details, SessionId};

const RETRY_WINDOW_SECONDS: i64 = 15 * 60;

#[derive(Debug)]
pub enum Outcome {
    Stored,
    Duplicate,
    Conflict,
    Unavailable,
}

pub struct Submission {
    pub event: Event,
    pub telemetry: Details,
    pub daily_visitor: Option<Uuid>,
    pub reply: oneshot::Sender<Outcome>,
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(SQLITE_BUSY_TIMEOUT)?;
    db.pragma_update(None, "synchronous", "FULL")?;
    Ok(db)
}

pub(crate) fn has_pending_capacity(path: &Path) -> rusqlite::Result<bool> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.query_row(
        "SELECT count(*) < ?1 FROM pending",
        [MAX_PENDING_EVENTS],
        |row| row.get(0),
    )
}

pub struct Ingest(Mutex<Option<mpsc::Sender<Submission>>>);

impl Ingest {
    pub fn is_open(&self) -> bool {
        self.0
            .lock()
            .is_ok_and(|sender| sender.as_ref().is_some_and(|sender| !sender.is_closed()))
    }

    /// Closes admission and releases the sender even after a poisoned lock, allowing the writer to drain.
    pub fn close(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    pub fn queued(&self) -> usize {
        self.0
            .lock()
            .ok()
            .and_then(|sender| {
                sender
                    .as_ref()
                    .map(|sender| sender.max_capacity() - sender.capacity())
            })
            .unwrap_or(0)
    }

    pub fn try_send(&self, submission: Submission) -> bool {
        let Ok(sender) = self.0.lock() else {
            crate::metrics::ingest("unavailable");
            return false;
        };
        let Some(sender) = sender.as_ref() else {
            crate::metrics::ingest("unavailable");
            return false;
        };
        match sender.try_send(submission) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                crate::metrics::ingest("queue_full");
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                crate::metrics::ingest("unavailable");
                false
            }
        }
    }
}

pub fn start(
    path: &Path,
    process_lock: Arc<File>,
    archived: Sequence,
    archive: &duckdb::Connection,
) -> Result<(Ingest, oneshot::Receiver<()>)> {
    let mut db = open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    let has_retry_index: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'retry_ids')",
        [],
        |row| row.get(0),
    )?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending (
            seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id BLOB NOT NULL,
            site TEXT NOT NULL, host TEXT NOT NULL, name TEXT NOT NULL,
            path TEXT NOT NULL, received_second INTEGER NOT NULL, details TEXT
        ) STRICT;
        CREATE TABLE IF NOT EXISTS live_counts (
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
    let has_details: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('pending') WHERE name = 'details')",
        [],
        |row| row.get(0),
    )?;
    if !has_details {
        db.execute_batch("ALTER TABLE pending ADD COLUMN details TEXT;")?;
    }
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
    let (sender, mut receiver) = mpsc::channel::<Submission>(INGEST_QUEUE_CAPACITY);
    let (done, drained) = oneshot::channel();
    thread::Builder::new()
        .name("spool-writer".into())
        .spawn(move || {
            let _process_lock = process_lock;
            while let Some(first) = receiver.blocking_recv() {
                let mut batch = vec![first];
                thread::sleep(SPOOL_BATCH_DELAY);
                while batch.len() < SPOOL_COMMIT_BATCH_SIZE {
                    match receiver.try_recv() {
                        Ok(request) => batch.push(request),
                        Err(_) => break,
                    }
                }
                let outcomes =
                    match crate::metrics::operation("spool_commit", || commit(&mut db, &mut batch))
                    {
                        Ok(outcomes) => {
                            for outcome in &outcomes {
                                crate::metrics::ingest(match outcome {
                                    Outcome::Stored => "stored",
                                    Outcome::Duplicate => "duplicate",
                                    Outcome::Conflict => "conflict",
                                    Outcome::Unavailable => "spool_full",
                                });
                            }
                            outcomes
                        }
                        Err(error) => {
                            eprintln!("spool commit failed: {error}");
                            batch
                                .iter()
                                .map(|_| {
                                    crate::metrics::ingest("commit_error");
                                    Outcome::Unavailable
                                })
                                .collect()
                        }
                    };
                for (request, outcome) in batch.into_iter().zip(outcomes) {
                    let _ = request.reply.send(outcome);
                }
            }
            drop(db);
            let _ = done.send(());
        })?;
    Ok((Ingest(Mutex::new(Some(sender))), drained))
}

fn fingerprint(host: &str, name: &str, path: &str) -> [u8; 32] {
    let mut sha = Sha256::new();
    for field in [host, name, path] {
        sha.update(field.len().to_le_bytes());
        sha.update(field.as_bytes());
    }
    sha.finalize().into()
}

fn seed_retry_index(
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

fn seed_live_counts(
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

fn prune_retry_index(db: &Connection, now: i64) -> rusqlite::Result<()> {
    // Keep retries for pending events until their durable archive copy exists.
    db.execute(
        "DELETE FROM retry_ids WHERE received_second <= ?1
         AND seq < coalesce((SELECT min(seq) FROM pending), 9223372036854775807)",
        [now - RETRY_WINDOW_SECONDS],
    )?;
    Ok(())
}

fn commit(db: &mut Connection, batch: &mut [Submission]) -> rusqlite::Result<Vec<Outcome>> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = UnixSecond::now().0;
    prune_retry_index(&tx, now)?;
    let mut pending = tx.query_row("SELECT count(*) FROM pending", [], |row| {
        row.get::<_, i64>(0)
    })?;
    let mut outcomes = Vec::with_capacity(batch.len());
    for request in batch {
        let outcome = store(&tx, request, pending < MAX_PENDING_EVENTS)?;
        if matches!(outcome, Outcome::Stored) {
            pending += 1;
        }
        outcomes.push(outcome);
    }
    tx.execute(
        "DELETE FROM live_counts WHERE received_second <= ?1",
        [now - REALTIME_WINDOW_SECONDS],
    )?;
    tx.execute(
        "DELETE FROM active_sessions WHERE last_seen <= ?1",
        [now - SESSION_IDLE_SECONDS],
    )?;
    tx.commit()?;
    Ok(outcomes)
}

fn store(
    tx: &Transaction<'_>,
    request: &mut Submission,
    has_capacity: bool,
) -> rusqlite::Result<Outcome> {
    let event = &request.event;
    let id = event.id.0.as_bytes().as_slice();
    let site = event.site.as_str();
    let host = event.host.as_str();
    let name = event.name.as_str();

    let hash = fingerprint(host, name, &event.path);
    let existing = tx
        .query_row(
            "SELECT fingerprint = ?3 FROM retry_ids WHERE site = ?1 AND event_id = ?2",
            params![site, id, hash.as_slice()],
            |row| row.get::<_, bool>(0),
        )
        .optional()?;

    match existing {
        Some(true) => return Ok(Outcome::Duplicate),
        Some(false) => return Ok(Outcome::Conflict),
        None if !has_capacity => return Ok(Outcome::Unavailable),
        None => {}
    }

    let telemetry = &mut request.telemetry;
    infer_session(tx, event, telemetry, request.daily_visitor)?;
    let details = encode(telemetry)?;
    tx.execute(
        "INSERT INTO pending (event_id,site,host,name,path,received_second,details) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![id, site, host, name, event.path, event.received.0, details],
    )?;
    tx.execute(
        "INSERT INTO retry_ids VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            site,
            id,
            hash.as_slice(),
            event.received.0,
            tx.last_insert_rowid()
        ],
    )?;
    tx.execute(
        "INSERT INTO live_counts VALUES (?1,?2,?3,1,?4)
         ON CONFLICT(site,host,received_second) DO UPDATE SET
         events = events+1, pageviews = pageviews+excluded.pageviews",
        params![
            site,
            host,
            event.received.0,
            i64::from(name == EventName::PAGEVIEW)
        ],
    )?;
    Ok(Outcome::Stored)
}

fn infer_session(
    tx: &Transaction<'_>,
    event: &Event,
    telemetry: &mut Details,
    daily_visitor: Option<Uuid>,
) -> rusqlite::Result<()> {
    let explicit_visitor = telemetry.visitor_id;
    telemetry.visitor_id = explicit_visitor.or(daily_visitor);
    if telemetry.session_id.is_some() {
        return Ok(());
    }
    if let Some(visitor) = explicit_visitor {
        let mut key = Sha256::new();
        key.update(b"bucketstream explicit visitor session v1\0");
        key.update(event.site.as_str().as_bytes());
        key.update([0]);
        key.update(event.host.as_str().as_bytes());
        key.update([0]);
        key.update(event.received.0.div_euclid(UTC_DAY_SECONDS).to_be_bytes());
        key.update(visitor.as_bytes());
        assign_session(tx, &key.finalize(), event.received, telemetry)?;
    } else if let Some(visitor) = daily_visitor {
        assign_session(tx, visitor.as_bytes(), event.received, telemetry)?;
    }
    Ok(())
}

fn assign_session(
    tx: &Transaction<'_>,
    visitor: &[u8],
    received: UnixSecond,
    telemetry: &mut Details,
) -> rusqlite::Result<()> {
    let existing = tx.prepare_cached(
        "SELECT session_id, acquisition FROM active_sessions WHERE visitor_id = ?1 AND last_seen > ?2",
    )?
    .query_row(params![visitor, received.0 - SESSION_IDLE_SECONDS], |row| {
        let session: Vec<u8> = row.get(0)?;
        let acquisition: String = row.get(1)?;
        let session = if let Ok(bytes) = <[u8; 8]>::try_from(session.as_slice()) {
            SessionId::Numeric(u64::from_be_bytes(bytes))
        } else {
            SessionId::Legacy(Uuid::from_slice(&session)
                .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Blob, Box::new(error)))?)
        };
        let acquisition: Acquisition = serde_json::from_str(&acquisition)
            .map_err(|error| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(error)))?;
        Ok((session, acquisition))
    })
    .optional()?;
    if let Some((session, acquisition)) = existing
        && !telemetry.acquisition.starts_new_campaign(&acquisition)
    {
        tx.prepare_cached(
            "UPDATE active_sessions SET last_seen = max(last_seen, ?2) WHERE visitor_id = ?1",
        )?
        .execute(params![visitor, received.0])?;
        telemetry.session_id = Some(session);
        telemetry.acquisition = acquisition;
        return Ok(());
    }

    let mut session_bytes = [0; 8];
    getrandom::fill(&mut session_bytes).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(error.to_string())))
    })?;
    let session = SessionId::Numeric(u64::from_be_bytes(session_bytes));
    tx.prepare_cached(
        "INSERT INTO active_sessions VALUES (?1,?2,?3,?4)
         ON CONFLICT(visitor_id) DO UPDATE SET
         session_id = excluded.session_id, last_seen = max(last_seen, excluded.last_seen),
         acquisition = excluded.acquisition",
    )?
    .execute(params![
        visitor,
        session_bytes.as_slice(),
        received.0,
        encode(&telemetry.acquisition)?
    ])?;
    telemetry.session_id = Some(session);
    Ok(())
}

fn encode(value: &impl serde::Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::Sites,
        telemetry::{Collector, Input},
    };
    use actix_web::test::TestRequest;
    use serde_json::{Value, json};
    use url::Url;

    #[test]
    fn poisoned_admission_fails_closed_and_still_releases_writer() {
        let (sender, mut receiver) = mpsc::channel::<Submission>(1);
        let ingest = Ingest(Mutex::new(Some(sender)));
        let _ = std::panic::catch_unwind(|| {
            let _guard = ingest.0.lock().unwrap();
            panic!("simulate a panic during admission");
        });
        assert!(!ingest.is_open());
        ingest.close();
        assert!(receiver.blocking_recv().is_none());
    }

    #[test]
    fn explicit_visitors_on_one_network_keep_separate_sessions() -> Result<()> {
        let collector =
            Collector::load(crate::client_ip::ProxyConfig::default(), false, None, None)?;
        let sites = Sites::from_bootstrap(br#"["example.com"]"#)?;
        let mut event = Event {
            id: EventId(Uuid::new_v4()),
            site: sites.ordered()[0].id.clone(),
            host: sites.ordered()[0].host.clone(),
            name: EventName::try_from("pageview".to_owned())?,
            path: "/pricing".into(),
            received: UnixSecond(UTC_DAY_SECONDS - 10),
            details: None,
        };
        let request = TestRequest::default().to_http_request();
        let url = Url::parse("https://example.com/pricing")?;
        let collect = |visitor, referrer: &str| {
            collector.collect(
                serde_json::from_value::<Input>(
                    json!({"visitor_id": visitor, "referrer": referrer}),
                )
                .unwrap(),
                &url,
                &request,
                &sites,
                &sites.ordered()[0].id,
            )
        };
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE active_sessions (
            visitor_id BLOB PRIMARY KEY, session_id BLOB, last_seen INTEGER, acquisition TEXT);",
        )?;
        let tx = db.transaction()?;
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let fallback = Uuid::new_v4();
        let mut landing = collect(alice, "https://www.google.de/");
        infer_session(&tx, &event, &mut landing, Some(fallback))?;
        let mut other = collect(bob, "");
        infer_session(&tx, &event, &mut other, Some(fallback))?;
        assert_ne!(other.session_id, landing.session_id);
        assert_eq!(other.visitor_id, Some(bob));
        assert_eq!(
            serde_json::to_value(&other.acquisition)?["source"],
            "Direct"
        );

        let mut returning = collect(alice, "");
        infer_session(&tx, &event, &mut returning, None)?;
        assert_eq!(returning.session_id, landing.session_id);

        event.received = UnixSecond(UTC_DAY_SECONDS);
        let mut next_day = collect(alice, "");
        infer_session(&tx, &event, &mut next_day, None)?;
        assert_ne!(next_day.session_id, landing.session_id);
        Ok(())
    }

    #[test]
    fn live_counts_restore_combines_recent_archive_and_unarchived_tail_once() -> Result<()> {
        let mut local = Connection::open_in_memory()?;
        local.execute_batch(
            "CREATE TABLE live_counts (
                site TEXT, host TEXT, received_second INTEGER, events INTEGER, pageviews INTEGER,
                PRIMARY KEY (site, host, received_second));
             CREATE TABLE pending (seq INTEGER, site TEXT, host TEXT, received_second INTEGER, name TEXT);
             INSERT INTO pending VALUES
                (2, 'one', 'one.test', 900, 'pageview'),
                (3, 'one', 'one.test', 900, 'signup'),
                (4, 'one', 'one.test', 1001, 'pageview');",
        )?;
        let archive = duckdb::Connection::open_in_memory()?;
        archive.execute_batch(
            "CREATE SCHEMA archive;
             CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT, name VARCHAR);
             INSERT INTO archive.events VALUES
                (1, 'one', 'one.test', 700, 'pageview'),
                (2, 'one', 'one.test', 900, 'pageview');",
        )?;
        let tx = local.transaction()?;
        seed_live_counts(&tx, &archive, Sequence(2), 1000)?;
        let counts = tx.query_row(
            "SELECT sum(events), sum(pageviews) FROM live_counts",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )?;
        assert_eq!(counts, (2, 1));
        Ok(())
    }

    #[test]
    fn session_keeps_landing_referrer_until_campaign_changes() -> Result<()> {
        let collector =
            Collector::load(crate::client_ip::ProxyConfig::default(), false, None, None)?;
        let sites = Sites::from_ordered(serde_json::from_value(json!([
            {"id":"one", "host":"example.com"}
        ]))?)?;
        let site = SiteId::try_from("one".to_owned())?;
        let request = TestRequest::default().to_http_request();
        let collect = |referrer: &str, query: &str| -> Details {
            collector.collect(
                serde_json::from_value::<Input>(json!({"referrer": referrer})).unwrap(),
                &Url::parse(&format!("https://example.com/{query}")).unwrap(),
                &request,
                &sites,
                &site,
            )
        };
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE active_sessions (
            visitor_id BLOB PRIMARY KEY, session_id BLOB, last_seen INTEGER, acquisition TEXT);",
        )?;
        let tx = db.transaction()?;
        let visitor = Uuid::new_v4();
        let mut first = collect("https://www.google.de/", "");
        assign_session(&tx, visitor.as_bytes(), UnixSecond(100), &mut first)?;
        let session = first.session_id;
        let mut returned = collect("https://payments.example/", "");
        assign_session(&tx, visitor.as_bytes(), UnixSecond(110), &mut returned)?;
        assert_eq!(returned.session_id, session);
        let acquisition: Value = serde_json::to_value(&returned.acquisition)?;
        assert_eq!(acquisition["source"], "Google");
        assert_eq!(acquisition["referrer_host"], "www.google.de");
        assert_eq!(acquisition["referrer_host_recorded"], true);

        let mut campaign = collect("https://blog.example/", "?utm_source=launch");
        assign_session(&tx, visitor.as_bytes(), UnixSecond(120), &mut campaign)?;
        assert_ne!(campaign.session_id, session);
        let acquisition = serde_json::to_value(&campaign.acquisition)?;
        assert_eq!(acquisition["source"], "launch");
        assert_eq!(acquisition["referrer_host"], "blog.example");

        // Active sessions written by older releases remain readable and unattributed
        // referrer details are not fabricated from a later payment return.
        let legacy_visitor = Uuid::new_v4();
        tx.execute(
            "INSERT INTO active_sessions VALUES (?1,?2,100,?3)",
            params![
                legacy_visitor.as_bytes().as_slice(),
                Uuid::new_v4().as_bytes().as_slice(),
                "{\"source\":\"Google\"}"
            ],
        )?;
        let mut returned = collect("https://payments.example/", "");
        assign_session(
            &tx,
            legacy_visitor.as_bytes(),
            UnixSecond(110),
            &mut returned,
        )?;
        let acquisition = serde_json::to_value(&returned.acquisition)?;
        assert_eq!(acquisition["source"], "Google");
        assert!(acquisition["referrer_host"].is_null());
        assert_eq!(acquisition["referrer_host_recorded"], false);
        Ok(())
    }

    #[test]
    fn retry_index_evicts_expired_archived_ids_and_protects_pending_ids() -> Result<()> {
        let local = Connection::open_in_memory()?;
        local.execute_batch(
            "CREATE TABLE pending (seq INTEGER PRIMARY KEY);
             INSERT INTO pending VALUES (3);
             CREATE TABLE retry_ids (seq INTEGER, received_second INTEGER);
             INSERT INTO retry_ids VALUES (1, 100), (2, 101), (3, 100);",
        )?;
        let now = 100 + RETRY_WINDOW_SECONDS;
        prune_retry_index(&local, now)?;
        let sequences = |db: &Connection| -> rusqlite::Result<Vec<i64>> {
            db.prepare("SELECT seq FROM retry_ids ORDER BY seq")?
                .query_map([], |row| row.get(0))?
                .collect()
        };
        assert_eq!(sequences(&local)?, vec![2, 3]);
        reclaim(&local, Sequence(3))?;
        prune_retry_index(&local, now)?;
        assert_eq!(sequences(&local)?, vec![2]);
        Ok(())
    }

    #[test]
    fn recovery_seeds_only_recent_durable_ids_and_keeps_newer_pending_fingerprints() -> Result<()> {
        let mut local = Connection::open_in_memory()?;
        local.execute_batch(
            "CREATE TABLE pending (
                seq INTEGER PRIMARY KEY, site TEXT, event_id BLOB, host TEXT,
                name TEXT, path TEXT, received_second INTEGER
             );
             CREATE TABLE retry_ids (
                site TEXT, event_id BLOB, fingerprint BLOB, received_second INTEGER, seq INTEGER,
                PRIMARY KEY (site, event_id)
             );",
        )?;
        let archive = duckdb::Connection::open_in_memory()?;
        archive.execute_batch(
            "ATTACH ':memory:' AS archive;
             CREATE TABLE archive.events AS
             SELECT 's' AS site, lpad(seq::VARCHAR,32,'0')::UUID AS event_id,
                    'a.test' AS host, 'pageview' AS name, '/' AS path,
                    CASE WHEN seq=1 THEN 0 ELSE 1000 END AS received_second, seq
             FROM range(1,5) t(seq);",
        )?;
        let id = Uuid::from_u128(2);
        local.execute(
            "INSERT INTO pending VALUES (5,'s',?,'a.test','signup','/new',1001)",
            [id.as_bytes().as_slice()],
        )?;
        let tx = local.transaction()?;
        seed_retry_index(&tx, &archive, Sequence(3), 1001)?;
        tx.commit()?;
        let rows: Vec<i64> = local
            .prepare("SELECT seq FROM retry_ids ORDER BY seq")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        assert_eq!(rows, vec![3, 5]);
        let hash: Vec<u8> = local.query_row(
            "SELECT fingerprint FROM retry_ids WHERE event_id=?",
            [id.as_bytes().as_slice()],
            |row| row.get(0),
        )?;
        assert_eq!(hash, fingerprint("a.test", "signup", "/new"));
        Ok(())
    }
}
