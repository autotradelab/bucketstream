use anyhow::{Context, Result, ensure};
use std::{env, net::SocketAddr, path::PathBuf};
use url::Url;

pub(super) const DEFAULT_FAVICON_URL: &str = "https://icons.duckduckgo.com/ip3/{{domain}}.ico";

pub(super) fn load() -> Result<(SocketAddr, Option<PathBuf>, bool)> {
    let dashboard_bind: SocketAddr = env::var("BUCKETSTREAM_DASHBOARD_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8081".into())
        .parse()
        .context("BUCKETSTREAM_DASHBOARD_BIND must be a socket address")?;
    let configured = env::var_os("BUCKETSTREAM_DASHBOARD_DIR");
    let path = configured
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| "web/dist".into());
    let index = path.join("index.html");
    let check = || -> Result<()> {
        ensure!(index.metadata()?.is_file(), "expected a regular file");
        std::fs::File::open(&index)?;
        Ok(())
    };
    let dashboard_dir = match check() {
        Ok(()) => Some(path),
        Err(error) if configured.is_none() => {
            eprintln!(
                "warning: cannot load default dashboard {} ({error}). Serving the dashboard API only. Set BUCKETSTREAM_DASHBOARD_DIR to a built dashboard directory.",
                index.display()
            );
            None
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "BUCKETSTREAM_DASHBOARD_DIR must contain the built index.html at {}",
                    index.display()
                )
            });
        }
    };
    let site_admin = env::var_os("BUCKETSTREAM_SITE_ADMIN")
        .map(|value| value.to_string_lossy().parse())
        .transpose()
        .context("BUCKETSTREAM_SITE_ADMIN must be true or false")?
        .unwrap_or(false);
    Ok((dashboard_bind, dashboard_dir, site_admin))
}

pub(super) fn public_collector_origin(value: &str) -> Result<Option<String>> {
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

pub(super) fn favicon_url(value: &str) -> Result<Option<String>> {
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
