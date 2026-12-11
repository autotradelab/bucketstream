use std::{fs::File, io::Read, sync::Arc};

use anyhow::{Context, Result, bail, ensure};
use arc_swap::ArcSwap;
use aws_sdk_s3::{Client, primitives::ByteStream};
use tokio::sync::Mutex;
use url::Url;

use crate::{
    config::{
        BootstrapSites, MANIFEST_CONFLICT_RETRY_DELAY, MANIFEST_OPEN_TIMEOUT,
        MANIFEST_UPDATE_ATTEMPTS, MANIFEST_UPDATE_TIMEOUT, MAX_MANIFEST_BYTES, SiteManifestConfig,
    },
    funnels::{Funnel, Step},
    model::{EventName, Hostname, Site, SiteId, Sites},
};

pub struct Registry {
    current: ArcSwap<Sites>,
    config: SiteManifestConfig,
    client: Client,
    updates: Mutex<()>,
}

pub enum CreateError {
    Invalid(&'static str),
    Missing,
    Conflict(String),
    Unavailable(anyhow::Error),
}

struct Manifest {
    sites: Sites,
    etag: Option<String>,
}

impl Registry {
    pub fn snapshot(&self) -> Arc<Sites> {
        self.current.load_full()
    }

    pub async fn create(&self, host: Hostname) -> Result<(Site, bool), CreateError> {
        let mut site = Site::new(host);
        let created = self
            .update(|sites, ordered| {
                if let Some(existing) = ordered.iter().find(|existing| existing.host == site.host) {
                    site = existing.clone();
                    return Ok(false);
                }
                if sites.get(&site.id).is_some() {
                    return Err(CreateError::Conflict(format!(
                        "Site ID {} already exists",
                        site.id.as_str()
                    )));
                }
                ordered.push(site.clone());
                Ok(true)
            })
            .await?;
        Ok((site, created))
    }

    pub async fn set_goal(
        &self,
        id: &SiteId,
        name: &EventName,
        enabled: bool,
    ) -> Result<bool, CreateError> {
        if name.as_str() == EventName::PAGEVIEW {
            return Err(CreateError::Invalid(
                "pageview is reserved for page tracking",
            ));
        }
        self.update(|_, ordered| {
            let site = ordered
                .iter_mut()
                .find(|site| &site.id == id)
                .ok_or(CreateError::Missing)?;
            if site.goals.contains(name) == enabled {
                return Ok(false);
            }
            if enabled {
                site.goals.push(name.clone());
            } else {
                site.goals.retain(|goal| goal != name);
            }
            Ok(true)
        })
        .await
    }

    pub async fn set_funnel(
        &self,
        id: &SiteId,
        name: &EventName,
        steps: Option<Vec<Step>>,
        previous: Option<&[Step]>,
    ) -> Result<bool, CreateError> {
        let mut next = steps.map(|steps| Funnel {
            name: name.clone(),
            steps,
        });
        if let Some(funnel) = &mut next {
            funnel.prepare_for_save().map_err(CreateError::Invalid)?;
        }
        self.update(|_, ordered| {
            let site = ordered
                .iter_mut()
                .find(|site| &site.id == id)
                .ok_or(CreateError::Missing)?;
            apply_funnel_edit(&mut site.funnels, name, next.as_ref(), previous)
        })
        .await
    }

    async fn update(
        &self,
        mut edit: impl FnMut(&Sites, &mut Vec<Site>) -> Result<bool, CreateError>,
    ) -> Result<bool, CreateError> {
        tokio::time::timeout(MANIFEST_UPDATE_TIMEOUT, async {
            let _update = self.updates.lock().await;
            for _ in 0..MANIFEST_UPDATE_ATTEMPTS {
                let manifest = self
                    .config
                    .get(&self.client)
                    .await
                    .and_then(|manifest| manifest.context("S3 site manifest disappeared"))
                    .map_err(CreateError::Unavailable)?;
                let mut ordered = manifest.sites.ordered().to_vec();
                if !edit(&manifest.sites, &mut ordered)? {
                    self.current.store(Arc::new(manifest.sites));
                    return Ok(false);
                }
                let etag = manifest
                    .etag
                    .context("S3 site manifest response did not include an ETag")
                    .map_err(CreateError::Unavailable)?;
                let json = serde_json::to_vec(&ordered)
                    .context("serialize updated site manifest")
                    .map_err(CreateError::Unavailable)?;
                if json.len() > MAX_MANIFEST_BYTES {
                    return Err(CreateError::Invalid("The site manifest would exceed 1 MiB"));
                }
                let sites = Sites::from_ordered(ordered).map_err(CreateError::Unavailable)?;
                let started = std::time::Instant::now();
                let result = self
                    .client
                    .put_object()
                    .bucket(&self.config.bucket)
                    .key(&self.config.key)
                    .if_match(etag)
                    .content_type("application/json")
                    .body(ByteStream::from(json))
                    .send()
                    .await;
                crate::metrics::manifest(
                    "put",
                    result.as_ref().map(|_| Some(200)).unwrap_or_else(|error| {
                        error
                            .raw_response()
                            .map(|response| response.status().as_u16())
                    }),
                    started,
                );
                match result {
                    Ok(_) => {
                        self.current.store(Arc::new(sites));
                        return Ok(true);
                    }
                    Err(error)
                        if matches!(
                            error
                                .raw_response()
                                .map(|response| response.status().as_u16()),
                            Some(409 | 412)
                        ) => {}
                    Err(error) => {
                        return Err(CreateError::Unavailable(
                            anyhow::Error::new(error).context("update the S3 site manifest"),
                        ));
                    }
                }
            }
            Err(CreateError::Unavailable(anyhow::anyhow!(
                "concurrent S3 site updates did not settle"
            )))
        })
        .await
        .map_err(|error| CreateError::Unavailable(error.into()))?
    }
}

fn apply_funnel_edit(
    funnels: &mut Vec<Funnel>,
    name: &EventName,
    next: Option<&Funnel>,
    previous: Option<&[Step]>,
) -> Result<bool, CreateError> {
    let index = funnels.iter().position(|f| &f.name == name);
    let current = index.map(|i| &funnels[i]);
    if current == next {
        return Ok(false);
    }
    if current.map(|f| f.steps.as_slice()) != previous {
        return Err(CreateError::Conflict(
            "This funnel has changed. Reload settings before saving.".into(),
        ));
    }
    match (index, next) {
        (Some(i), Some(f)) => funnels[i] = f.clone(),
        (None, Some(f)) => funnels.push(f.clone()),
        (Some(i), None) => {
            funnels.remove(i);
        }
        (None, None) => return Ok(false),
    }
    Ok(true)
}

impl SiteManifestConfig {
    pub async fn open(self, endpoint: &Url, url_style: &str) -> Result<Registry> {
        tokio::time::timeout(MANIFEST_OPEN_TIMEOUT, self.open_inner(endpoint, url_style))
            .await
            .context("timed out loading the S3 site manifest")?
    }

    async fn open_inner(mut self, endpoint: &Url, url_style: &str) -> Result<Registry> {
        let sdk = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let client = Client::from_conf(
            aws_sdk_s3::config::Builder::from(&sdk)
                .endpoint_url(endpoint.as_str())
                .force_path_style(url_style == "path")
                .build(),
        );

        let sites = self.read_or_initialize(&client).await?;
        Ok(Registry {
            current: ArcSwap::from_pointee(sites),
            config: self,
            client,
            updates: Mutex::new(()),
        })
    }

    async fn read_or_initialize(&mut self, client: &Client) -> Result<Sites> {
        let bootstrap = self.bootstrap.take();
        if let Some(manifest) = self.get(client).await? {
            return Ok(manifest.sites);
        }
        let bootstrap = bootstrap.context(
            "S3 site manifest is missing; provision it or enable BUCKETSTREAM_AUTO_SETUP",
        )?;
        let seed = match bootstrap {
            BootstrapSites::File(path) => {
                let mut seed = Vec::new();
                File::open(&path)
                    .with_context(|| format!("open bootstrap sites file {}", path.display()))?
                    .take(MAX_MANIFEST_BYTES as u64 + 1)
                    .read_to_end(&mut seed)
                    .with_context(|| format!("read bootstrap sites file {}", path.display()))?;
                seed
            }
            BootstrapSites::Inline(json) => json
                .context("set BUCKETSTREAM_BOOTSTRAP_SITES_JSON or BUCKETSTREAM_BOOTSTRAP_SITES_FILE to initialize the missing site manifest")?
                .into_bytes(),
        };
        ensure!(
            seed.len() <= MAX_MANIFEST_BYTES,
            "site manifest exceeds 1 MiB"
        );
        let sites = Sites::from_bootstrap(&seed).context("invalid bootstrap sites")?;
        let canonical_seed = serde_json::to_vec(sites.ordered())?;

        ensure!(
            canonical_seed.len() <= MAX_MANIFEST_BYTES,
            "generated site manifest exceeds 1 MiB"
        );
        for _ in 0..MANIFEST_UPDATE_ATTEMPTS {
            let started = std::time::Instant::now();
            let result = client
                .put_object()
                .bucket(&self.bucket)
                .key(&self.key)
                .if_none_match("*")
                .content_type("application/json")
                .body(ByteStream::from(canonical_seed.clone()))
                .send()
                .await;

            crate::metrics::manifest(
                "put",
                result.as_ref().map(|_| Some(200)).unwrap_or_else(|error| {
                    error
                        .raw_response()
                        .map(|response| response.status().as_u16())
                }),
                started,
            );
            match result {
                Ok(_) => return Ok(sites),
                Err(error) => match error
                    .raw_response()
                    .map(|response| response.status().as_u16())
                {
                    Some(412) => {
                        return self
                            .get(client)
                            .await?
                            .map(|manifest| manifest.sites)
                            .context("S3 site manifest disappeared after a concurrent write");
                    }
                    Some(409) => {
                        if let Some(winner) = self.get(client).await? {
                            return Ok(winner.sites);
                        }
                        tokio::time::sleep(MANIFEST_CONFLICT_RETRY_DELAY).await;
                    }
                    _ => return Err(error).context("conditionally create the S3 site manifest"),
                },
            }
        }
        bail!("concurrent S3 site manifest writes did not settle")
    }

    async fn get(&self, client: &Client) -> Result<Option<Manifest>> {
        let started = std::time::Instant::now();
        let result = client
            .get_object()
            .bucket(&self.bucket)
            .key(&self.key)
            .send()
            .await;
        crate::metrics::manifest(
            "get",
            result.as_ref().map(|_| Some(200)).unwrap_or_else(|error| {
                error
                    .raw_response()
                    .map(|response| response.status().as_u16())
            }),
            started,
        );
        let object = match result {
            Ok(object) => object,
            Err(error)
                if error
                    .as_service_error()
                    .is_some_and(|error| error.is_no_such_key()) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error).context("read the S3 site manifest"),
        };
        let mut json = Vec::new();
        let mut body = object.body;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.context("read the S3 site manifest body")?;
            ensure!(
                chunk.len() <= MAX_MANIFEST_BYTES - json.len(),
                "site manifest exceeds 1 MiB"
            );
            json.extend_from_slice(&chunk);
        }
        Ok(Some(Manifest {
            sites: Sites::parse(&json)?,
            etag: object.e_tag,
        }))
    }
}

#[cfg(test)]
mod funnel_edit_tests {
    use super::*;
    #[test]
    fn concurrent_changes_reject_stale_edits_and_allow_retries() {
        let first = Funnel {
            name: "Purchase".to_owned().try_into().unwrap(),
            steps: vec![Step::Page("/cart".into()), Step::Page("/done".into())],
        };
        let updated = Funnel {
            steps: vec![Step::Page("/checkout".into()), Step::Page("/done".into())],
            ..first.clone()
        };
        let mut funnels = vec![];
        assert!(matches!(
            apply_funnel_edit(&mut funnels, &first.name, Some(&first), None),
            Ok(true)
        ));
        assert!(matches!(
            apply_funnel_edit(
                &mut funnels,
                &first.name,
                Some(&updated),
                Some(&first.steps)
            ),
            Ok(true)
        ));
        assert!(matches!(
            apply_funnel_edit(
                &mut funnels,
                &first.name,
                Some(&updated),
                Some(&first.steps)
            ),
            Ok(false)
        ));
        assert!(matches!(
            apply_funnel_edit(&mut funnels, &first.name, None, Some(&first.steps)),
            Err(CreateError::Conflict(_))
        ));
        assert_eq!(funnels.as_slice(), std::slice::from_ref(&updated));
        assert!(matches!(
            apply_funnel_edit(&mut funnels, &first.name, None, Some(&updated.steps)),
            Ok(true)
        ));
        assert!(matches!(
            apply_funnel_edit(&mut funnels, &first.name, None, Some(&updated.steps)),
            Ok(false)
        ));
    }
}
