//! Entry points for historical reports. Each read pins its snapshot before staging pending rows.
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow::Result;
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{Range, ReportSnapshot, ScopedReport, SiteScope};
use crate::{
    archive::Archive,
    breakdowns,
    config::{REPORT_QUERY_SLOTS, REPORT_QUEUE_CAPACITY, REPORT_QUEUE_TIMEOUT},
    spool,
};
pub use stats::Stats;
use stats::{Entry, prepare_stats};

mod stats;

pub struct ReportingService {
    approximate_visitors: bool,
    slots: Arc<Semaphore>,
    waiting: Semaphore,
    cache: Mutex<VecDeque<Entry>>,
}

#[derive(Clone, Copy)]
pub enum CacheStatus {
    Hit,
    Miss,
    Refresh,
}

impl CacheStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "HIT",
            Self::Miss => "MISS",
            Self::Refresh => "REFRESH",
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub struct Dashboard {
    pub stats: Stats,
    pub breakdowns: crate::breakdowns::Report,
}

impl ReportingService {
    pub fn new(approximate_visitors: bool) -> Self {
        Self {
            approximate_visitors,
            slots: Arc::new(Semaphore::new(REPORT_QUERY_SLOTS)),
            waiting: Semaphore::new(REPORT_QUEUE_CAPACITY),
            cache: Mutex::new(VecDeque::new()),
        }
    }

    pub fn slots_in_use(&self) -> usize {
        REPORT_QUERY_SLOTS - self.slots.available_permits()
    }

    pub fn try_report_slot(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.slots).try_acquire_owned().ok()
    }

    pub async fn acquire_report_slot(&self) -> Option<OwnedSemaphorePermit> {
        if let Some(slot) = self.try_report_slot() {
            return Some(slot);
        }

        // Bound the number of pending futures. Dropping this future also frees its queue place.
        let permit = if let Ok(_place) = self.waiting.try_acquire() {
            tokio::time::timeout(
                REPORT_QUEUE_TIMEOUT,
                Arc::clone(&self.slots).acquire_owned(),
            )
            .await
            .ok()
            .and_then(Result::ok)
        } else {
            None
        };
        if permit.is_none()
            && let Some(metrics) = crate::metrics::get()
        {
            metrics.report_rejections.inc();
        }
        permit
    }

    pub fn stats(
        &self,
        spool_path: &Path,
        archive: &Archive,
        scope: SiteScope,
        range: Range,
        refresh: bool,
    ) -> Result<(Stats, CacheStatus)> {
        with_snapshot(spool_path, archive, |snapshot, pending| {
            let scoped = snapshot.for_site(scope, range)?;
            let (key, tail) = prepare_stats(&scoped, &pending, "report_tail")?;
            pending.commit()?;
            self.compute(&scoped, key, tail, refresh)
        })
    }

    pub fn dashboard(
        &self,
        spool_path: &Path,
        archive: &Archive,
        scope: SiteScope,
        range: Range,
        refresh: bool,
        config: &crate::model::Site,
    ) -> Result<(Dashboard, CacheStatus)> {
        with_snapshot(spool_path, archive, |snapshot, pending| {
            let scoped = snapshot.for_site(scope, range)?;
            self.read_dashboard(&scoped, pending, refresh, config)
        })
    }

    fn read_dashboard(
        &self,
        scoped: &ScopedReport<'_>,
        pending: rusqlite::Transaction<'_>,
        refresh: bool,
        config: &crate::model::Site,
    ) -> Result<(Dashboard, CacheStatus)> {
        crate::breakdowns::stage_tail(scoped, &pending)?;
        pending.commit()?;
        let (key, tail) = stats::dashboard_stats(scoped)?;
        let (stats, status) =
            crate::metrics::operation("report_stats", || self.compute(scoped, key, tail, refresh))?;
        let breakdowns = crate::metrics::operation("report_breakdowns", || {
            crate::breakdowns::compute(
                scoped,
                &config.goals,
                &config.funnels,
                (
                    crate::breakdowns::Section::All,
                    crate::breakdowns::Measure::Visitors,
                ),
            )
        })?;
        Ok((Dashboard { stats, breakdowns }, status))
    }

    pub fn overview(
        &self,
        spool_path: &Path,
        archive: &Archive,
        sites: &[crate::model::Site],
        range: Range,
    ) -> Result<Vec<Stats>> {
        with_snapshot(spool_path, archive, |snapshot, pending| {
            self.read_overview(snapshot, pending, sites, range)
        })
    }

    fn read_overview(
        &self,
        snapshot: &ReportSnapshot<'_>,
        pending: rusqlite::Transaction<'_>,
        sites: &[crate::model::Site],
        range: Range,
    ) -> Result<Vec<Stats>> {
        let mut prepared = Vec::with_capacity(sites.len());
        // Stage every site's pending rows before letting go of the SQLite snapshot.
        // Keep the archive transaction open while computing the full response.
        for (index, site) in sites.iter().enumerate() {
            let scope = SiteScope::from_site(site);
            let scoped = snapshot.for_site(scope, range)?;
            let table = format!("overview_tail_{index}");
            let (key, tail) = prepare_stats(&scoped, &pending, &table)?;
            prepared.push((scoped, table, key, tail));
        }
        pending.commit()?;

        let mut reports = Vec::with_capacity(prepared.len());
        for (scoped, table, key, tail) in prepared {
            snapshot.lake.execute_batch(&format!(
                "CREATE TEMP VIEW report_tail AS SELECT * FROM {table}"
            ))?;
            let (report, _) = self.compute(&scoped, key, tail, false)?;
            snapshot
                .lake
                .execute_batch(&format!("DROP VIEW report_tail; DROP TABLE {table}"))?;
            reports.push(report);
        }
        Ok(reports)
    }

    pub fn breakdowns(
        spool_path: &Path,
        archive: &Archive,
        scope: SiteScope,
        range: Range,
        goals: &[crate::model::EventName],
        definitions: &[crate::funnels::Funnel],
        selection: (breakdowns::Section, breakdowns::Measure),
    ) -> Result<breakdowns::Report> {
        with_snapshot(spool_path, archive, |snapshot, pending| {
            let scoped = snapshot.for_site(scope, range)?;
            breakdowns::stage_tail(&scoped, &pending)?;
            pending.commit()?;
            breakdowns::compute(&scoped, goals, definitions, selection)
        })
    }
}

fn with_snapshot<T>(
    spool_path: &Path,
    archive: &Archive,
    read: impl FnOnce(&ReportSnapshot<'_>, rusqlite::Transaction<'_>) -> Result<T>,
) -> Result<T> {
    let mut lake = archive.connection()?;
    let mut local = spool::open(spool_path)?;
    let (snapshot, pending) = ReportSnapshot::pin(archive, &mut lake, &mut local)?;
    let report = read(&snapshot, pending)?;
    snapshot.lake.commit()?;
    Ok(report)
}
