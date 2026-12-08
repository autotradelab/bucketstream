//! Optional process-wide operational metrics. Labels never contain visitor or site data.

use std::{
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};

use actix_web::{
    Error, HttpResponse,
    body::MessageBody,
    dev::{ServiceRequest, ServiceResponse},
    middleware::Next,
    web,
};
use anyhow::{Context, Result};
use prometheus::{
    Encoder, HistogramOpts, HistogramVec, IntCounter, IntCounterVec, IntGauge, IntGaugeVec, Opts,
    Registry, TextEncoder,
};

use crate::{config, http::State, model::UnixSecond};

static METRICS: OnceLock<Metrics> = OnceLock::new();

pub struct Metrics {
    registry: Registry,
    http_requests: IntCounterVec,
    http_duration: HistogramVec,
    http_in_flight: IntGaugeVec,
    pub ingest: IntCounterVec,
    pub cache: IntCounterVec,
    pub report_rejections: IntCounter,
    pub report_evictions: IntCounter,
    pub report_queue_wait: prometheus::Histogram,
    report_sql: HistogramVec,
    operations: HistogramVec,
    pub archived_events: IntCounter,
    pub archive_last_success: IntGauge,
    pub s3_requests: IntCounterVec,
    pub s3_duration: HistogramVec,
    pending: IntGauge,
    oldest: IntGauge,
    spool_bytes: IntGauge,
    snapshot_success: IntGauge,
    queue: IntGauge,
    report_slots: IntGauge,
}

impl Metrics {
    fn new() -> Result<Self> {
        let registry = Registry::new_custom(Some("bucketstream".into()), None)?;
        macro_rules! register {
            ($metric:expr) => {{
                let metric = $metric?;
                registry.register(Box::new(metric.clone()))?;
                metric
            }};
        }
        let http_requests = register!(IntCounterVec::new(
            Opts::new(
                "http_requests_total",
                "Completed HTTP requests, excluding metrics scrapes."
            ),
            &["listener", "route", "method", "status"]
        ));
        let http_duration = register!(HistogramVec::new(
            HistogramOpts::new(
                "http_request_duration_seconds",
                "Time until the HTTP response headers are ready."
            )
            .buckets(vec![
                0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1., 2.5, 5., 10., 30., 60.
            ]),
            &["listener", "route", "method"]
        ));
        let http_in_flight = register!(IntGaugeVec::new(
            Opts::new(
                "http_requests_in_flight",
                "HTTP requests awaiting a response."
            ),
            &["listener"]
        ));
        let ingest = register!(IntCounterVec::new(
            Opts::new(
                "ingest_events_total",
                "Ingestion outcomes after admission or durable commit."
            ),
            &["outcome"]
        ));
        for outcome in [
            "stored",
            "duplicate",
            "conflict",
            "spool_full",
            "queue_full",
            "unavailable",
            "commit_error",
        ] {
            ingest.with_label_values(&[outcome]);
        }
        let cache = register!(IntCounterVec::new(
            Opts::new(
                "report_cache_total",
                "Historical stats archive cache outcomes; breakdowns bypass this cache."
            ),
            &["outcome"]
        ));
        for outcome in ["hit", "miss", "refresh"] {
            cache.with_label_values(&[outcome]);
        }
        let report_rejections = register!(IntCounter::new(
            "report_capacity_rejections_total",
            "Historical requests rejected because the report queue was full or the wait timed out."
        ));
        let report_evictions = register!(IntCounter::new(
            "report_cache_evictions_total",
            "Completed report entries evicted at capacity."
        ));
        let report_queue_wait = register!(prometheus::Histogram::with_opts(
            HistogramOpts::new(
                "report_queue_wait_seconds",
                "Time spent acquiring a query slot, including unsuccessful attempts."
            )
            .buckets(vec![0.001, 0.01, 0.05, 0.1, 0.5, 1.0, 2.0, 5.0])
        ));
        let report_sql = register!(HistogramVec::new(
            HistogramOpts::new("report_sql_duration_seconds", "Wall time in the DuckDB report aggregation phase after pending events have been staged, including row decoding.")
                .buckets(vec![0.001,0.01,0.05,0.1,0.25,0.5,1.0,2.0,5.0,15.0,60.0]),
            &["report"]
        ));
        for report in ["stats", "breakdowns"] {
            report_sql.with_label_values(&[report]);
        }
        let operations = register!(HistogramVec::new(
            HistogramOpts::new(
                "operation_duration_seconds",
                "Storage operation attempts, including failures; drain attempts can be idle."
            )
            .buckets(vec![
                0.001, 0.01, 0.1, 0.5, 1., 5., 15., 30., 60., 120., 300.
            ]),
            &["operation", "result"]
        ));
        for operation in [
            "spool_commit",
            "archive_drain",
            "archive_flush",
            "archive_compact",
            "archive_retention",
            "archive_cleanup",
            "report_stats",
            "report_breakdowns",
        ] {
            for result in ["success", "error"] {
                operations.with_label_values(&[operation, result]);
            }
        }
        let archived_events = register!(IntCounter::new(
            "archive_events_total",
            "Events in acknowledged DuckLake batch commits; recovered uncertain commits may not be counted."
        ));
        let archive_last_success = register!(IntGauge::new(
            "archive_last_success_timestamp_seconds",
            "Unix timestamp of the last acknowledged nonempty archive commit; zero until the first commit."
        ));
        let s3_requests = register!(IntCounterVec::new(
            Opts::new(
                "s3_manifest_requests_total",
                "Completed SDK manifest calls by final status; excludes SDK internal retries and DuckDB storage requests."
            ),
            &["operation", "status"]
        ));
        let s3_duration = register!(HistogramVec::new(HistogramOpts::new("s3_manifest_request_duration_seconds", "Manifest SDK call latency including internal retries, excluding GET body consumption.").buckets(vec![0.01, 0.05, 0.1, 0.5, 1., 5., 15., 30., 60.]), &["operation"]));
        let pending = register!(IntGauge::new(
            "spool_pending_events",
            "Durable events awaiting archive reclamation."
        ));
        let oldest = register!(IntGauge::new(
            "spool_oldest_pending_age_seconds",
            "Age of the oldest pending event; zero for an empty spool."
        ));
        let spool_bytes = register!(IntGauge::new(
            "spool_disk_bytes",
            "SQLite spool, WAL and shared-memory file sizes; excludes archive catalog and extensions."
        ));
        let snapshot_success = register!(IntGauge::new(
            "spool_snapshot_success",
            "Whether this scrape successfully read the spool; spool gauges retain previous values on failure."
        ));
        let queue = register!(IntGauge::new(
            "ingest_queue_events",
            "Submissions waiting in the memory channel; excludes the batch being committed."
        ));
        let report_slots = register!(IntGauge::new(
            "report_slots_in_use",
            "Occupied historical report query slots."
        ));
        for (name, help, value) in [
            (
                "spool_capacity_events",
                "Maximum pending durable events.",
                config::MAX_PENDING_EVENTS,
            ),
            (
                "ingest_queue_capacity_events",
                "Maximum submissions in the memory channel.",
                config::INGEST_QUEUE_CAPACITY as i64,
            ),
            (
                "report_slots_capacity",
                "Maximum concurrent historical report queries.",
                config::REPORT_QUERY_SLOTS as i64,
            ),
        ] {
            let gauge = register!(IntGauge::new(name, help));
            gauge.set(value);
        }
        Ok(Self {
            registry,
            http_requests,
            http_duration,
            http_in_flight,
            ingest,
            cache,
            report_rejections,
            report_evictions,
            report_queue_wait,
            report_sql,
            operations,
            archived_events,
            archive_last_success,
            s3_requests,
            s3_duration,
            pending,
            oldest,
            spool_bytes,
            snapshot_success,
            queue,
            report_slots,
        })
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        TextEncoder::new().encode(&self.registry.gather(), &mut output)?;
        Ok(output)
    }

    fn snapshot(&self, snapshot: SpoolSnapshot) {
        self.pending.set(snapshot.pending);
        self.oldest.set(snapshot.oldest_age);
        self.spool_bytes.set(snapshot.bytes);
        self.snapshot_success.set(1);
    }
}

pub fn init() -> Result<()> {
    METRICS
        .set(Metrics::new()?)
        .map_err(|_| anyhow::anyhow!("metrics already initialized"))
}

pub fn get() -> Option<&'static Metrics> {
    METRICS.get()
}

pub fn report_sql_timer(report: &'static str) -> Option<prometheus::HistogramTimer> {
    get().map(|metrics| {
        metrics
            .report_sql
            .with_label_values(&[report])
            .start_timer()
    })
}

pub fn ingest(outcome: &str) {
    if let Some(metrics) = get() {
        metrics.ingest.with_label_values(&[outcome]).inc();
    }
}

/// Measures a whole operation, preserving the result and counting failed attempts too.
pub fn operation<T, E>(name: &str, run: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let Some(metrics) = get() else {
        return run();
    };
    let started = Instant::now();
    let result = run();
    metrics
        .operations
        .with_label_values(&[name, if result.is_ok() { "success" } else { "error" }])
        .observe(started.elapsed().as_secs_f64());
    result
}

pub fn manifest(operation: &str, status: Option<u16>, started: Instant) {
    if let Some(metrics) = get() {
        let status = status.map_or_else(|| "transport_error".into(), |status| status.to_string());
        metrics
            .s3_requests
            .with_label_values(&[operation, &status])
            .inc();
        metrics
            .s3_duration
            .with_label_values(&[operation])
            .observe(started.elapsed().as_secs_f64());
    }
}

struct InFlight(prometheus::IntGauge);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.dec();
    }
}

pub async fn http(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
    listener: &'static str,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let Some(metrics) = get() else {
        return next.call(req).await;
    };
    let gauge = metrics.http_in_flight.with_label_values(&[listener]);
    gauge.inc();
    let _in_flight = InFlight(gauge);
    let started = Instant::now();
    let method = match req.method().as_str() {
        "GET" => "GET",
        "POST" => "POST",
        "OPTIONS" => "OPTIONS",
        "HEAD" => "HEAD",
        "PUT" => "PUT",
        "DELETE" => "DELETE",
        "PATCH" => "PATCH",
        _ => "OTHER",
    };
    let result = next.call(req).await;
    // Read the matched pattern from the response: cloning the request before routing
    // would prevent Actix from mutating its route match information.
    let (route, status) = match &result {
        Ok(response) => (
            response
                .request()
                .match_pattern()
                .unwrap_or_else(|| "unmatched".into()),
            response.status(),
        ),
        Err(error) => ("unmatched".into(), error.as_response_error().status_code()),
    };
    let status = status.as_u16().to_string();
    metrics
        .http_requests
        .with_label_values(&[listener, &route, method, &status])
        .inc();
    metrics
        .http_duration
        .with_label_values(&[listener, &route, method])
        .observe(started.elapsed().as_secs_f64());
    result
}

#[derive(Debug)]
struct SpoolSnapshot {
    pending: i64,
    oldest_age: i64,
    bytes: i64,
}

fn spool_snapshot(path: &Path, now: i64) -> Result<SpoolSnapshot> {
    // Never create a missing database or wait behind writes for the normal 5-second timeout.
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(100))?;
    let (pending, oldest): (i64, Option<i64>) = db.query_row(
        "SELECT count(*), min(received_second) FROM pending",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut bytes = 0;
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_os_string();
        file.push(suffix);
        match std::fs::metadata(file) {
            Ok(metadata) => {
                bytes += i64::try_from(metadata.len()).context("spool file is too large")?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !suffix.is_empty() => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(SpoolSnapshot {
        pending,
        oldest_age: oldest.map_or(0, |oldest| now.saturating_sub(oldest).max(0)),
        bytes,
    })
}

pub async fn scrape(state: web::Data<State>) -> Result<HttpResponse, Error> {
    let Some(metrics) = get() else {
        return Ok(HttpResponse::NotFound().finish());
    };
    metrics.queue.set(state.ingest.queued() as i64);
    metrics
        .report_slots
        .set(state.reporting.slots_in_use() as i64);
    let path = state.spool_path.clone();
    match web::block(move || spool_snapshot(&path, UnixSecond::now().0)).await {
        Ok(Ok(snapshot)) => metrics.snapshot(snapshot),
        result => {
            metrics.snapshot_success.set(0);
            eprintln!("metrics spool snapshot failed: {result:?}");
        }
    }
    let body = metrics
        .encode()
        .map_err(actix_web::error::ErrorInternalServerError)?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .content_type("text/plain; version=0.0.4; charset=utf-8")
        .body(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_prometheus_histograms_counters_and_capacities() -> Result<()> {
        let metrics = Metrics::new()?;
        metrics
            .http_requests
            .with_label_values(&["collector", "/api/event", "POST", "202"])
            .inc();
        metrics
            .http_duration
            .with_label_values(&["collector", "/api/event", "POST"])
            .observe(0.02);
        let output = String::from_utf8(metrics.encode()?)?;
        assert!(output.contains("bucketstream_http_requests_total{listener=\"collector\",method=\"POST\",route=\"/api/event\",status=\"202\"} 1"));
        assert!(output.contains("bucketstream_http_request_duration_seconds_bucket"));
        assert!(output.contains("bucketstream_spool_capacity_events 100000"));
        assert!(output.contains("bucketstream_ingest_events_total{outcome=\"queue_full\"} 0"));
        Ok(())
    }

    #[actix_web::test]
    async fn http_metrics_bound_labels_and_record_error_responses() -> Result<()> {
        use actix_web::{App, test};
        init()?;
        let app = test::init_service(
            App::new()
                .route(
                    "/reports/{site}",
                    web::get().to(|| async { HttpResponse::BadRequest().finish() }),
                )
                .wrap(actix_web::middleware::from_fn(|req, next| {
                    http(req, next, "dashboard")
                })),
        )
        .await;
        for path in ["/reports/private-site-123", "/unrecognized-private-path"] {
            let response =
                test::call_service(&app, test::TestRequest::get().uri(path).to_request()).await;
            assert!(response.status().is_client_error());
        }
        let failure: Result<(), &str> = operation("test_failure", || Err("failed"));
        assert!(failure.is_err());
        let metrics = get().context("metrics initialized")?;
        let output = String::from_utf8(metrics.encode()?)?;
        assert!(output.contains("route=\"/reports/{site}\",status=\"400\""));
        assert!(output.contains("route=\"unmatched\",status=\"404\""));
        assert!(output.contains("operation=\"test_failure\",result=\"error\""));
        assert!(!output.contains("private-site-123"));
        assert!(!output.contains("unrecognized-private-path"));
        assert_eq!(
            metrics
                .http_in_flight
                .with_label_values(&["dashboard"])
                .get(),
            0
        );
        Ok(())
    }

    #[test]
    fn spool_snapshot_tracks_backlog_age_and_does_not_create_missing_files() -> Result<()> {
        let path = std::env::temp_dir().join(format!(
            "bucketstream-metrics-{}.sqlite",
            uuid::Uuid::new_v4()
        ));
        assert!(spool_snapshot(&path, 100).is_err());
        assert!(!path.exists());
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE pending(received_second INTEGER); INSERT INTO pending VALUES (20), (40);",
        )?;
        let snapshot = spool_snapshot(&path, 100)?;
        assert_eq!((snapshot.pending, snapshot.oldest_age), (2, 80));
        assert!(snapshot.bytes > 0);
        db.execute("DELETE FROM pending", [])?;
        assert_eq!(spool_snapshot(&path, 100)?.oldest_age, 0);
        drop(db);
        std::fs::remove_file(path)?;
        Ok(())
    }
}
