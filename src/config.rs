//! Environment configuration and fixed operational settings for the Rust server.

use std::{
    env,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use ip_network::IpNetwork;
use url::Url;

use crate::client_ip::{ProxyConfig, parse_networks};

// HTTP listeners and event inputs
pub const HTTP_MAX_BLOCKING_THREADS_PER_WORKER: usize = 4;
pub const HTTP_SHUTDOWN_SECONDS: u64 = 5;
pub const COLLECTOR_KEEP_ALIVE: Duration = Duration::from_secs(5);
pub const RETRY_AFTER_SECONDS: &str = "1";
pub const TRACKER_CACHE_CONTROL: &str = "public, max-age=3600";
const DEFAULT_FAVICON_URL: &str = "https://icons.duckduckgo.com/ip3/{{domain}}.ico";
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

pub fn device_rules_dir() -> PathBuf {
    env::var_os("BUCKETSTREAM_DEVICE_RULES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("vendor/device-detector/regexes"))
}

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveTuning {
    pub threads: u32,
    pub memory_mib: u32,
    pub batch_size: u32,
    pub target_mib: u32,
    pub max_files: u32,
}

impl ArchiveTuning {
    fn load(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<Self> {
        let setting = |name, default, min, max| -> Result<u32> {
            let value = get(name)
                .map(|s| s.to_string_lossy().parse::<u32>())
                .transpose()
                .with_context(|| format!("{name} must be an integer"))?
                .unwrap_or(default);
            ensure!(
                (min..=max).contains(&value),
                "{name} must be in {min}..={max}"
            );
            Ok(value)
        };
        Ok(Self {
            threads: setting("BUCKETSTREAM_DUCKDB_THREADS", 2, 1, 256)?,
            memory_mib: setting("BUCKETSTREAM_DUCKDB_MEMORY_MIB", 768, 128, u32::MAX)?,
            batch_size: setting(
                "BUCKETSTREAM_ARCHIVE_BATCH_SIZE",
                32_768,
                1,
                MAX_PENDING_EVENTS as u32,
            )?,
            target_mib: setting("BUCKETSTREAM_COMPACT_TARGET_MIB", 32, 1, 1024)?,
            max_files: setting("BUCKETSTREAM_COMPACT_MAX_FILES", 16, 2, 1024)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::load(|_| None).unwrap()
    }
}

pub struct ArchiveConfig {
    pub tuning: ArchiveTuning,
    pub data_path: Url,
    pub endpoint: Url,
    pub url_style: &'static str,
    pub interval: Duration,
    pub compaction_interval: Option<Duration>,
    pub retention_days: u32,
    pub history_retention_days: u32,
}

pub struct SiteManifestConfig {
    pub bucket: String,
    pub key: String,
    pub bootstrap: Option<BootstrapSites>,
}

pub enum BootstrapSites {
    File(PathBuf),
    Inline(Result<String, env::VarError>),
}

pub fn collector_bind() -> Result<SocketAddr> {
    env::var("BUCKETSTREAM_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .context("BUCKETSTREAM_BIND must be a socket address")
}

impl Config {
    pub fn load() -> Result<Self> {
        ensure!(
            env::var("BUCKETSTREAM_REPORT_AUTH").as_deref() == Ok("off"),
            "set BUCKETSTREAM_REPORT_AUTH=off to serve reports without BucketStream authentication"
        );
        let data_dir =
            PathBuf::from(env::var("BUCKETSTREAM_DATA_DIR").unwrap_or_else(|_| "data".into()));
        let data_path =
            Url::parse(&env::var("BUCKETSTREAM_S3_URI").context("set BUCKETSTREAM_S3_URI")?)?;
        ensure!(
            data_path.scheme() == "s3"
                && data_path.host_str().is_some()
                && data_path.query().is_none()
                && data_path.fragment().is_none()
                && data_path.username().is_empty()
                && data_path.password().is_none(),
            "expected an s3://bucket/prefix URI"
        );
        let endpoint = Url::parse(
            &env::var("BUCKETSTREAM_S3_ENDPOINT").context("set BUCKETSTREAM_S3_ENDPOINT")?,
        )?;
        ensure!(
            matches!(endpoint.scheme(), "http" | "https")
                && endpoint.host().is_some()
                && endpoint.path() == "/"
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && endpoint.username().is_empty()
                && endpoint.password().is_none(),
            "expected an HTTP(S) S3 endpoint without a path or credentials"
        );
        let seconds: u64 = env::var("BUCKETSTREAM_FLUSH_SECONDS")
            .unwrap_or_else(|_| "30".into())
            .parse()?;
        ensure!(
            (1..=86_400).contains(&seconds),
            "flush interval must be 1..=86400 seconds"
        );
        let compaction_seconds: u64 = env::var("BUCKETSTREAM_COMPACT_SECONDS")
            .unwrap_or_else(|_| "900".into())
            .parse()
            .context("BUCKETSTREAM_COMPACT_SECONDS must be a nonnegative integer")?;
        let retention_days = env::var_os("BUCKETSTREAM_RETENTION_DAYS")
            .map(|value| value.to_string_lossy().parse())
            .transpose()
            .context("BUCKETSTREAM_RETENTION_DAYS must be a nonnegative integer")?
            .unwrap_or(0);
        let history_retention_days = env::var_os("BUCKETSTREAM_HISTORY_RETENTION_DAYS")
            .map(|value| value.to_string_lossy().parse::<u32>())
            .transpose()
            .context("BUCKETSTREAM_HISTORY_RETENTION_DAYS must be a nonnegative integer")?
            .unwrap_or(0);
        ensure!(
            history_retention_days == 0 || history_retention_days >= retention_days,
            "history retention must cover the raw event retention window"
        );
        let site_manifest = SiteManifestConfig::load(&data_path)?;
        let shutdown_seconds: u64 = env::var("BUCKETSTREAM_SHUTDOWN_SECONDS")
            .unwrap_or_else(|_| "20".into())
            .parse()
            .context("BUCKETSTREAM_SHUTDOWN_SECONDS must be a positive integer")?;
        ensure!(
            (1..=3600).contains(&shutdown_seconds),
            "shutdown timeout must be 1..=3600 seconds"
        );
        let dashboard_bind: SocketAddr = env::var("BUCKETSTREAM_DASHBOARD_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8081".into())
            .parse()
            .context("BUCKETSTREAM_DASHBOARD_BIND must be a socket address")?;
        let dashboard_dir = match env::var_os("BUCKETSTREAM_DASHBOARD_DIR") {
            Some(path) => {
                let path = PathBuf::from(path);
                ensure!(
                    path.join("index.html").is_file(),
                    "BUCKETSTREAM_DASHBOARD_DIR must contain the built index.html"
                );
                Some(path)
            }
            None => {
                let path = PathBuf::from("web/dist");
                path.join("index.html").is_file().then_some(path)
            }
        };
        let site_admin = env::var_os("BUCKETSTREAM_SITE_ADMIN")
            .map(|value| value.to_string_lossy().parse())
            .transpose()
            .context("BUCKETSTREAM_SITE_ADMIN must be true or false")?
            .unwrap_or(false);
        let ingest_ip_requests_per_second = env::var("BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND")
            .unwrap_or_else(|_| "0".into())
            .parse()
            .context("BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND must be a nonnegative integer")?;
        ensure!(
            ingest_ip_requests_per_second <= 1_000_000_000,
            "BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND must be at most 1000000000"
        );
        let ingest_ip_burst = env::var("BUCKETSTREAM_INGEST_IP_BURST")
            .unwrap_or_else(|_| "200".into())
            .parse()
            .context("BUCKETSTREAM_INGEST_IP_BURST must be a positive integer")?;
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
            public_collector_url: public_collector_origin(
                &env::var("BUCKETSTREAM_PUBLIC_COLLECTOR_URL").unwrap_or_default(),
            )?,
            favicon_url: favicon_url(&env::var("BUCKETSTREAM_FAVICON_URL").unwrap_or_default())?,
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
                url_style: parse_s3_url_style(
                    &env::var("BUCKETSTREAM_S3_URL_STYLE").unwrap_or_else(|_| "path".into()),
                )?,
                interval: Duration::from_secs(seconds),
                compaction_interval: (compaction_seconds > 0)
                    .then(|| Duration::from_secs(compaction_seconds)),
                retention_days,
                history_retention_days,
            },
            proxy: load_proxy_config()?,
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

fn load_proxy_config() -> Result<ProxyConfig> {
    let mut proxy = ProxyConfig::default();
    if let Ok(value) = env::var("BUCKETSTREAM_CLIENT_IP_HEADER") {
        proxy.header = actix_web::http::header::HeaderName::from_bytes(value.as_bytes())
            .context("BUCKETSTREAM_CLIENT_IP_HEADER must be an HTTP header name")?;
    }
    if let Ok(value) = env::var("BUCKETSTREAM_TRUSTED_PROXIES") {
        proxy.trusted = parse_networks(&value).context("parse BUCKETSTREAM_TRUSTED_PROXIES")?;
    } else {
        proxy.legacy_trust_any = env::var("BUCKETSTREAM_TRUST_PROXY_HEADERS")
            .unwrap_or_else(|_| "false".into())
            .parse()
            .context("BUCKETSTREAM_TRUST_PROXY_HEADERS must be true or false")?;
        if let Ok(value) = env::var("BUCKETSTREAM_GEO_PROXY_IP") {
            let ip = value
                .parse::<IpAddr>()
                .context("BUCKETSTREAM_GEO_PROXY_IP must be an IP address")?;
            proxy.trusted.push(IpNetwork::from(ip.to_canonical()));
        }
        proxy.legacy_first_hop = proxy.legacy_trust_any || !proxy.trusted.is_empty();
    }
    Ok(proxy)
}

fn parse_s3_url_style(value: &str) -> Result<&'static str> {
    match value {
        "path" => Ok("path"),
        "vhost" => Ok("vhost"),
        _ => anyhow::bail!("BUCKETSTREAM_S3_URL_STYLE must be path or vhost"),
    }
}

fn public_collector_origin(value: &str) -> Result<Option<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let url =
        Url::parse(value).context("BUCKETSTREAM_PUBLIC_COLLECTOR_URL must be an HTTP(S) origin")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "BUCKETSTREAM_PUBLIC_COLLECTOR_URL must be an HTTP(S) origin without credentials, a path, query, or fragment"
    );
    Ok(Some(url.origin().ascii_serialization()))
}

fn favicon_url(value: &str) -> Result<Option<String>> {
    let value = match value.trim() {
        "" => DEFAULT_FAVICON_URL,
        "off" => return Ok(None),
        value => value,
    };
    let message = "BUCKETSTREAM_FAVICON_URL must be off or an HTTPS URL with one {{domain}} in its path or query";
    let (prefix, suffix) = value.split_once("{{domain}}").context(message)?;
    let url = Url::parse(value).context(message)?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && !suffix.contains("{{domain}}")
            && (url.path().contains("%7B%7Bdomain%7D%7D")
                || url
                    .query()
                    .is_some_and(|query| query.contains("{{domain}}")))
            && Url::parse(&format!("{prefix}example.com{suffix}"))
                .is_ok_and(|expanded| expanded.origin() == url.origin()),
        "{message}"
    );
    Ok(Some(value.to_owned()))
}

impl SiteManifestConfig {
    fn load(archive: &Url) -> Result<Self> {
        let uri = env::var("BUCKETSTREAM_SITES_S3_URI").context("set BUCKETSTREAM_SITES_S3_URI")?;
        let auto_setup = match env::var("BUCKETSTREAM_AUTO_SETUP") {
            Ok(value) => value
                .parse()
                .context("BUCKETSTREAM_AUTO_SETUP must be true or false")?,
            Err(env::VarError::NotPresent) => false,
            Err(error) => return Err(error).context("read BUCKETSTREAM_AUTO_SETUP"),
        };
        let (bucket, key) = manifest_location(&uri, archive)?;
        // Defer reading a mounted seed until the S3 lookup confirms it is needed.
        let bootstrap =
            auto_setup.then(|| match env::var_os("BUCKETSTREAM_BOOTSTRAP_SITES_FILE") {
                Some(path) => BootstrapSites::File(path.into()),
                None => BootstrapSites::Inline(env::var("BUCKETSTREAM_BOOTSTRAP_SITES_JSON")),
            });
        Ok(Self {
            bucket,
            key,
            bootstrap,
        })
    }
}

fn manifest_location(uri: &str, archive: &Url) -> Result<(String, String)> {
    let url = Url::parse(uri).context("parse BUCKETSTREAM_SITES_S3_URI")?;
    let (bucket, key) = uri
        .strip_prefix("s3://")
        .and_then(|uri| uri.split_once('/'))
        .context("expected BUCKETSTREAM_SITES_S3_URI as s3://bucket/key")?;
    ensure!(
        url.host_str() == Some(bucket)
            && url.port().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && key.split('/').all(|part| !matches!(part, "" | "." | ".."))
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte)),
        "expected a plain s3://bucket/key for the site manifest"
    );

    let archive_prefix = archive.path().trim_start_matches('/').trim_end_matches('/');
    ensure!(
        archive.host_str() != Some(bucket)
            || (!archive_prefix.is_empty()
                && key != archive_prefix
                && !key
                    .strip_prefix(archive_prefix)
                    .is_some_and(|rest| rest.starts_with('/'))),
        "the S3 site manifest must be outside the archive prefix"
    );
    Ok((bucket.into(), key.into()))
}

#[cfg(test)]
mod s3_url_style_tests {
    use super::parse_s3_url_style;

    #[test]
    fn validates_s3_addressing_modes() {
        assert_eq!(parse_s3_url_style("path").unwrap(), "path");
        assert_eq!(parse_s3_url_style("vhost").unwrap(), "vhost");
        assert!(parse_s3_url_style("virtual").is_err());
        assert!(parse_s3_url_style("").is_err());
    }
}

#[cfg(test)]
mod favicon_tests {
    use super::{DEFAULT_FAVICON_URL, favicon_url};

    #[test]
    fn favicon_configuration_supports_default_custom_and_off() {
        assert_eq!(
            favicon_url("").unwrap().as_deref(),
            Some(DEFAULT_FAVICON_URL)
        );
        assert!(favicon_url("off").unwrap().is_none());
        let query = "https://icons.example.com/favicon?domain={{domain}}";
        assert_eq!(favicon_url(query).unwrap().as_deref(), Some(query));
        for invalid in [
            "http://icons.example.com/{{domain}}",
            "https://{{domain}}.example.com/icon",
            "https://icons.example.com/static",
            "https://icons.example.com/{{domain}}?domain={{domain}}",
            "https://name:password@icons.example.com/{{domain}}",
        ] {
            assert!(favicon_url(invalid).is_err(), "{invalid}");
        }
    }
}

#[cfg(test)]
mod archive_tuning_tests {
    use super::*;

    #[test]
    fn archive_limits_are_validated_before_startup() {
        let with =
            |key, value: &str| ArchiveTuning::load(|name| (name == key).then(|| value.into()));
        assert_eq!(
            with("BUCKETSTREAM_ARCHIVE_BATCH_SIZE", "1234")
                .unwrap()
                .batch_size,
            1234
        );
        for (key, value) in [
            ("BUCKETSTREAM_ARCHIVE_BATCH_SIZE", "100001"),
            ("BUCKETSTREAM_DUCKDB_THREADS", "0"),
            ("BUCKETSTREAM_DUCKDB_MEMORY_MIB", "768MiB"),
            ("BUCKETSTREAM_COMPACT_TARGET_MIB", "0"),
            ("BUCKETSTREAM_COMPACT_MAX_FILES", "1"),
        ] {
            assert!(with(key, value).is_err(), "{key}");
        }
    }
}
