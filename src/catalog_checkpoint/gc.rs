//! One bounded page per pass on the sole archive writer, serialized with publication.
use super::CatalogCheckpoint;
use anyhow::{Context, Result, ensure};
use aws_sdk_s3::types::{Delete, ObjectIdentifier};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

pub(super) struct Schedule {
    next: Option<Instant>,
    after: Option<String>,
    rescan: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            next: Some(Instant::now()),
            after: None,
            rescan: false,
        }
    }
}

impl CatalogCheckpoint {
    pub(super) fn request_gc(&mut self) {
        if let Some(gc) = &mut self.gc {
            // A new publication can retire a key behind the current cursor.
            gc.rescan |= gc.after.is_some();
            gc.next.get_or_insert_with(Instant::now);
        }
    }

    pub(crate) fn gc_wait(&self) -> Option<Duration> {
        Some(
            self.gc
                .as_ref()?
                .next?
                .saturating_duration_since(Instant::now()),
        )
    }

    pub(crate) fn collect_if_due(&mut self) {
        if self.gc_wait() != Some(Duration::ZERO) {
            return;
        }
        let Some(mut gc) = self.gc.take() else { return };
        match self
            .runtime
            .block_on(self.collect_page(gc.after.as_deref()))
        {
            Ok(after) => {
                gc.after = after;
                gc.next = (gc.after.is_some() || std::mem::take(&mut gc.rescan))
                    .then(|| Instant::now() + Duration::from_secs(1));
            }
            Err(error) => {
                eprintln!("checkpoint cleanup will retry: {error:#}");
                gc.next = Some(Instant::now() + Duration::from_secs(60));
            }
        }
        self.gc = Some(gc);
    }

    pub(super) async fn collect_page(&self, after: Option<&str>) -> Result<Option<String>> {
        ensure!(self.pending.is_none(), "checkpoint publication unresolved");
        let Some(remote) = &self.remote else {
            return Ok(None);
        };
        let prefix = self.key("chunks/");
        let live: HashSet<_> = remote.manifest.retained_chunks().collect();
        let page = self
            .client
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(&prefix)
            .set_start_after(after.map(str::to_owned))
            .max_keys(500)
            .send()
            .await
            .context("list checkpoint chunks")?;
        // A key cursor survives removal of the preceding page. Recompute the
        // live set every pass because a drain may publish between pages.
        let next = if page.is_truncated() == Some(true) {
            let last = page
                .contents()
                .last()
                .and_then(|o| o.key())
                .context("missing chunk cursor")?;
            ensure!(
                last.starts_with(&prefix) && after.is_none_or(|key| last > key),
                "invalid chunk cursor"
            );
            Some(last.to_owned())
        } else {
            None
        };
        let mut objects = Vec::new();
        for object in page.contents() {
            let Some(key) = object.key() else { continue };
            let Some(digest) = key.strip_prefix(&prefix) else {
                continue;
            };
            if digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && !live.contains(digest)
            {
                objects.push(ObjectIdentifier::builder().key(key).build()?);
            }
        }
        if !objects.is_empty() {
            let head = self
                .read_remote()
                .await?
                .context("missing checkpoint before cleanup")?;
            ensure!(
                head.etag == remote.etag && head.manifest == remote.manifest,
                "checkpoint changed before cleanup"
            );
            let count = objects.len();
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
                .await
                .context("delete obsolete checkpoint chunks")?;
            ensure!(
                result.errors().is_empty(),
                "failed to delete {} checkpoint chunks",
                result.errors().len()
            );
            println!("Removed {count} obsolete checkpoint chunks");
        }
        Ok(next)
    }
}
