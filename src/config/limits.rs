use std::time::Duration;

// HTTP listeners and event inputs
pub const HTTP_MAX_BLOCKING_THREADS_PER_WORKER: usize = 4;
pub const HTTP_SHUTDOWN_SECONDS: u64 = 5;
pub const COLLECTOR_KEEP_ALIVE: Duration = Duration::from_secs(5);
pub const RETRY_AFTER_SECONDS: &str = "1";
pub const TRACKER_CACHE_CONTROL: &str = "public, max-age=3600";
pub const MAX_JSON_BODY_BYTES: usize = 16 * 1024;
pub const MAX_PAGE_PATH_BYTES: usize = 2_048;
pub const MAX_USER_AGENT_BYTES: usize = 1_024;
pub const USER_AGENT_CACHE_CAPACITY: usize = 1_024;

pub const MAX_EVENT_NAME_BYTES: usize = 100;
pub const MAX_TELEMETRY_LABEL_BYTES: usize = 120;

// Local storage and ingest
pub const DATA_LOCK_FILE: &str = "bucketstream.lock";
pub const SPOOL_FILE: &str = "spool.sqlite";
pub const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_PENDING_EVENTS: i64 = 100_000;
pub const INGEST_QUEUE_CAPACITY: usize = 2_048;
pub const SPOOL_COMMIT_BATCH_SIZE: usize = 256;
pub const SPOOL_BATCH_DELAY: Duration = Duration::from_millis(2);
pub const REALTIME_WINDOW_SECONDS: i64 = 300;
pub const SESSION_IDLE_SECONDS: i64 = 30 * 60;
pub const VISITOR_KEY_FILE: &str = "visitor-key";
pub const COLLECTOR_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);

// Archive
pub const DUCKDB_EXTENSIONS_DIR: &str = "extensions";
pub const DUCKLAKE_CATALOG_FILE: &str = "catalog.duckdb";
pub const UTC_DAY_SECONDS: i64 = 86_400;

// Site manifest
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const ADMIN_WRITE_SLOTS: usize = 8;
pub const ADMIN_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const MANIFEST_OPEN_TIMEOUT: Duration = Duration::from_secs(30);
pub const MANIFEST_UPDATE_TIMEOUT: Duration = Duration::from_secs(15);
pub const MANIFEST_UPDATE_ATTEMPTS: usize = 3;
pub const MANIFEST_CONFLICT_RETRY_DELAY: Duration = Duration::from_millis(100);

// Historical reports
pub const ARCHIVE_CACHE_TTL: Duration = Duration::from_secs(30);
pub const ARCHIVE_CACHE_CAPACITY: usize = 64;
pub const MAX_CACHED_GROUPS: usize = 2_048;
pub const REPORT_QUERY_SLOTS: usize = 2;
pub const REPORT_QUEUE_CAPACITY: usize = 8;
pub const REPORT_QUEUE_TIMEOUT: Duration = Duration::from_secs(2);
pub const MAX_HOURLY_REPORT_DAYS: i64 = 31;
pub const MAX_DAILY_REPORT_DAYS: i64 = 366;
pub const BREAKDOWN_RANK_LIMIT: i64 = 100;
