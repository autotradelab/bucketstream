use anyhow::{Context, Result, ensure};
use std::{env, path::PathBuf};
use url::Url;

pub struct SiteManifestConfig {
    pub bucket: String,
    pub key: String,
    pub bootstrap: Option<BootstrapSites>,
}

pub enum BootstrapSites {
    File(PathBuf),
    Inline(Result<String, env::VarError>),
}

impl SiteManifestConfig {
    pub(super) fn load(archive: &Url) -> Result<Self> {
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
