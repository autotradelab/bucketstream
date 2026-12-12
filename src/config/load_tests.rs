use std::{env, path::PathBuf, process::Command, time::Duration};

use anyhow::Result;

use super::{BootstrapSites, Config};

const CHILD_CASE: &str = "BUCKETSTREAM_TEST_CONFIG_CASE";

#[test]
fn accepts_flush_boundaries_and_prefers_file_bootstrap() -> Result<()> {
    if let Ok(case) = env::var(CHILD_CASE) {
        return inspect_configuration(&case);
    }
    for case in ["minimum", "maximum"] {
        let minimum = case == "minimum";
        let mut child = Command::new(env::current_exe()?);
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().starts_with("BUCKETSTREAM_") {
                child.env_remove(name);
            }
        }
        child
            .args([
                "--exact",
                "config::load_tests::accepts_flush_boundaries_and_prefers_file_bootstrap",
                "--nocapture",
            ])
            .envs([
                (CHILD_CASE, case),
                ("BUCKETSTREAM_REPORT_AUTH", "off"),
                ("BUCKETSTREAM_S3_URI", "s3://analytics/events/"),
                ("BUCKETSTREAM_S3_ENDPOINT", "http://127.0.0.1:19000"),
                (
                    "BUCKETSTREAM_SITES_S3_URI",
                    "s3://analytics/config/sites.json",
                ),
                ("BUCKETSTREAM_AUTO_SETUP", "true"),
                ("BUCKETSTREAM_BOOTSTRAP_SITES_JSON", r#"["example.test"]"#),
                (
                    "BUCKETSTREAM_FLUSH_SECONDS",
                    if minimum { "1" } else { "86400" },
                ),
                (
                    "BUCKETSTREAM_SHUTDOWN_SECONDS",
                    if minimum { "1" } else { "3600" },
                ),
                ("BUCKETSTREAM_COMPACT_SECONDS", "0"),
                ("BUCKETSTREAM_RETENTION_DAYS", "90"),
                (
                    "BUCKETSTREAM_HISTORY_RETENTION_DAYS",
                    if minimum { "90" } else { "0" },
                ),
                (
                    "BUCKETSTREAM_METRICS_ENABLED",
                    if minimum { "true" } else { "false" },
                ),
                (
                    "BUCKETSTREAM_PUBLIC_COLLECTOR_URL",
                    " https://collector.example.test/ ",
                ),
            ]);
        if minimum {
            child.env("BUCKETSTREAM_BOOTSTRAP_SITES_FILE", "seed.json");
        }
        let output = child.output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{stderr}"
        );
    }
    Ok(())
}

fn inspect_configuration(case: &str) -> Result<()> {
    let config = Config::load()?;
    let minimum = case == "minimum";
    assert_eq!(
        config.archive.interval,
        Duration::from_secs(if minimum { 1 } else { 86_400 })
    );
    assert_eq!(
        config.shutdown_timeout,
        Duration::from_secs(if minimum { 1 } else { 3_600 })
    );
    assert_eq!(config.archive.compaction_interval, None);
    assert_eq!(config.archive.retention_days, 90);
    assert_eq!(
        config.archive.history_retention_days,
        if minimum { 90 } else { 0 }
    );
    assert_eq!(config.archive.url_style, "path");
    assert_eq!(config.bind, "127.0.0.1:8080".parse()?);
    assert_eq!(config.dashboard_bind, "127.0.0.1:8081".parse()?);
    assert_eq!(
        config.metrics_bind,
        if minimum {
            Some("127.0.0.1:9090".parse()?)
        } else {
            None
        }
    );
    assert_eq!(
        config.public_collector_url.as_deref(),
        Some("https://collector.example.test")
    );
    assert_eq!(config.site_manifest.key, "config/sites.json");
    match config.site_manifest.bootstrap {
        Some(BootstrapSites::File(path)) if minimum => assert_eq!(path, PathBuf::from("seed.json")),
        Some(BootstrapSites::Inline(seed)) if !minimum => assert_eq!(seed?, r#"["example.test"]"#),
        _ => panic!("unexpected bootstrap configuration for {case}"),
    }
    Ok(())
}
