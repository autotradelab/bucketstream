use std::{fs::File, io::Read, sync::Arc, time::Duration};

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
    sites: Arc<Sites>,
    etag: Option<String>,
}

// Leave time in the update budget to read back a PUT whose response was lost.
const MANIFEST_PUT_TIMEOUT: Duration = Duration::from_secs(4);

impl Registry {
    #[cfg(test)]
    pub(crate) fn for_test(sites: Sites, endpoint: &str) -> Self {
        use aws_sdk_s3::config::{Credentials, Region, retry::RetryConfig};

        Self {
            current: ArcSwap::from_pointee(sites),
            config: SiteManifestConfig {
                bucket: "test-bucket".into(),
                key: "sites.json".into(),
                bootstrap: None,
            },
            client: Client::from_conf(
                aws_sdk_s3::config::Builder::new()
                    .behavior_version_latest()
                    .endpoint_url(endpoint)
                    .force_path_style(true)
                    .region(Region::new("us-east-1"))
                    .credentials_provider(Credentials::new("test", "test", None, None, "test"))
                    .retry_config(RetryConfig::disabled())
                    .build(),
            ),
            updates: Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> Arc<Sites> {
        self.current.load_full()
    }

    fn remember(&self, sites: Arc<Sites>) {
        // Keep the existing snapshot identity for report cache keys if nothing changed.
        if self.current.load().ordered() != sites.ordered() {
            self.current.store(sites);
        }
    }

    async fn read_manifest(&self) -> Result<Manifest, CreateError> {
        self.config
            .get(&self.client)
            .await
            .and_then(|manifest| manifest.context("S3 site manifest disappeared"))
            .map_err(CreateError::Unavailable)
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
            let mut manifest = self.read_manifest().await?;
            for _ in 0..MANIFEST_UPDATE_ATTEMPTS {
                self.remember(manifest.sites.clone());
                let mut ordered = manifest.sites.ordered().to_vec();
                if !edit(&manifest.sites, &mut ordered)? {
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
                let put = self
                    .client
                    .put_object()
                    .bucket(&self.config.bucket)
                    .key(&self.config.key)
                    .if_match(etag)
                    .content_type("application/json")
                    .body(ByteStream::from(json))
                    .send();
                let result = tokio::time::timeout(MANIFEST_PUT_TIMEOUT, put).await;
                let status = match &result {
                    Ok(Ok(_)) => Some(200),
                    Ok(Err(error)) => error
                        .raw_response()
                        .map(|response| response.status().as_u16()),
                    Err(_) => None,
                };
                crate::metrics::manifest("put", status, started);
                let error = match result {
                    Ok(Ok(_)) => {
                        self.remember(Arc::new(sites));
                        return Ok(true);
                    }
                    Ok(Err(error)) => anyhow::Error::new(error),
                    Err(error) => anyhow::Error::new(error).context("site manifest PUT timed out"),
                };
                // Even a precondition failure can follow a successful SDK attempt with a lost
                // response. Read the stored state before reporting failure or retrying the edit.
                manifest = match self.read_manifest().await {
                    Ok(actual) => actual,
                    Err(_) => {
                        return Err(CreateError::Unavailable(
                            error.context("update the S3 site manifest and read back its state"),
                        ));
                    }
                };
                let landed = manifest.sites.ordered() == sites.ordered();
                self.remember(manifest.sites.clone());
                if landed {
                    return Ok(true);
                }
                if !matches!(status, Some(409 | 412)) {
                    return Err(CreateError::Unavailable(
                        error.context("update the S3 site manifest"),
                    ));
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
            current: ArcSwap::from(sites),
            config: self,
            client,
            updates: Mutex::new(()),
        })
    }

    async fn read_or_initialize(&mut self, client: &Client) -> Result<Arc<Sites>> {
        let bootstrap = self.bootstrap.take();
        if let Some(manifest) = self.get(client).await? {
            return Ok(manifest.sites);
        }
        let bootstrap = bootstrap.context(
            "S3 site manifest is missing; provision it or enable BUCKETSTREAM_AUTO_SETUP",
        )?;
        let (seed, source) = match bootstrap {
            BootstrapSites::File(path) => {
                let source = format!("BUCKETSTREAM_BOOTSTRAP_SITES_FILE at {}", path.display());
                let mut seed = Vec::new();
                File::open(&path)
                    .with_context(|| format!("open {source}"))?
                    .take(MAX_MANIFEST_BYTES as u64 + 1)
                    .read_to_end(&mut seed)
                    .with_context(|| format!("read {source}"))?;
                (seed, source)
            }
            BootstrapSites::Inline(json) => {
                let seed = json.context(
                    "set BUCKETSTREAM_BOOTSTRAP_SITES_JSON or BUCKETSTREAM_BOOTSTRAP_SITES_FILE to initialize the missing site manifest",
                )?;
                (
                    seed.into_bytes(),
                    "BUCKETSTREAM_BOOTSTRAP_SITES_JSON".to_owned(),
                )
            }
        };
        ensure!(
            seed.len() <= MAX_MANIFEST_BYTES,
            "site manifest exceeds 1 MiB in {source}"
        );
        let sites = Sites::from_bootstrap(&seed)
            .with_context(|| format!("invalid bootstrap sites in {source}"))?;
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
                Ok(_) => return Ok(Arc::new(sites)),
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
            sites: Arc::new(Sites::parse(&json)?),
            etag: object.e_tag,
        }))
    }
}

#[cfg(test)]
mod funnel_edit_tests {
    use super::*;

    #[actix_web::test]
    async fn reconciles_a_committed_put_with_an_error_response_and_refreshes_on_conflict()
    -> Result<()> {
        use actix_web::{App, HttpResponse, HttpServer, web};
        use std::{net::TcpListener, sync::Mutex as SyncMutex};

        let initial = br#"[{"id":"one","host":"one.test"}]"#.to_vec();
        let stored = web::Data::new(SyncMutex::new(initial.clone()));
        let server_state = stored.clone();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("http://{}", listener.local_addr()?);
        let server = HttpServer::new(move || {
            App::new()
                .app_data(server_state.clone())
                .route(
                    "/{bucket}/{key}",
                    web::get().to(|stored: web::Data<SyncMutex<Vec<u8>>>| async move {
                        HttpResponse::Ok()
                            .insert_header(("ETag", "\"manifest\""))
                            .body(stored.lock().unwrap().clone())
                    }),
                )
                .route(
                    "/{bucket}/{key}",
                    web::put().to(
                        |stored: web::Data<SyncMutex<Vec<u8>>>, body: web::Bytes| async move {
                            *stored.lock().unwrap() = body.to_vec();
                            HttpResponse::InternalServerError().finish()
                        },
                    ),
                )
        })
        .workers(1)
        .disable_signals()
        .listen(listener)?
        .run();
        let task = actix_web::rt::spawn(server);
        let registry = Registry::for_test(Sites::parse(&initial)?, &endpoint);
        let site = SiteId::try_from("one".to_owned())?;
        let name = EventName::try_from("Purchase".to_owned())?;
        let steps = |page: &str| vec![Step::Page(page.into()), Step::Page("/done".into())];
        assert!(matches!(
            registry
                .set_funnel(&site, &name, Some(steps("/cart")), None)
                .await,
            Ok(true)
        ));
        let mut external = registry.snapshot().ordered().to_vec();
        assert_eq!(external[0].funnels[0].steps, steps("/cart"));
        external[0].funnels[0].steps = steps("/checkout");
        *stored.lock().unwrap() = serde_json::to_vec(&external)?;
        assert!(matches!(
            registry
                .set_funnel(&site, &name, None, Some(&steps("/cart")))
                .await,
            Err(CreateError::Conflict(_))
        ));
        assert_eq!(
            registry.snapshot().ordered()[0].funnels[0].steps,
            steps("/checkout")
        );
        task.abort();
        Ok(())
    }

    #[actix_web::test]
    async fn manifest_edits_handle_idempotence_and_failed_conditional_writes() -> Result<()> {
        use actix_web::{App, HttpResponse, HttpServer, http::StatusCode, web};
        use std::{net::TcpListener, sync::Mutex as SyncMutex};

        struct Object {
            body: Vec<u8>,
            etag: bool,
            put_status: StatusCode,
            writes: usize,
        }

        let initial = br#"[{"id":"one","host":"one.test"}]"#;
        let object = web::Data::new(SyncMutex::new(Object {
            body: initial.to_vec(),
            etag: true,
            put_status: StatusCode::OK,
            writes: 0,
        }));
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("http://{}", listener.local_addr()?);
        let server_state = object.clone();
        let server = HttpServer::new(move || {
            App::new().app_data(server_state.clone()).service(
                web::resource("/test-bucket/sites.json")
                    .route(
                        web::get().to(|object: web::Data<SyncMutex<Object>>| async move {
                            let object = object.lock().unwrap();
                            let mut response = HttpResponse::Ok();
                            if object.etag {
                                response.insert_header(("ETag", "\"manifest\""));
                            }
                            response.body(object.body.clone())
                        }),
                    )
                    .route(web::put().to(
                        |request: actix_web::HttpRequest,
                         object: web::Data<SyncMutex<Object>>,
                         body: web::Bytes| async move {
                            assert_eq!(request.headers().get("If-Match").unwrap(), "\"manifest\"");
                            let mut object = object.lock().unwrap();
                            object.writes += 1;
                            if object.put_status == StatusCode::OK {
                                object.body = body.to_vec();
                            }
                            HttpResponse::build(object.put_status).finish()
                        },
                    )),
            )
        })
        .workers(1)
        .disable_signals()
        .listen(listener)?
        .run();
        let task = actix_web::rt::spawn(server);
        let registry = Registry::for_test(Sites::parse(initial)?, &endpoint);
        let site = "one".to_owned().try_into()?;
        let goal = "signup".to_owned().try_into()?;
        assert!(matches!(
            registry.set_goal(&site, &goal, true).await,
            Ok(true)
        ));
        assert!(matches!(
            registry.set_goal(&site, &goal, true).await,
            Ok(false)
        ));
        assert_eq!(object.lock().unwrap().writes, 1);

        object.lock().unwrap().etag = false;
        let Err(CreateError::Unavailable(error)) = registry.set_goal(&site, &goal, false).await
        else {
            panic!("a write without an ETag must fail");
        };
        assert!(
            error.to_string().contains("did not include an ETag"),
            "{error:#}"
        );
        assert_eq!(object.lock().unwrap().writes, 1);

        {
            let mut object = object.lock().unwrap();
            object.etag = true;
            object.put_status = StatusCode::PRECONDITION_FAILED;
        }
        let Err(CreateError::Unavailable(error)) = registry.set_goal(&site, &goal, false).await
        else {
            panic!("persistent contention must fail");
        };
        assert!(error.to_string().contains("did not settle"), "{error:#}");
        assert_eq!(object.lock().unwrap().writes, 1 + MANIFEST_UPDATE_ATTEMPTS);
        assert_eq!(registry.snapshot().ordered()[0].goals, vec![goal]);
        let mut large_site = serde_json::json!([{"id":"one","host":"one.test","goals":[]}]);
        let empty_size = serde_json::to_vec(&large_site)?.len();
        let goals = large_site[0]["goals"].as_array_mut().unwrap();
        let available = MAX_MANIFEST_BYTES - empty_size + 1;
        let per_goal = 100;
        for index in 0..available / per_goal {
            goals.push(serde_json::Value::String(format!(
                "goal-{index:05}-{:0<86}",
                "event"
            )));
        }
        let remaining = available % per_goal;
        if remaining >= 9 {
            goals.push(serde_json::Value::String(format!(
                "{:0<width$}",
                "filler",
                width = remaining - 3
            )));
        }
        let body = serde_json::to_vec(&large_site)?;
        assert!(body.len() <= MAX_MANIFEST_BYTES);
        object.lock().unwrap().body = body;
        let next_goal = "another-event".to_owned().try_into()?;
        assert!(matches!(
            registry.set_goal(&site, &next_goal, true).await,
            Err(CreateError::Invalid("The site manifest would exceed 1 MiB"))
        ));
        assert_eq!(object.lock().unwrap().writes, 1 + MANIFEST_UPDATE_ATTEMPTS);
        task.abort();
        Ok(())
    }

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
