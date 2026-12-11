//! Durable bridge between SQLite batching and the next published DuckLake snapshot.
//! Exactly one writer per archive. Never reuse a sequence for different events.
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    config::SPOOL_COMMIT_BATCH_SIZE,
    model::{Event, Sequence},
    spool,
};
use anyhow::{Context, Result, ensure};
use aws_sdk_s3::{
    Client,
    primitives::ByteStream,
    types::{Delete, ObjectIdentifier},
};
use rusqlite::{Connection, params};

// Part of the v1 wire format, independent of future changes to SQLite batching.
const MAX_ROWS: usize = 256;
const _: () = assert!(SPOOL_COMMIT_BATCH_SIZE <= MAX_ROWS);
const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;
type Batch = Vec<(Sequence, Event)>;

#[derive(Clone)]
pub struct Journal {
    client: Client,
    bucket: String,
    prefix: String,
    runtime: tokio::runtime::Handle,
    // (Last sequence, first sequence). Rebuilt from S3 on every restart.
    segments: Arc<Mutex<BTreeSet<(i64, i64)>>>,
    durable: i64,
}

impl Journal {
    pub fn new(client: Client, bucket: String, data_prefix: &str) -> Self {
        Self {
            client,
            bucket,
            prefix: format!("{data_prefix}/_bucketstream/ingest-v1/"),
            runtime: tokio::runtime::Handle::current(),
            segments: Default::default(),
            durable: 0,
        }
    }

    fn key(&self, first: i64) -> String {
        format!("{}{:020}.json", self.prefix, first)
    }

    async fn read(&self, first: i64) -> Result<Vec<u8>> {
        tokio::time::timeout(Duration::from_secs(8), async {
            let response = self
                .client
                .get_object()
                .bucket(&self.bucket)
                .key(self.key(first))
                .send()
                .await?;
            ensure!(
                response
                    .content_length()
                    .is_some_and(|n| (1..=MAX_BATCH_BYTES as i64).contains(&n)),
                "invalid ingest journal size"
            );
            Ok(response.body.collect().await?.into_bytes().to_vec())
        })
        .await?
    }

    fn remember(&self, first: i64, last: i64) {
        self.segments
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((last, first));
    }

    pub async fn restore(&mut self, db: &mut Connection, archived: Sequence) -> Result<()> {
        self.durable = archived.0;
        let mut token = None;
        loop {
            let page = self
                .client
                .list_objects_v2()
                .bucket(&self.bucket)
                .prefix(&self.prefix)
                .set_continuation_token(token)
                .send()
                .await
                .context("list ingest journal")?;
            for object in page.contents() {
                let key = object.key().context("missing journal key")?;
                let first: i64 = key
                    .strip_prefix(&self.prefix)
                    .and_then(|v| v.strip_suffix(".json"))
                    .context("unexpected ingest journal key")?
                    .parse()?;
                ensure!(
                    first > 0 && key == self.key(first),
                    "invalid ingest journal sequence"
                );
                // Don't silently skip a missing batch just because a surviving
                // local spool happens to contain rows for those sequences.
                ensure!(
                    first <= self.durable.saturating_add(1),
                    "gap in S3 ingest journal before {first}"
                );
                let upper_bound = first.saturating_add(MAX_ROWS as i64 - 1);
                if upper_bound <= archived.0 {
                    self.remember(first, upper_bound);
                    continue;
                }
                let bytes = self.read(first).await.context("read ingest journal")?;
                let batch: Batch = serde_json::from_slice(&bytes)?;
                let last = replay(db, archived, first, &batch)?;
                self.remember(first, last);
                self.durable = self.durable.max(last);
            }
            token = page.next_continuation_token().map(str::to_owned);
            if token.is_none() {
                break;
            }
        }
        // Includes local-only rows left by an upgrade or an interrupted PUT.
        self.publish(db).await
    }

    pub fn sync(&mut self, db: &Connection) -> Result<()> {
        self.runtime.clone().block_on(self.publish(db))
    }

    async fn publish(&mut self, db: &Connection) -> Result<()> {
        let through = spool::accepted_sequence(db)?;
        while self.durable < through.0 {
            let batch =
                spool::batch_after(db, self.durable, SPOOL_COMMIT_BATCH_SIZE as i64, through)?;
            let Some((Sequence(first), _)) = batch.first() else {
                // Reclaim only runs after the archive checkpoint is durable.
                self.durable = through.0;
                break;
            };
            let &(Sequence(last), _) = batch.last().context("empty ingest batch")?;
            let bytes = serde_json::to_vec(&batch)?;
            ensure!(
                bytes.len() <= MAX_BATCH_BYTES,
                "ingest journal batch too large"
            );
            let put = self
                .client
                .put_object()
                .bucket(&self.bucket)
                .key(self.key(*first))
                .if_none_match("*")
                .body(ByteStream::from(bytes.clone()))
                .send()
                .await;
            if let Err(error) = put {
                if error
                    .raw_response()
                    .is_none_or(|r| r.status().as_u16() != 412)
                {
                    return Err(error).context("publish ingest journal");
                }
                // A previous attempt may have succeeded but lost the response.
                ensure!(
                    self.read(*first).await? == bytes,
                    "conflicting ingest journal batch"
                );
            }
            self.remember(*first, last);
            self.durable = last;
        }
        Ok(())
    }

    // Only called after publishing a checkpoint. Cleanup failure must never
    // prevent the next archive drain. Leave failed entries queued for retry.
    pub fn clean(&self, archived: Sequence) {
        // DeleteObjects takes at most 1,000 keys. A single flush can
        // cover many more, especially with a low latency object store.
        loop {
            let keys: Vec<_> = self
                .segments
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .range(..=(archived.0, i64::MAX))
                .take(1000)
                .copied()
                .collect();
            if keys.is_empty() {
                return;
            }
            if let Err(error) = self.runtime.block_on(self.delete(&keys)) {
                eprintln!("ingest journal cleanup will retry: {error:#}");
                return;
            }
            let mut segments = self
                .segments
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for entry in keys {
                segments.remove(&entry);
            }
        }
    }

    async fn delete(&self, keys: &[(i64, i64)]) -> Result<()> {
        let objects = keys
            .iter()
            .map(|(_, first)| ObjectIdentifier::builder().key(self.key(*first)).build())
            .collect::<Result<Vec<_>, _>>()?;
        let delete = Delete::builder()
            .set_objects(Some(objects))
            .quiet(true)
            .build()?;
        let result = self
            .client
            .delete_objects()
            .bucket(&self.bucket)
            .delete(delete)
            .send()
            .await?;
        ensure!(result.errors().is_empty(), "S3 rejected journal deletions");
        Ok(())
    }
}

fn replay(db: &mut Connection, archived: Sequence, first: i64, batch: &Batch) -> Result<i64> {
    ensure!(
        !batch.is_empty() && batch.len() <= MAX_ROWS,
        "invalid journal batch length"
    );
    let tx = db.transaction()?;
    let mut next = archived.0.max(spool::accepted_sequence(&tx)?.0);
    let mut last = first;
    for (index, (seq, event)) in batch.iter().enumerate() {
        ensure!(
            first.checked_add(index as i64) == Some(seq.0),
            "invalid journal ordering"
        );
        last = seq.0;
        if last <= archived.0 {
            continue;
        }
        ensure!(
            last <= next.saturating_add(1),
            "gap in ingest journal before {last}"
        );
        if last <= next {
            let existing = spool::batch_after(&tx, last - 1, 1, *seq)?;
            ensure!(
                existing.first().is_some_and(|(_, stored)| stored == event),
                "local spool diverged from S3 at {last}"
            );
        } else {
            tx.execute("INSERT INTO pending (seq,event_id,site,host,name,path,received_second,details) VALUES (?,?,?,?,?,?,?,?)",
                params![last,event.id.0.as_bytes().as_slice(),event.site.as_str(),event.host.as_str(),event.name.as_str(),event.path,event.received.0,event.details])?;
            next = last;
        }
    }
    tx.commit()?;
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EventId, EventName, Hostname, SiteId, UnixSecond};
    use uuid::Uuid;

    fn sample(seq: i64) -> Result<(Sequence, Event)> {
        Ok((
            Sequence(seq),
            Event {
                id: EventId(Uuid::new_v4()),
                site: SiteId::try_from("test".to_owned())?,
                host: Hostname::try_from("example.org".to_owned())?,
                name: EventName::try_from("pageview".to_owned())?,
                path: "/sample".into(),
                received: UnixSecond(1234),
                details: Some(r#"{"session_id":18446744073709551615}"#.into()),
            },
        ))
    }

    #[test]
    fn replay_crossing_checkpoint_is_idempotent_and_preserves_telemetry() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        spool::prepare_pending(&db)?;
        let rows = vec![sample(7)?, sample(8)?, sample(9)?];
        let bytes = serde_json::to_vec(&rows)?;
        for _ in 0..2 {
            let decoded: Batch = serde_json::from_slice(&bytes)?;
            assert_eq!(replay(&mut db, Sequence(7), 7, &decoded)?, 9);
        }
        assert_eq!(spool::batch(&db, 10, Sequence(9))?, rows[1..]);
        assert_eq!(spool::accepted_sequence(&db)?, Sequence(9));
        Ok(())
    }

    #[test]
    fn replay_rejects_gaps_and_conflicts_atomically() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        spool::prepare_pending(&db)?;
        assert!(replay(&mut db, Sequence(0), 2, &vec![sample(2)?]).is_err());
        assert!(replay(&mut db, Sequence(0), 1, &vec![sample(1)?, sample(3)?]).is_err());
        assert_eq!(spool::accepted_sequence(&db)?, Sequence(0));
        let original = vec![sample(1)?];
        replay(&mut db, Sequence(0), 1, &original)?;
        assert!(replay(&mut db, Sequence(0), 1, &vec![sample(1)?]).is_err());
        assert_eq!(spool::batch(&db, 10, Sequence(2))?, original);
        Ok(())
    }
}
