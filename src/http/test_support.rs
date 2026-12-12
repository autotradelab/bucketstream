use super::{IngestRateLimit, State};
use crate::{
    archive::Archive,
    model::{Sequence, Sites, UnixSecond},
    reporting::service::ReportingService,
    site_manifest::Registry,
    spool::{self, Ingest, Submission},
    telemetry,
    visitor::DailyKey,
};
use actix_web::web;
use anyhow::Result;
use std::{fs, num::NonZeroU32, path::PathBuf, sync::Arc};
use tokio::sync::{Semaphore, mpsc};
use uuid::Uuid;

struct TestDirectory(PathBuf);

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct TestState {
    pub(crate) state: web::Data<State>,
    pub(crate) receiver: mpsc::Receiver<Submission>,
    _directory: TestDirectory,
}

impl TestState {
    pub(crate) fn new() -> Result<Self> {
        Self::configure(|_| Ok(()))
    }

    pub(super) fn configure(configure: impl FnOnce(&mut State) -> Result<()>) -> Result<Self> {
        let directory = TestDirectory(
            std::env::temp_dir().join(format!("bucketstream-http-{}", Uuid::new_v4())),
        );
        fs::create_dir(&directory.0)?;
        let spool_path = directory.0.join("pending.sqlite");
        let lake = duckdb::Connection::open_in_memory()?;
        lake.execute_batch("ATTACH ':memory:' AS archive")?;
        crate::archive::create_test_events(&lake)?;
        lake.execute_batch(
            "CREATE TABLE archive.ingest_commits (last_seq BIGINT);
             INSERT INTO archive.ingest_commits VALUES (0);",
        )?;
        lake.execute_batch(
            &concat!(
                include_str!("../archive/sql/schema/retention_schema.sql"),
                include_str!("../archive/sql/schema/recent_summary_schema.sql"),
                include_str!("../archive/sql/schema/recent_breakdown_schema.sql"),
            )
            .replace(" WITH (data_inlining_row_limit = 10)", ""),
        )?;
        spool::initialize(&spool_path, Sequence(0), &lake)?;
        let (ingest, receiver) = Ingest::test_channel(1);
        let mut state = State {
            report_cache: Default::default(),
            sites: Registry::for_test(
                Sites::from_bootstrap(br#"["one.test","two.test"]"#)?,
                "http://127.0.0.1:0",
            ),
            spool_path,
            readiness_slots: Arc::new(Semaphore::new(1)),
            ingest,
            ignore_ips: Vec::new(),
            cors_max_age: None,
            ingest_rate_limit: IngestRateLimit::new(0, NonZeroU32::MIN),
            archive: Arc::new(Archive::for_test(Some(lake))?),
            reporting: ReportingService::new(false),
            telemetry: telemetry::Collector::load(Default::default(), false, None, None)?,
            daily_visitor_key: Arc::new(DailyKey::load(&directory.0, UnixSecond::now())?),
            _process_lock: Arc::new(fs::File::create(directory.0.join("process.lock"))?),
        };
        configure(&mut state)?;
        Ok(Self {
            state: web::Data::new(state),
            receiver,
            _directory: directory,
        })
    }
}
