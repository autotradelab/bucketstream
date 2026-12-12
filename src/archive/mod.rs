//! Shared DuckLake handle and snapshot boundaries for the writer and reports.
mod connection;
mod ingest;
mod maintenance;
#[cfg(test)]
mod tests;
mod worker;

pub use connection::connect;
#[cfg(test)]
pub(crate) use connection::create_test_events;
pub use worker::start;

#[cfg(test)]
use crate::config::ArchiveTuning;
use crate::{config::ArchiveConfig, model::Sequence};
use anyhow::{Context, Result};
use duckdb::Connection;
#[cfg(test)]
use std::time::Duration;
use std::{
    path::PathBuf,
    sync::{Mutex, RwLock, RwLockReadGuard},
};

pub struct Archive {
    data_dir: PathBuf,
    config: ArchiveConfig,
    root: Mutex<Option<Connection>>,
    retention_commit: RwLock<()>,
}

impl Archive {
    #[cfg(test)]
    pub(crate) fn for_test(root: Option<Connection>) -> Result<Self> {
        Ok(Self {
            data_dir: PathBuf::new(),
            config: ArchiveConfig {
                tuning: ArchiveTuning::for_test(),
                data_path: url::Url::parse("s3://test/events/")?,
                endpoint: url::Url::parse("http://localhost:9000")?,
                url_style: "path",
                interval: Duration::from_secs(30),
                compaction_interval: None,
                retention_days: 0,
                history_retention_days: 0,
            },
            root: Mutex::new(root),
            retention_commit: RwLock::new(()),
        })
    }

    pub fn connection(&self) -> Result<Connection> {
        let mut root = self
            .root
            .lock()
            .map_err(|_| anyhow::anyhow!("archive connection lock poisoned"))?;
        if root.is_none() {
            *root = Some(connect(&self.data_dir, &self.config)?);
        }
        Ok(root
            .as_ref()
            .context("archive connection is not initialized")?
            .try_clone()?)
    }

    /// Pins report snapshots against retention commits; fails if the lock is poisoned.
    pub fn pin_retention(&self) -> Result<RwLockReadGuard<'_, ()>> {
        self.retention_commit
            .read()
            .map_err(|_| anyhow::anyhow!("retention lock poisoned"))
    }
}

pub fn watermark(connection: &Connection) -> duckdb::Result<Sequence> {
    connection.query_row(
        "SELECT coalesce(max(last_seq), 0) FROM archive.ingest_commits",
        [],
        |row| Ok(Sequence(row.get(0)?)),
    )
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Retention {
    pub before: i64,
    pub revision: i64,
}

pub fn retention(connection: &Connection) -> duckdb::Result<Retention> {
    connection.query_row(
        "SELECT coalesce(max(rolled_up_before), 0), coalesce(max(revision), 0)
         FROM archive.retention_state",
        [],
        |row| {
            Ok(Retention {
                before: row.get(0)?,
                revision: row.get(1)?,
            })
        },
    )
}
