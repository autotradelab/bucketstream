use crate::client_ip::{ProxyConfig, parse_networks};
use anyhow::{Context, Result, ensure};
use ip_network::IpNetwork;
use std::{
    env,
    net::{IpAddr, SocketAddr},
    num::NonZeroU32,
    path::PathBuf,
};

pub fn device_rules_dir() -> PathBuf {
    env::var_os("BUCKETSTREAM_DEVICE_RULES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("vendor/device-detector/regexes"))
}

pub fn collector_bind() -> Result<SocketAddr> {
    env::var("BUCKETSTREAM_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .context("BUCKETSTREAM_BIND must be a socket address")
}

pub(super) fn rate_limit() -> Result<(u32, NonZeroU32)> {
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
    Ok((ingest_ip_requests_per_second, ingest_ip_burst))
}

pub(super) fn load_proxy_config() -> Result<ProxyConfig> {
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
