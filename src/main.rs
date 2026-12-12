mod archive;
mod breakdowns;
mod catalog_checkpoint;
mod client_ip;
mod config;
mod disk_cache;
mod funnels;
mod ga4_sources;
mod geography;
mod http;
mod metrics;
mod model;
mod referrers;
mod reporting;
mod site_manifest;
mod sketch;
mod spool;
mod telemetry;
mod user_agents;
mod visitor;

use std::{
    env, fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream},
    sync::Arc,
    time::Duration,
};

use actix_files::Files;
use actix_web::{App, HttpServer, web};
use anyhow::{Context, Result, ensure};
use config::Config;
use http::State;
use model::UnixSecond;

fn healthcheck() -> Result<()> {
    let mut address = config::collector_bind()?;
    match address.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => address.set_ip(Ipv4Addr::LOCALHOST.into()),
        IpAddr::V6(ip) if ip.is_unspecified() => address.set_ip(Ipv6Addr::LOCALHOST.into()),
        _ => {}
    }
    let timeout = Duration::from_secs(2);
    let mut connection =
        TcpStream::connect_timeout(&address, timeout).context("connect to the collector")?;
    connection.set_read_timeout(Some(timeout))?;
    connection.set_write_timeout(Some(timeout))?;
    connection
        .write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut status = [0; b"HTTP/1.1 204 ".len()];
    connection
        .read_exact(&mut status)
        .context("read collector readiness response")?;
    ensure!(&status == b"HTTP/1.1 204 ", "collector is not ready");
    Ok(())
}

fn shutdown_signal() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    Ok(async move {
        #[cfg(unix)]
        tokio::select! {
            _ = terminate.recv() => Ok(()),
            result = tokio::signal::ctrl_c() => result,
        }
        #[cfg(not(unix))]
        tokio::signal::ctrl_c().await
    })
}

fn main() -> Result<()> {
    if env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "healthcheck")
    {
        return healthcheck();
    }
    serve()
}

#[actix_web::main]
async fn serve() -> Result<()> {
    let config = Config::load()?;
    let signal = shutdown_signal()?;
    if config.metrics_bind.is_some() {
        metrics::init()?;
    }
    let telemetry = telemetry::Collector::load(
        config.proxy,
        config.skip_location_headers,
        config.geo_database_path.as_deref(),
        config.ga4_source_categories.as_deref(),
    )?;
    let sites = config
        .site_manifest
        .open(&config.archive.endpoint, config.archive.url_style)
        .await?;
    fs::create_dir_all(&config.data_dir)
        .with_context(|| format!("create BUCKETSTREAM_DATA_DIR {}", config.data_dir.display()))?;
    let data_dir = config.data_dir.canonicalize().with_context(|| {
        format!(
            "resolve BUCKETSTREAM_DATA_DIR {}",
            config.data_dir.display()
        )
    })?;
    let lock_path = data_dir.join(config::DATA_LOCK_FILE);
    let process_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open BUCKETSTREAM_DATA_DIR lock {}", lock_path.display()))?;
    process_lock
        .try_lock()
        .context("another server is using this data directory")?;
    let process_lock = Arc::new(process_lock);
    let daily_visitor_key = Arc::new(visitor::DailyKey::load(&data_dir, UnixSecond::now())?);
    let spool_path = data_dir.join(config::SPOOL_FILE);
    let mut checkpoint =
        catalog_checkpoint::CatalogCheckpoint::open(&data_dir, &config.archive).await?;
    let connection = archive::connect(&data_dir, &config.archive)?;
    let archived = archive::watermark(&connection)?;
    if let Some(checkpoint) = &mut checkpoint {
        checkpoint.save(&connection, archived).await?;
    }
    let spool_db = spool::initialize(&spool_path, archived, &connection)?;
    let (archive, archive_shutdown) = archive::start(
        data_dir,
        spool_path.clone(),
        config.archive,
        process_lock.clone(),
        connection,
        checkpoint,
    )?;
    let (ingest_writer, spool_drained) = spool::start_writer(
        spool_db,
        process_lock.clone(),
        archive_shutdown.batch_trigger(),
    )?;
    let data = web::Data::new(State {
        report_cache: Default::default(),
        sites,
        spool_path,
        readiness_slots: Arc::new(tokio::sync::Semaphore::new(1)),
        ingest: ingest_writer,
        ignore_ips: config.ignore_ips,
        cors_max_age: config.cors_max_age,
        ingest_rate_limit: http::IngestRateLimit::new(
            config.ingest_ip_requests_per_second,
            config.ingest_ip_burst,
        ),
        archive,
        reporting: reporting::service::ReportingService::new(config.approximate_visitors),
        telemetry,
        daily_visitor_key: daily_visitor_key.clone(),
        _process_lock: process_lock,
    });
    let dashboard = {
        let data = data.clone();
        let directory = config.dashboard_dir;
        let site_admin = config.site_admin;
        let admin_slots = web::Data::new(tokio::sync::Semaphore::new(config::ADMIN_WRITE_SLOTS));
        let public_collector_url = config.public_collector_url;
        let favicon_url = config.favicon_url;
        HttpServer::new(move || {
            let app = App::new()
                .app_data(data.clone())
                .app_data(admin_slots.clone())
                .configure(|routes| {
                    http::configure_dashboard(
                        routes,
                        site_admin,
                        public_collector_url.as_deref(),
                        favicon_url.as_deref(),
                    )
                })
                .wrap(
                    actix_web::middleware::DefaultHeaders::new()
                        .add(("X-Content-Type-Options", "nosniff"))
                        .add(("X-Frame-Options", "DENY"))
                        .add(("Referrer-Policy", "same-origin")),
                )
                .wrap(actix_web::middleware::from_fn(|req, next| {
                    metrics::http(req, next, "dashboard")
                }));
            match &directory {
                Some(path) => app.service(Files::new("/", path).index_file("index.html")),
                None => app,
            }
        })
        .worker_max_blocking_threads(config::HTTP_MAX_BLOCKING_THREADS_PER_WORKER)
        .disable_signals()
        .shutdown_timeout(config::HTTP_SHUTDOWN_SECONDS)
        .bind(config.dashboard_bind)
        .context("bind the dashboard listener")?
        .run()
    };
    let http_data = data.clone();
    let server = HttpServer::new(move || {
        App::new()
            .app_data(http_data.clone())
            .configure(http::configure_collector)
            .wrap(actix_web::middleware::from_fn(|req, next| {
                metrics::http(req, next, "collector")
            }))
    })
    .disable_signals()
    .shutdown_timeout(config::HTTP_SHUTDOWN_SECONDS)
    .worker_max_blocking_threads(config::HTTP_MAX_BLOCKING_THREADS_PER_WORKER)
    .keep_alive(config::COLLECTOR_KEEP_ALIVE)
    .bind(config.bind)?
    .run();
    let metrics_server = match config.metrics_bind {
        Some(bind) => {
            let data = data.clone();
            let server = HttpServer::new(move || {
                App::new()
                    .app_data(data.clone())
                    .route("/metrics", web::get().to(metrics::scrape))
            })
            .workers(1)
            .worker_max_blocking_threads(1)
            .disable_signals()
            .shutdown_timeout(config::HTTP_SHUTDOWN_SECONDS)
            .bind(bind)
            .context("bind the metrics listener")?
            .run();
            println!("Bucketstream metrics listening on {bind}");
            Some(server)
        }
        None => None,
    };
    let metrics_handle = metrics_server.as_ref().map(|server| server.handle());
    let mut metrics_task = actix_web::rt::spawn(async move {
        match metrics_server {
            Some(server) => server.await,
            None => std::future::pending().await,
        }
    });
    let maintenance = {
        let data = data.clone();
        actix_web::rt::spawn(async move {
            loop {
                actix_web::rt::time::sleep(config::COLLECTOR_MAINTENANCE_INTERVAL).await;
                data.ingest_rate_limit.retain_recent();
                if let Err(error) = daily_visitor_key.rotate(UnixSecond::now()) {
                    eprintln!("visitor key rotation failed: {error:#}");
                }
            }
        })
    };
    let http_handle = server.handle();
    let dashboard_handle = dashboard.handle();
    let mut http_task = actix_web::rt::spawn(server);
    let mut dashboard_task = actix_web::rt::spawn(dashboard);
    println!("Bucketstream collector listening on {}", config.bind);
    println!(
        "Bucketstream dashboard listening on {}",
        config.dashboard_bind
    );
    let result = tokio::select! {
        biased;
        result = signal => result.context("listen for shutdown"),
        result = &mut http_task => result.context("collector server task").and_then(|result| result.context("collector server")),
        result = &mut metrics_task => result.context("metrics server task").and_then(|result| result.context("metrics server")),
        result = &mut dashboard_task => result.context("dashboard server task").and_then(|result| result.context("dashboard server")),
    };
    data.ingest.close();
    maintenance.abort();
    println!("Bucketstream draining the collector");
    let drained = tokio::time::timeout(
        config.shutdown_timeout,
        archive_shutdown.flush(spool_drained),
    )
    .await;
    match &drained {
        Ok(Ok(())) => println!("Bucketstream shutdown archive flush completed"),
        Ok(Err(error)) => {
            eprintln!(
                "shutdown archive flush failed; preserve local files to recover pending events: {error:#}"
            )
        }
        Err(_) => eprintln!(
            "shutdown archive flush timed out; preserve local files to recover pending events"
        ),
    }
    tokio::join!(http_handle.stop(true), dashboard_handle.stop(true), async {
        if let Some(handle) = metrics_handle {
            handle.stop(true).await;
        }
    });
    metrics_task.abort();
    result?;
    drained.context("shutdown flush deadline exceeded")?
}
