use super::*;
use super::{
    recovery::{PENDING_SCHEMA, ensure_pending_index, seed_live_counts},
    retries::{RETRY_WINDOW_SECONDS, fingerprint, prune_retry_index, seed_retry_index},
    sessions::{assign_session, infer_session},
};
use crate::model::Sequence;
use crate::{
    config::UTC_DAY_SECONDS,
    model::{EventId, EventName, SiteId, Sites, UnixSecond},
    telemetry::{Collector, Input},
};
use actix_web::test::TestRequest;
use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{fs::File, time::Duration};
use url::Url;

fn empty_archive() -> Result<duckdb::Connection> {
    let archive = duckdb::Connection::open_in_memory()?;
    archive.execute_batch(
        "CREATE SCHEMA archive;
         CREATE TABLE archive.events (seq BIGINT, site VARCHAR, host VARCHAR, received_second BIGINT,
                                      name VARCHAR, event_id UUID, path VARCHAR);",
    )?;
    Ok(archive)
}

fn test_pageview(now: UnixSecond) -> Result<(Submission, oneshot::Receiver<Outcome>)> {
    let sites = Sites::from_bootstrap(br#"["example.com"]"#)?;
    let site = &sites.ordered()[0];
    let (reply, result) = oneshot::channel();
    static COLLECTOR: std::sync::OnceLock<Collector> = std::sync::OnceLock::new();
    let telemetry = COLLECTOR
        .get_or_init(|| {
            Collector::load(crate::client_ip::ProxyConfig::default(), false, None, None).unwrap()
        })
        .collect(
            Input::default(),
            &Url::parse("https://example.com/")?,
            &TestRequest::default().to_http_request(),
            &sites,
            &site.id,
        );
    Ok((
        Submission {
            event: Event {
                id: EventId(Uuid::new_v4()),
                site: site.id.clone(),
                host: site.host.clone(),
                name: EventName::try_from("pageview".to_owned())?,
                path: "/".to_owned(),
                received: now,
                details: None,
            },
            telemetry,
            daily_visitor: None,
            reply,
        },
        result,
    ))
}

#[test]
fn writer_recovers_from_sqlite_full_without_incoming_traffic() -> Result<()> {
    let path = std::env::temp_dir().join(format!("spool-full-{}.sqlite", Uuid::new_v4()));
    let local = open(&path)?;
    local.pragma_update(None, "page_size", 1024)?;
    local.execute_batch("CREATE TABLE filler (data BLOB)")?;
    let lock = Arc::new(File::open(&path)?);
    let (ingest, drained) = start_writer(
        initialize(&path, Sequence(0), &empty_archive()?)?,
        lock.clone(),
        |_, _| {},
    )?;
    ingest.close();
    drained.blocking_recv()?;
    let db = open(&path)?;
    db.execute_batch("INSERT INTO filler VALUES (zeroblob(131072))")?;
    let pages: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
    db.pragma_update(None, "max_page_count", pages)?;
    let (mut request, answer) = test_pageview(UnixSecond::now())?;
    request.event.path = "/".repeat(2048);
    let (committed, commits) = std::sync::mpsc::channel();
    let (writer, drained) = start_writer(db, lock, move |before, after| {
        committed.send((before, after)).unwrap();
    })?;
    assert!(writer.is_writable());
    assert!(writer.try_send(request));
    assert!(matches!(answer.blocking_recv()?, Outcome::Unavailable));
    assert!(has_pending_capacity(&path)?);
    assert!(!writer.is_writable());
    assert!(commits.try_recv().is_err());
    local.execute_batch("DROP TABLE filler")?;
    for _ in 0..100 {
        if writer.is_writable() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(writer.is_writable());
    assert_eq!(accepted_sequence(&local)?, Sequence(0));
    assert!(batch(&local, 10, Sequence(10))?.is_empty());
    let (request, answer) = test_pageview(UnixSecond::now())?;
    assert!(writer.try_send(request));
    assert!(matches!(answer.blocking_recv()?, Outcome::Stored));
    assert_eq!(commits.try_recv()?, (0, 1));
    writer.close();
    drained.blocking_recv()?;
    assert_eq!(accepted_sequence(&local)?, Sequence(1));
    drop(local);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn retained_volume_keeps_daily_visitor_and_session_across_restarts() -> Result<()> {
    let root = std::env::temp_dir().join(format!("spool-restart-{}", Uuid::new_v4()));
    let now = UnixSecond::now();
    let archive = empty_archive()?;
    let visit = |volume: &str, through: Sequence| -> Result<Value> {
        let directory = root.join(volume);
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("spool.sqlite");
        let lock = Arc::new(File::create(directory.join("lock"))?);
        let (ingest, drained) =
            start_writer(initialize(&path, through, &archive)?, lock, |_, _| {})?;
        let (mut request, answer) = test_pageview(now)?;
        request.daily_visitor = crate::visitor::DailyKey::load(&directory, now)?.identify(
            now,
            &request.event.host,
            "192.0.2.1".parse()?,
            b"browser",
        )?;
        assert!(ingest.try_send(request));
        assert!(matches!(answer.blocking_recv()?, Outcome::Stored));
        ingest.close();
        drained.blocking_recv()?;
        let db = open(&path)?;
        let details: String = db.query_row("SELECT details FROM pending", [], |row| row.get(0))?;
        reclaim(&db, accepted_sequence(&db)?)?;
        Ok(serde_json::from_str(&details)?)
    };
    let first = visit("retained", Sequence(0))?;
    archive.execute(
        "INSERT INTO archive.events VALUES (1,'example.com','example.com',?,'pageview',uuid(),'/')",
        [now.0],
    )?;
    let same = visit("retained", Sequence(1))?;
    let fresh = visit("fresh", Sequence(1))?;
    for key in ["visitor_id", "session_id"] {
        assert!(!first[key].is_null());
        assert_eq!(first[key], same[key]);
        assert_ne!(first[key], fresh[key]);
    }
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn optional_pending_index_does_not_block_recovery_when_full() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(PENDING_SCHEMA)?;
    db.execute_batch("INSERT INTO pending VALUES (1, X'', 'site', 'host', 'name', '/', 1, NULL)")?;
    let pages: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
    db.pragma_update(None, "max_page_count", pages)?;
    ensure_pending_index(&db)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM pragma_index_list('pending')",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        0
    );
    reclaim(&db, Sequence(1))?;
    db.pragma_update(None, "max_page_count", pages + 1)?;
    ensure_pending_index(&db)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM pragma_index_list('pending')",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}

#[test]
fn overview_tail_reads_seek_by_site_and_sequence() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(PENDING_SCHEMA)?;
    ensure_pending_index(&db)?;
    let plan = db.query_row(
        &format!(
            "EXPLAIN QUERY PLAN SELECT host, received_second, name, details {}",
            crate::reporting::PENDING_FILTER
        ),
        params!["one", r#"["example.com"]"#, 0, 86400, 10, 20],
        |row| row.get::<_, String>(3),
    )?;
    assert!(
        plan.contains("pending_site (site=? AND rowid>? AND rowid<?)"),
        "{plan}"
    );
    Ok(())
}

#[test]
fn poisoned_admission_fails_closed_and_still_releases_writer() {
    let (sender, mut receiver) = mpsc::channel::<Submission>(1);
    let ingest = Ingest {
        sender: Mutex::new(Some(sender)),
        writable: Arc::new(AtomicBool::new(true)),
        writer: thread::current(),
    };
    let _ = std::panic::catch_unwind(|| {
        let _guard = ingest.sender.lock().unwrap();
        panic!("simulate a panic during admission");
    });
    assert!(!ingest.is_open());
    ingest.close();
    assert!(receiver.blocking_recv().is_none());
}

#[test]
fn explicit_visitors_on_one_network_keep_separate_sessions() -> Result<()> {
    let collector = Collector::load(crate::client_ip::ProxyConfig::default(), false, None, None)?;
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
            serde_json::from_value::<Input>(json!({"visitor_id": visitor, "referrer": referrer}))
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
    let collector = Collector::load(crate::client_ip::ProxyConfig::default(), false, None, None)?;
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

    // Reject corrupt local session keys instead of joining unrelated visits.
    let invalid_visitor = Uuid::new_v4();
    tx.execute(
        "INSERT INTO active_sessions VALUES (?1,?2,100,?3)",
        params![
            invalid_visitor.as_bytes().as_slice(),
            Uuid::new_v4().as_bytes().as_slice(),
            "{\"source\":\"Google\"}"
        ],
    )?;
    let mut returned = collect("https://payments.example/", "");
    assert!(
        assign_session(
            &tx,
            invalid_visitor.as_bytes(),
            UnixSecond(110),
            &mut returned,
        )
        .is_err()
    );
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
