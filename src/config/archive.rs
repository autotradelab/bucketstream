use super::MAX_PENDING_EVENTS;
use anyhow::{Context, Result, ensure};
use std::{env, time::Duration};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveTuning {
    pub threads: u32,
    pub memory_mib: u32,
    pub batch_size: u32,
    pub target_mib: u32,
    pub max_files: u32,
}

impl ArchiveTuning {
    pub(super) fn load(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<Self> {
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

pub(super) fn storage() -> Result<(Url, Url)> {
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
    let endpoint =
        Url::parse(&env::var("BUCKETSTREAM_S3_ENDPOINT").context("set BUCKETSTREAM_S3_ENDPOINT")?)?;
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
    Ok((data_path, endpoint))
}

pub(super) fn intervals() -> Result<(Duration, Option<Duration>)> {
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
    Ok((
        Duration::from_secs(seconds),
        (compaction_seconds > 0).then(|| Duration::from_secs(compaction_seconds)),
    ))
}

pub(super) fn retention() -> Result<(u32, u32)> {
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
    Ok((retention_days, history_retention_days))
}

pub(super) fn parse_s3_url_style(value: &str) -> Result<&'static str> {
    match value {
        "path" => Ok("path"),
        "vhost" => Ok("vhost"),
        _ => anyhow::bail!("BUCKETSTREAM_S3_URL_STYLE must be path or vhost"),
    }
}
