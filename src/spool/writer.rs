//! Single writer thread and atomic event batches.
use super::{
    Ingest, Outcome, Submission, encode,
    retries::{fingerprint, prune_retry_index},
    sessions::infer_session,
};
use crate::{
    config::{
        INGEST_QUEUE_CAPACITY, MAX_PENDING_EVENTS, REALTIME_WINDOW_SECONDS, SESSION_IDLE_SECONDS,
        SPOOL_BATCH_DELAY, SPOOL_COMMIT_BATCH_SIZE, SQLITE_BUSY_TIMEOUT,
    },
    model::{EventName, UnixSecond},
};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::{
    fs::File,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

pub(super) fn start_writer(
    mut db: Connection,
    process_lock: Arc<File>,
) -> Result<(Ingest, oneshot::Receiver<()>)> {
    let (sender, mut receiver) = mpsc::channel::<Submission>(INGEST_QUEUE_CAPACITY);
    let writable = Arc::new(AtomicBool::new(true));
    let health = Arc::clone(&writable);
    let (done, drained) = oneshot::channel();
    let writer = thread::Builder::new()
        .name("spool-writer".into())
        .spawn(move || {
            let _process_lock = process_lock;
            loop {
                // Finish any queued submissions before probing. No HTTP traffic is
                // required to recover after a load balancer withdraws this writer.
                if !writable.load(Ordering::Acquire) && receiver.is_empty() && !receiver.is_closed()
                {
                    thread::park_timeout(Duration::from_secs(1));
                    if !receiver.is_closed() && probe_write(&mut db).is_ok() {
                        writable.store(true, Ordering::Release);
                    }
                    continue;
                }
                let Some(first) = receiver.blocking_recv() else {
                    break;
                };
                let mut batch = vec![first];
                thread::sleep(SPOOL_BATCH_DELAY);
                while batch.len() < SPOOL_COMMIT_BATCH_SIZE {
                    match receiver.try_recv() {
                        Ok(request) => batch.push(request),
                        Err(_) => break,
                    }
                }
                let outcomes = match crate::metrics::operation("spool_commit", || -> Result<_> {
                    anyhow::ensure!(writable.load(Ordering::Acquire), "writer unavailable");
                    Ok(commit(&mut db, &mut batch)?)
                }) {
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
                        writable.store(false, Ordering::Release);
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
    Ok((
        Ingest {
            sender: Mutex::new(Some(sender)),
            writable: health,
            writer: writer.thread().clone(),
        },
        drained,
    ))
}

// Use the writer's actual SQLite page limit and commit through the same WAL.
// Explicit sequence zero never advances AUTOINCREMENT. Neither readers nor
// crash recovery can see the temporary row outside this transaction.
fn probe_write(db: &mut Connection) -> rusqlite::Result<()> {
    // Avoid holding up shutdown behind another SQLite writer during recovery.
    db.busy_timeout(Duration::from_millis(100))?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    prune_expired(&tx, UnixSecond::now().0)?;
    tx.execute_batch(
        "INSERT INTO pending (seq, event_id, site, host, name, path, received_second)
         VALUES (0, X'', '', '', '', hex(zeroblob(2048)), 0);
         DELETE FROM pending WHERE seq = 0;",
    )?;
    tx.commit()?;
    db.busy_timeout(SQLITE_BUSY_TIMEOUT)
}

fn prune_expired(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    prune_retry_index(tx, now)?;
    tx.execute(
        "DELETE FROM live_counts WHERE received_second <= ?1",
        [now - REALTIME_WINDOW_SECONDS],
    )?;
    tx.execute(
        "DELETE FROM active_sessions WHERE last_seen <= ?1",
        [now - SESSION_IDLE_SECONDS],
    )?;
    Ok(())
}

fn commit(db: &mut Connection, batch: &mut [Submission]) -> rusqlite::Result<Vec<Outcome>> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    prune_expired(&tx, UnixSecond::now().0)?;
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
