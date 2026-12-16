//! Schedule bounded drains and maintenance, giving shutdown priority between passes.
use super::{
    Archive,
    ingest::drain_pending,
    maintenance::{clean_retention_files, compact, compaction_delay, retain_day},
    watermark,
};
use crate::{
    catalog_checkpoint::CatalogCheckpoint,
    config::{ArchiveConfig, UTC_DAY_SECONDS},
    model::UnixSecond,
    spool,
};
use anyhow::{Context, Result};
use duckdb::Connection;
use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, mpsc},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

enum Command {
    BatchReady,
    Shutdown(oneshot::Receiver<()>),
}

pub fn start(
    data_dir: PathBuf,
    spool_path: PathBuf,
    config: ArchiveConfig,
    process_lock: Arc<File>,
    connection: Connection,
    mut checkpoint: Option<CatalogCheckpoint>,
) -> Result<(Arc<Archive>, Shutdown)> {
    let archive = Arc::new(Archive {
        data_dir,
        config,
        root: Mutex::new(Some(connection)),
        retention_commit: RwLock::new(()),
    });
    let writer = Arc::clone(&archive);
    let (sender, commands) = mpsc::channel();
    let (done, finished) = oneshot::channel();
    thread::Builder::new()
        .name("ducklake-archive".into())
        .spawn(move || {
            let _process_lock = process_lock;
            let mut lake = None;
            let Some(spool_drained) =
                run_until_shutdown(&writer, &spool_path, &commands, &mut lake, &mut checkpoint)
            else {
                return;
            };
            let result = crate::metrics::operation("archive_drain", || -> Result<()> {
                spool_drained
                    .blocking_recv()
                    .context("SQLite spool writer stopped")?;
                let local = spool::open(&spool_path)?;
                let pending: bool =
                    local
                        .query_row("SELECT EXISTS(SELECT 1 FROM pending)", [], |row| row.get(0))?;
                if pending {
                    drain_pending(
                        &local,
                        open_writer(&writer, &mut lake)?,
                        &mut checkpoint,
                        writer.config.tuning.batch_size,
                    )?;
                }
                Ok(())
            });
            drop(lake);
            let _ = done.send(result);
        })?;
    let threshold = i64::from(archive.config.tuning.batch_size);
    Ok((
        archive,
        Shutdown {
            sender,
            finished,
            threshold,
        },
    ))
}

// A disconnected command channel has no final drain to acknowledge.
fn run_until_shutdown(
    writer: &Archive,
    spool_path: &std::path::Path,
    commands: &mpsc::Receiver<Command>,
    lake: &mut Option<Connection>,
    checkpoint: &mut Option<CatalogCheckpoint>,
) -> Option<oneshot::Receiver<()>> {
    let maintenance_enabled = archive_maintenance_enabled(&writer.config);
    let mut last_compaction = Instant::now();
    let mut catching_up = false;
    let tuning = writer.config.tuning;
    let threshold = i64::from(tuning.batch_size);
    let mut schedule = FlushSchedule {
        next: Instant::now() + first_drain_delay(spool_path, writer.config.interval, threshold),
        retrying: false,
    };
    // Consume size notifications between expensive operations, giving any
    // queued shutdown priority even when a batch became ready first.
    macro_rules! check_commands {
        ($wait:expr) => {{
            let mut wait = $wait;
            loop {
                match commands.recv_timeout(wait) {
                    Ok(Command::Shutdown(drained)) => return Some(drained),
                    Ok(Command::BatchReady) => schedule.batch_ready(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                }
                wait = Duration::ZERO;
            }
        }};
    }
    let mut retention = DailyTask::new();
    let mut cleanup = DailyTask::new();
    loop {
        // A long archive interval must not stall either maintenance task.
        let wait = worker_wait(
            schedule.next.saturating_duration_since(Instant::now()),
            maintenance_enabled,
        );
        let gc = checkpoint.as_ref().and_then(CatalogCheckpoint::gc_wait);
        check_commands!(gc.map_or(wait, |delay| wait.min(delay)));
        if Instant::now() >= schedule.next {
            schedule.next = Instant::now() + writer.config.interval;
            let result = crate::metrics::operation("archive_drain", || -> Result<bool> {
                let local = spool::open(spool_path)?;
                let lake = open_writer(writer, lake)?;
                drain_pending(&local, lake, checkpoint, tuning.batch_size)?;
                // New commits can keep the backlog above the threshold throughout
                // a bounded pass, without another crossing to wake the worker.
                Ok(spool::pending_count(&local)? >= threshold)
            });
            schedule.retrying = result.is_err();
            match result {
                Ok(true) => schedule.batch_ready(),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("archive will retry: {error:#}");
                    *lake = None;
                    schedule.next = schedule.next.min(Instant::now() + Duration::from_secs(60));
                }
            }
        }
        check_commands!(Duration::ZERO);
        let utc_day = UnixSecond::now().0.div_euclid(UTC_DAY_SECONDS) * UTC_DAY_SECONDS;
        let cutoff = |days| (days > 0).then(|| utc_day - i64::from(days) * UTC_DAY_SECONDS);
        let rollup_before = cutoff(writer.config.retention_days);
        let discard_before = cutoff(writer.config.history_retention_days);
        // One day per pass bounds catch-up work between drain and shutdown checks.
        if (rollup_before.is_some() || discard_before.is_some()) && retention.due(utc_day) {
            let result = crate::metrics::operation("archive_retention", || -> Result<bool> {
                let connection = open_writer(writer, lake)?;
                let retained = retain_day(
                    connection,
                    rollup_before,
                    discard_before,
                    &writer.retention_commit,
                )?;
                if retained && let Some(checkpoint) = checkpoint.as_mut() {
                    checkpoint.sync(connection, watermark(connection)?)?;
                }
                Ok(retained)
            });
            match result {
                Ok(true) => {}
                Ok(false) => retention.done(utc_day),
                Err(error) => {
                    eprintln!("archive retention will retry: {error:#}");
                    retention.retry();
                    *lake = None;
                }
            }
        }
        if maintenance_enabled && cleanup.due(utc_day) {
            check_commands!(Duration::ZERO);
            match crate::metrics::operation("archive_cleanup", || {
                clean_retention_files(open_writer(writer, lake)?, checkpoint.as_mut())
            }) {
                Ok(()) => cleanup.done(utc_day),
                Err(error) => {
                    eprintln!("archive file cleanup will retry: {error:#}");
                    cleanup.retry();
                    *lake = None;
                }
            }
        }
        if let Some(connection) = lake.as_ref()
            && writer.config.compaction_interval.is_some_and(|interval| {
                last_compaction.elapsed() >= compaction_delay(interval, catching_up)
            })
        {
            check_commands!(Duration::ZERO);
            if let Err(error) = crate::metrics::operation("archive_compact", || -> Result<()> {
                catching_up = compact(connection, tuning)?;
                if let Some(checkpoint) = checkpoint.as_mut() {
                    checkpoint.sync(connection, watermark(connection)?)?;
                }
                Ok(())
            }) {
                eprintln!("archive compaction will retry: {error:#}");
                catching_up = false;
                *lake = None;
            }
            last_compaction = Instant::now();
        }
        check_commands!(Duration::ZERO);
        if let Some(checkpoint) = checkpoint {
            checkpoint.collect_if_due();
        }
    }
}

struct FlushSchedule {
    next: Instant,
    retrying: bool,
}

impl FlushSchedule {
    fn batch_ready(&mut self) {
        if !self.retrying {
            self.next = Instant::now();
        }
    }
}

fn first_drain_delay(spool_path: &std::path::Path, interval: Duration, threshold: i64) -> Duration {
    if spool::below_limit(spool_path, threshold).unwrap_or(false) {
        interval
    } else {
        Duration::ZERO
    }
}

pub(super) fn worker_wait(until_flush: Duration, maintenance_enabled: bool) -> Duration {
    if maintenance_enabled {
        until_flush.min(Duration::from_secs(60))
    } else {
        until_flush
    }
}

pub(super) struct DailyTask {
    completed: Option<i64>,
    next_attempt: Instant,
}

impl DailyTask {
    pub(super) fn new() -> Self {
        Self {
            completed: None,
            next_attempt: Instant::now(),
        }
    }

    pub(super) fn due(&self, day: i64) -> bool {
        self.completed.is_none_or(|last| day > last) && Instant::now() >= self.next_attempt
    }

    pub(super) fn done(&mut self, day: i64) {
        self.completed = Some(day);
    }

    pub(super) fn retry(&mut self) {
        self.next_attempt = Instant::now() + Duration::from_secs(900);
    }
}

pub(super) fn archive_maintenance_enabled(config: &ArchiveConfig) -> bool {
    config.retention_days > 0
        || config.history_retention_days > 0
        || config.compaction_interval.is_some()
}

pub struct Shutdown {
    sender: mpsc::Sender<Command>,
    threshold: i64,
    finished: oneshot::Receiver<Result<()>>,
}

impl Shutdown {
    pub fn batch_trigger(&self) -> impl Fn(i64, i64) + Send + 'static {
        let commands = self.sender.clone();
        let threshold = self.threshold;
        move |before, after| {
            if before < threshold && after >= threshold {
                let _ = commands.send(Command::BatchReady);
            }
        }
    }

    pub async fn flush(self, spool_drained: oneshot::Receiver<()>) -> Result<()> {
        self.sender
            .send(Command::Shutdown(spool_drained))
            .context("archive worker stopped")?;
        self.finished
            .await
            .context("archive worker stopped during flush")?
    }
}

fn open_writer<'a>(
    archive: &Archive,
    lake: &'a mut Option<Connection>,
) -> Result<&'a mut Connection> {
    if lake.is_none() {
        *lake = Some(archive.connection()?);
    }
    lake.as_mut().context("archive writer is not initialized")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_crossings_wake_once_and_respect_retry_deadlines() {
        let (sender, commands) = mpsc::channel();
        let (_, finished) = oneshot::channel();
        let shutdown = Shutdown {
            sender,
            threshold: 10,
            finished,
        };
        let notify = shutdown.batch_trigger();
        notify(0, 9);
        notify(9, 9);
        assert!(commands.try_recv().is_err());
        notify(9, 12);
        notify(12, 15);
        assert!(matches!(commands.try_recv(), Ok(Command::BatchReady)));
        assert!(commands.try_recv().is_err());

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut schedule = FlushSchedule {
            next: deadline,
            retrying: true,
        };
        schedule.batch_ready();
        assert_eq!(schedule.next, deadline);
        schedule.retrying = false;
        schedule.batch_ready();
        assert!(schedule.next <= Instant::now());
    }

    #[tokio::test]
    async fn shutdown_reports_archive_drain_failure() -> Result<()> {
        let (sender, commands) = mpsc::channel();
        let (done, finished) = oneshot::channel();
        let shutdown = Shutdown {
            sender,
            threshold: 10,
            finished,
        };
        let (spool_done, spool_drained) = oneshot::channel();
        let worker = async {
            let Command::Shutdown(wait_for_spool) = commands.try_recv()? else {
                anyhow::bail!("expected an archive shutdown command");
            };
            spool_done.send(()).unwrap();
            wait_for_spool.await?;
            done.send(Err(anyhow::anyhow!("could not publish checkpoint")))
                .unwrap();
            Ok(())
        };
        let (flush, worker_run) = tokio::join!(biased; shutdown.flush(spool_drained), worker);
        worker_run?;
        assert_eq!(
            flush.unwrap_err().to_string(),
            "could not publish checkpoint"
        );
        Ok(())
    }
}
