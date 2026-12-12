//! Environment configuration and fixed operational settings for the Rust server.

mod archive;
mod collector;
mod dashboard;
mod limits;
mod manifest;

#[cfg(test)]
mod archive_tuning_tests;
#[cfg(test)]
mod favicon_tests;
#[cfg(test)]
mod load_tests;
#[cfg(test)]
mod s3_url_style_tests;

pub use archive::{ArchiveConfig, ArchiveTuning};
pub use collector::{collector_bind, device_rules_dir};
pub use limits::*;
pub use manifest::{BootstrapSites, SiteManifestConfig};

use std::{env, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, Result, ensure};
use ip_network::IpNetwork;

use crate::client_ip::{ProxyConfig, parse_networks};

pub struct Config {
    pub bind: SocketAddr,
    pub dashboard_bind: SocketAddr,
    pub metrics_bind: Option<SocketAddr>,
    pub dashboard_dir: Option<PathBuf>,
    pub public_collector_url: Option<String>,
    pub favicon_url: Option<String>,
    pub site_admin: bool,
    pub approximate_visitors: bool,
    pub ingest_ip_requests_per_second: u32,
    pub ingest_ip_burst: std::num::NonZeroU32,
    pub shutdown_timeout: Duration,
    pub data_dir: PathBuf,
    pub archive: ArchiveConfig,
    pub site_manifest: SiteManifestConfig,
    pub proxy: ProxyConfig,
    pub ignore_ips: Vec<IpNetwork>,
    pub geo_database_path: Option<PathBuf>,
    pub skip_location_headers: bool,
    pub cors_max_age: Option<u32>,
    pub ga4_source_categories: Option<PathBuf>,
}

impl Config {
    pub fn load() -> Result<Self> {
        ensure!(
            env::var("BUCKETSTREAM_REPORT_AUTH").as_deref() == Ok("off"),
            "set BUCKETSTREAM_REPORT_AUTH=off to serve reports without BucketStream authentication"
        );
        let data_dir = env::var_os("BUCKETSTREAM_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| "data".into());

        let (data_path, endpoint) = archive::storage()?;
        let (interval, compaction_interval) = archive::intervals()?;
        let (retention_days, history_retention_days) = archive::retention()?;
        let site_manifest = SiteManifestConfig::load(&data_path)?;
        let shutdown_seconds: u64 = env::var("BUCKETSTREAM_SHUTDOWN_SECONDS")
            .unwrap_or_else(|_| "20".into())
            .parse()
            .context("BUCKETSTREAM_SHUTDOWN_SECONDS must be a positive integer")?;
        ensure!(
            (1..=3600).contains(&shutdown_seconds),
            "shutdown timeout must be 1..=3600 seconds"
        );

        let (dashboard_bind, dashboard_dir, site_admin) = dashboard::load()?;
        let (ingest_ip_requests_per_second, ingest_ip_burst) = collector::rate_limit()?;
        Ok(Self {
            bind: collector_bind()?,
            metrics_bind: if env::var("BUCKETSTREAM_METRICS_ENABLED")
                .unwrap_or_else(|_| "false".into())
                .parse::<bool>()
                .context("BUCKETSTREAM_METRICS_ENABLED must be true or false")?
            {
                Some(
                    env::var("BUCKETSTREAM_METRICS_BIND")
                        .unwrap_or_else(|_| "127.0.0.1:9090".into())
                        .parse()
                        .context("BUCKETSTREAM_METRICS_BIND must be a socket address")?,
                )
            } else {
                None
            },
            dashboard_bind,
            dashboard_dir,
            public_collector_url: dashboard::public_collector_origin(
                &env::var("BUCKETSTREAM_PUBLIC_COLLECTOR_URL").unwrap_or_default(),
            )?,
            favicon_url: dashboard::favicon_url(
                &env::var("BUCKETSTREAM_FAVICON_URL").unwrap_or_default(),
            )?,
            site_admin,
            approximate_visitors: env::var_os("BUCKETSTREAM_APPROXIMATE_VISITORS")
                .map(|value| value.to_string_lossy().parse())
                .transpose()
                .context("BUCKETSTREAM_APPROXIMATE_VISITORS must be true or false")?
                .unwrap_or(false),
            ingest_ip_requests_per_second,
            ingest_ip_burst,
            shutdown_timeout: Duration::from_secs(shutdown_seconds),
            data_dir,
            archive: ArchiveConfig {
                tuning: ArchiveTuning::load(|name| env::var_os(name))?,
                data_path,
                endpoint,
                url_style: archive::parse_s3_url_style(
                    &env::var("BUCKETSTREAM_S3_URL_STYLE").unwrap_or_else(|_| "path".into()),
                )?,
                interval,
                compaction_interval,
                retention_days,
                history_retention_days,
            },
            proxy: collector::load_proxy_config()?,
            ignore_ips: parse_networks(&env::var("BUCKETSTREAM_IGNORE_IPS").unwrap_or_default())
                .context("parse BUCKETSTREAM_IGNORE_IPS")?,
            geo_database_path: env::var_os("BUCKETSTREAM_GEO_DATABASE_PATH").map(PathBuf::from),
            skip_location_headers: env::var("BUCKETSTREAM_SKIP_LOCATION_HEADERS")
                .unwrap_or_else(|_| "false".into())
                .parse()
                .context("BUCKETSTREAM_SKIP_LOCATION_HEADERS must be true or false")?,
            cors_max_age: env::var("BUCKETSTREAM_CORS_MAX_AGE")
                .ok()
                .map(|value| value.parse())
                .transpose()
                .context("BUCKETSTREAM_CORS_MAX_AGE must be a nonnegative integer in seconds")?,
            ga4_source_categories: env::var_os("BUCKETSTREAM_GA4_SOURCE_CATEGORIES")
                .map(PathBuf::from),
            site_manifest,
        })
    }
}
