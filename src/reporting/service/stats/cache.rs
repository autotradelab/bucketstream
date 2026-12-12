use super::{Aggregate, CacheStatus, ReportingService, query_archive};
use crate::{
    config::{ARCHIVE_CACHE_CAPACITY, ARCHIVE_CACHE_TTL, MAX_CACHED_GROUPS},
    model::{Hostname, Sequence, SiteId},
    reporting::Range,
};
use anyhow::Result;
use std::{sync::Arc, time::Instant};

pub(super) struct ArchivedRows {
    pub(super) counts: Arc<[Aggregate]>,
}

#[derive(PartialEq, Eq)]
pub(in crate::reporting::service) struct CacheKey {
    pub(super) site: SiteId,
    pub(super) hosts: Vec<Hostname>,
    pub(super) range: Range,
    pub(super) archived_through: Sequence,
    pub(super) retention_revision: i64,
    pub(super) summary_after: i64,
    pub(super) summary_first_seq: Option<i64>,
    pub(super) rolled_up: bool,
}

pub(in crate::reporting::service) struct Entry {
    key: CacheKey,
    rows: Arc<ArchivedRows>,
    written: Instant,
}

impl CacheKey {
    pub(super) fn from_snapshot(snapshot: &crate::reporting::ScopedReport<'_>) -> Result<Self> {
        Ok(Self {
            site: snapshot.scope.site.clone(),
            hosts: snapshot.scope.hosts.clone(),
            range: snapshot.range,
            archived_through: snapshot.watermark,
            retention_revision: snapshot.retention.revision,
            summary_after: snapshot.retention.before,
            summary_first_seq: snapshot.summary_first_seq()?,
            rolled_up: snapshot.rolled_up,
        })
    }
}

impl ReportingService {
    pub(super) fn archive_counts(
        &self,
        lake_snapshot: &duckdb::Connection,
        key: &CacheKey,
        refresh: bool,
    ) -> Result<(Arc<ArchivedRows>, CacheStatus)> {
        let cached = if refresh { None } else { self.cached(key) };
        let (archived, status) = if let Some(rows) = cached {
            (rows, CacheStatus::Hit)
        } else {
            let rows = query_archive(lake_snapshot, key)?;
            let status = if refresh {
                CacheStatus::Refresh
            } else {
                CacheStatus::Miss
            };
            (rows, status)
        };
        if let Some(metrics) = crate::metrics::get() {
            metrics
                .cache
                .with_label_values(&[match status {
                    CacheStatus::Hit => "hit",
                    CacheStatus::Miss => "miss",
                    CacheStatus::Refresh => "refresh",
                }])
                .inc();
        }

        Ok((archived, status))
    }

    pub(super) fn cached(&self, key: &CacheKey) -> Option<Arc<ArchivedRows>> {
        let mut cache = self.cache.lock().ok()?;
        cache.retain(|entry| entry.written.elapsed() < ARCHIVE_CACHE_TTL);
        let index = cache.iter().position(|entry| &entry.key == key)?;
        let entry = cache.remove(index)?;
        let rows = Arc::clone(&entry.rows);
        cache.push_back(entry);
        Some(rows)
    }

    pub(super) fn store(&self, key: CacheKey, rows: Arc<ArchivedRows>) {
        if rows.counts.len() > MAX_CACHED_GROUPS {
            return;
        }
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        cache.retain(|entry| entry.key != key && entry.written.elapsed() < ARCHIVE_CACHE_TTL);
        if cache.len() == ARCHIVE_CACHE_CAPACITY {
            cache.pop_front();
        }
        cache.push_back(Entry {
            key,
            rows,
            written: Instant::now(),
        });
    }
}
