use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

fn bucketstream() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bucketstream"));
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("BUCKETSTREAM_") {
            command.env_remove(name);
        }
    }
    command
}

fn configured_server() -> Command {
    let mut command = bucketstream();
    command.envs([
        ("BUCKETSTREAM_REPORT_AUTH", "off"),
        ("BUCKETSTREAM_S3_URI", "s3://analytics/events/"),
        ("BUCKETSTREAM_S3_ENDPOINT", "http://127.0.0.1:19000"),
        (
            "BUCKETSTREAM_SITES_S3_URI",
            "s3://analytics/config/sites.json",
        ),
    ]);
    command
}

fn assert_failure(output: Output, diagnostic: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "expected failure for {diagnostic}"
    );
    assert!(
        stderr.contains(diagnostic),
        "unexpected diagnostic: {stderr}"
    );
}

#[test]
fn missing_custom_files_report_the_setting_and_path_before_s3() -> Result<()> {
    for setting in [
        "BUCKETSTREAM_REFERRER_RULES",
        "BUCKETSTREAM_DEVICE_RULES_DIR",
        "BUCKETSTREAM_GA4_SOURCE_CATEGORIES",
        "BUCKETSTREAM_GEO_DATABASE_PATH",
        "BUCKETSTREAM_DASHBOARD_DIR",
    ] {
        let path = "tests/missing-dataset-for-startup-test";
        let output = configured_server().env(setting, path).output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        ensure!(
            stderr.contains(path),
            "missing path for {setting}: {stderr}"
        );
        assert_failure(output, setting);
    }
    Ok(())
}

#[test]
fn missing_defaults_warn_but_explicitly_disabled_rules_are_quiet() -> Result<()> {
    let root = env::current_dir()?;
    for disabled in [false, true] {
        let mut server = configured_server();
        server
            .current_dir(root.join("tests"))
            .env(
                "BUCKETSTREAM_DEVICE_RULES_DIR",
                root.join("vendor/device-detector/regexes"),
            )
            // Stop after loading referrers, before contacting object storage.
            .env(
                "BUCKETSTREAM_GA4_SOURCE_CATEGORIES",
                "missing-categories.csv",
            );
        if disabled {
            server.env("BUCKETSTREAM_REFERRER_RULES", "off");
        }
        let output = server.output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        ensure!(
            stderr.contains("web/dist/index.html") && stderr.contains("API only"),
            "{stderr}"
        );
        ensure!(
            stderr.contains("Provider matching disabled") != disabled,
            "{stderr}"
        );
        assert_failure(output, "missing-categories.csv");
    }
    Ok(())
}

#[test]
fn startup_requires_explicit_dashboard_auth_setting_and_object_storage() -> Result<()> {
    for (name, diagnostic) in [
        (
            "BUCKETSTREAM_REPORT_AUTH",
            "set BUCKETSTREAM_REPORT_AUTH=off",
        ),
        ("BUCKETSTREAM_S3_URI", "set BUCKETSTREAM_S3_URI"),
        ("BUCKETSTREAM_S3_ENDPOINT", "set BUCKETSTREAM_S3_ENDPOINT"),
        ("BUCKETSTREAM_SITES_S3_URI", "set BUCKETSTREAM_SITES_S3_URI"),
    ] {
        assert_failure(configured_server().env_remove(name).output()?, diagnostic);
    }
    Ok(())
}

#[test]
fn startup_rejects_invalid_archive_and_manifest_locations() -> Result<()> {
    for (name, value, diagnostic) in [
        (
            "BUCKETSTREAM_S3_URI",
            "https://example.test/events/",
            "expected an s3://bucket/prefix URI",
        ),
        (
            "BUCKETSTREAM_S3_URI",
            "s3:///events/",
            "expected an s3://bucket/prefix URI",
        ),
        (
            "BUCKETSTREAM_S3_URI",
            "s3://analytics/events/?other=1",
            "expected an s3://bucket/prefix URI",
        ),
        (
            "BUCKETSTREAM_S3_ENDPOINT",
            "http://127.0.0.1:19000/path",
            "expected an HTTP(S) S3 endpoint",
        ),
        (
            "BUCKETSTREAM_S3_ENDPOINT",
            "http://user@127.0.0.1:19000",
            "expected an HTTP(S) S3 endpoint",
        ),
        (
            "BUCKETSTREAM_SITES_S3_URI",
            "s3://analytics/events/sites.json",
            "manifest must be outside the archive prefix",
        ),
        (
            "BUCKETSTREAM_SITES_S3_URI",
            "s3://analytics/events",
            "manifest must be outside the archive prefix",
        ),
        (
            "BUCKETSTREAM_SITES_S3_URI",
            "s3://analytics/config/../sites.json",
            "expected a plain s3://bucket/key",
        ),
    ] {
        assert_failure(configured_server().env(name, value).output()?, diagnostic);
    }
    Ok(())
}

#[test]
fn startup_rejects_invalid_storage_and_shutdown_timing() -> Result<()> {
    for (name, value, diagnostic) in [
        (
            "BUCKETSTREAM_FLUSH_SECONDS",
            "0",
            "flush interval must be 1..=86400 seconds",
        ),
        (
            "BUCKETSTREAM_FLUSH_SECONDS",
            "86401",
            "flush interval must be 1..=86400 seconds",
        ),
        (
            "BUCKETSTREAM_COMPACT_SECONDS",
            "-1",
            "BUCKETSTREAM_COMPACT_SECONDS must be a nonnegative integer",
        ),
        (
            "BUCKETSTREAM_SHUTDOWN_SECONDS",
            "0",
            "shutdown timeout must be 1..=3600 seconds",
        ),
        (
            "BUCKETSTREAM_SHUTDOWN_SECONDS",
            "3601",
            "shutdown timeout must be 1..=3600 seconds",
        ),
    ] {
        assert_failure(configured_server().env(name, value).output()?, diagnostic);
    }
    assert_failure(
        configured_server()
            .env("BUCKETSTREAM_RETENTION_DAYS", "90")
            .env("BUCKETSTREAM_HISTORY_RETENTION_DAYS", "89")
            .output()?,
        "history retention must cover the raw event retention window",
    );
    Ok(())
}

#[test]
fn startup_rejects_invalid_listener_and_collector_settings() -> Result<()> {
    for (name, value, diagnostic) in [
        (
            "BUCKETSTREAM_METRICS_ENABLED",
            "yes",
            "BUCKETSTREAM_METRICS_ENABLED must be true or false",
        ),
        (
            "BUCKETSTREAM_SITE_ADMIN",
            "yes",
            "BUCKETSTREAM_SITE_ADMIN must be true or false",
        ),
        (
            "BUCKETSTREAM_AUTO_SETUP",
            "yes",
            "BUCKETSTREAM_AUTO_SETUP must be true or false",
        ),
        (
            "BUCKETSTREAM_BIND",
            "localhost:8080",
            "BUCKETSTREAM_BIND must be a socket address",
        ),
        (
            "BUCKETSTREAM_DASHBOARD_BIND",
            "localhost:8081",
            "BUCKETSTREAM_DASHBOARD_BIND must be a socket address",
        ),
        (
            "BUCKETSTREAM_DASHBOARD_DIR",
            "Cargo.toml",
            "BUCKETSTREAM_DASHBOARD_DIR must contain the built index.html",
        ),
        (
            "BUCKETSTREAM_PUBLIC_COLLECTOR_URL",
            "https://collector.example.test/events",
            "must be an HTTP(S) origin",
        ),
        (
            "BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND",
            "1000000001",
            "must be at most 1000000000",
        ),
        (
            "BUCKETSTREAM_INGEST_IP_BURST",
            "0",
            "BUCKETSTREAM_INGEST_IP_BURST must be a positive integer",
        ),
        (
            "BUCKETSTREAM_CLIENT_IP_HEADER",
            "bad header",
            "must be an HTTP header name",
        ),
        (
            "BUCKETSTREAM_TRUSTED_PROXIES",
            "not-a-network",
            "parse BUCKETSTREAM_TRUSTED_PROXIES",
        ),
        (
            "BUCKETSTREAM_IGNORE_IPS",
            "not-a-network",
            "parse BUCKETSTREAM_IGNORE_IPS",
        ),
        (
            "BUCKETSTREAM_CORS_MAX_AGE",
            "-1",
            "BUCKETSTREAM_CORS_MAX_AGE must be a nonnegative integer",
        ),
    ] {
        assert_failure(configured_server().env(name, value).output()?, diagnostic);
    }
    Ok(())
}

fn healthcheck_response(
    bind_host: &str,
    listen_ip: &str,
    response: &'static [u8],
) -> Result<Output> {
    let listener = TcpListener::bind((listen_ip, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let server = thread::spawn(move || -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut connection = loop {
            match listener.accept() {
                Ok((connection, _)) => break connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    ensure!(Instant::now() < deadline, "healthcheck never connected");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error.into()),
            }
        };
        connection.set_nonblocking(false)?;
        connection.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut reader = BufReader::new(&mut connection);
        let mut request_line = String::new();
        reader.read_line(&mut request_line)?;
        ensure!(
            request_line == "GET /readyz HTTP/1.1\r\n",
            "unexpected request: {request_line:?}"
        );
        loop {
            let mut header = String::new();
            ensure!(
                reader.read_line(&mut header)? > 0,
                "unfinished request headers"
            );
            if header == "\r\n" {
                break;
            }
        }
        connection.write_all(response)?;
        Ok(())
    });
    let output = bucketstream()
        .arg("healthcheck")
        .env("BUCKETSTREAM_BIND", format!("{bind_host}:{port}"))
        .output()
        .context("run the healthcheck command");
    server.join().expect("join readiness server")?;
    output
}

#[test]
fn healthcheck_uses_loopback_for_unspecified_ipv4_and_ipv6() -> Result<()> {
    for (bind_host, listen_ip) in [("0.0.0.0", "127.0.0.1"), ("[::]", "::1")] {
        let output = healthcheck_response(
            bind_host,
            listen_ip,
            b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
        )?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn healthcheck_rejects_unavailable_and_truncated_responses() -> Result<()> {
    let unavailable = healthcheck_response(
        "127.0.0.1",
        "127.0.0.1",
        b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n",
    )?;
    assert_failure(unavailable, "collector is not ready");
    let truncated = healthcheck_response("127.0.0.1", "127.0.0.1", b"HTTP/1.1 20")?;
    assert_failure(truncated, "read collector readiness response");
    Ok(())
}
