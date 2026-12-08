use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use aws_sdk_s3::{Client, primitives::ByteStream};
use duckdb::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    config::{ArchiveConfig, DUCKLAKE_CATALOG_FILE},
    model::Sequence,
};

const CHUNK_BYTES: usize = 32 * 1024;
const MANIFEST_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Manifest {
    format: u8,
    archive: String,
    watermark: i64,
    #[serde(default)]
    snapshot_id: Option<i64>,
    catalog_bytes: u64,
    chunks: Vec<String>,
}

struct Remote {
    manifest: Manifest,
    etag: String,
}

struct TemporaryCatalog(PathBuf);

impl TemporaryCatalog {
    fn new(directory: &Path) -> Self {
        Self(directory.join(format!(".catalog-{}.duckdb", uuid::Uuid::new_v4())))
    }
}

impl Drop for TemporaryCatalog {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub struct CatalogCheckpoint {
    client: Client,
    bucket: String,
    archive: String,
    data_prefix: String,
    prefix: String,
    directory: PathBuf,
    runtime: tokio::runtime::Handle,
    remote: Option<Remote>,
    pending: Option<Manifest>,
}

impl CatalogCheckpoint {
    pub async fn open(directory: &Path, config: &ArchiveConfig) -> Result<Option<Self>> {
        match std::env::var("BUCKETSTREAM_DUCKLAKE_CHECKPOINTS").as_deref() {
            Ok("true") | Err(std::env::VarError::NotPresent) => {}
            Ok("false") => return Ok(None),
            _ => anyhow::bail!("BUCKETSTREAM_DUCKLAKE_CHECKPOINTS must be true or false"),
        }
        let sdk = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let client = Client::from_conf(
            aws_sdk_s3::config::Builder::from(&sdk)
                .endpoint_url(config.endpoint.as_str())
                .force_path_style(config.url_style == "path")
                .timeout_config(
                    aws_sdk_s3::config::timeout::TimeoutConfig::builder()
                        .operation_timeout(Duration::from_secs(8))
                        .build(),
                )
                .build(),
        );
        let data_prefix = config.data_path.path().trim_matches('/').to_owned();
        ensure!(
            !data_prefix.is_empty(),
            "catalog checkpoints require a dedicated S3 archive prefix"
        );
        let mut checkpoint = Self {
            client,
            bucket: config
                .data_path
                .host_str()
                .context("missing archive bucket")?
                .to_owned(),
            archive: config.data_path.as_str().to_owned(),
            prefix: format!("{data_prefix}/_bucketstream/catalog-v1/"),
            data_prefix,
            directory: directory.to_owned(),
            runtime: tokio::runtime::Handle::current(),
            remote: None,
            pending: None,
        };
        checkpoint.remote = checkpoint.read_remote().await?;
        let catalog = directory.join(DUCKLAKE_CATALOG_FILE);
        if !catalog.try_exists()? {
            if let Some(remote) = &checkpoint.remote {
                checkpoint.restore(&remote.manifest, &catalog).await?;
            } else {
                let objects = checkpoint
                    .client
                    .list_objects_v2()
                    .bucket(&checkpoint.bucket)
                    .prefix(format!("{}/", checkpoint.data_prefix))
                    .max_keys(1)
                    .send()
                    .await
                    .context("check for an existing DuckLake archive")?;
                ensure!(
                    objects.contents().is_empty(),
                    "archive files exist without a local catalog or an S3 checkpoint"
                );
            }
        }
        Ok(Some(checkpoint))
    }

    fn key(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }

    async fn read_remote(&self) -> Result<Option<Remote>> {
        let object = match self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(self.key("latest.json"))
            .send()
            .await
        {
            Ok(object) => object,
            Err(error)
                if error
                    .as_service_error()
                    .is_some_and(|err| err.is_no_such_key()) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error).context("read S3 catalog checkpoint manifest"),
        };
        let etag = object
            .e_tag()
            .context("missing catalog checkpoint ETag")?
            .to_owned();
        let data = limited_body(object.body, MANIFEST_BYTES).await?;
        let manifest: Manifest = serde_json::from_slice(&data)?;
        ensure!(
            manifest.format == 1
                && manifest.archive == self.archive
                && manifest.watermark >= 0
                && manifest.catalog_bytes > 0
                && manifest.catalog_bytes.div_ceil(CHUNK_BYTES as u64)
                    == manifest.chunks.len() as u64,
            "invalid catalog checkpoint manifest"
        );
        Ok(Some(Remote { manifest, etag }))
    }

    async fn restore(&self, manifest: &Manifest, target: &Path) -> Result<()> {
        let temporary = TemporaryCatalog::new(&self.directory);
        let mut file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&temporary.0)?;
        let mut offsets = HashMap::new();
        let mut buffer = vec![0; CHUNK_BYTES];
        for (index, digest) in manifest.chunks.iter().enumerate() {
            let position = index as u64 * CHUNK_BYTES as u64;
            let size = (manifest.catalog_bytes - position).min(CHUNK_BYTES as u64) as usize;
            if let Some(&(offset, length)) = offsets.get(digest) {
                ensure!(length == size, "catalog chunk length mismatch");
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(&mut buffer[..size])?;
                file.seek(SeekFrom::Start(position))?;
                file.write_all(&buffer[..size])?;
                continue;
            }

            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid checkpoint chunk digest"
            );
            let object = self
                .client
                .get_object()
                .bucket(&self.bucket)
                .key(self.key(&format!("chunks/{digest}")))
                .send()
                .await
                .context("download catalog chunk")?;
            let bytes = limited_body(object.body, CHUNK_BYTES).await?;
            ensure!(
                bytes.len() == size && chunk_digest(&bytes) == *digest,
                "catalog chunk checksum or length mismatch"
            );
            file.write_all(&bytes)?;
            offsets.insert(digest, (position, size));
        }
        file.sync_all()?;
        fs::rename(&temporary.0, target)?;
        println!(
            "Restored DuckLake catalog checkpoint through sequence {}",
            manifest.watermark
        );
        println!(
            "Fetched {} distinct checkpoint chunks for {} positions",
            offsets.len(),
            manifest.chunks.len()
        );
        Ok(())
    }

    pub fn sync(&mut self, lake: &Connection, watermark: Sequence) -> Result<()> {
        self.runtime
            .clone()
            .block_on(self.save_version(lake, watermark, false))
    }

    pub fn sync_before_cleanup(&mut self, lake: &Connection, watermark: Sequence) -> Result<()> {
        // Snapshot expiration can change file references without advancing the snapshot ID.
        self.runtime
            .clone()
            .block_on(self.save_version(lake, watermark, true))
    }

    pub async fn save(&mut self, lake: &Connection, watermark: Sequence) -> Result<()> {
        self.save_version(lake, watermark, false).await
    }

    async fn save_version(
        &mut self,
        lake: &Connection,
        watermark: Sequence,
        force: bool,
    ) -> Result<()> {
        let snapshot_id: i64 = lake.query_row(
            "SELECT max(snapshot_id) FROM ducklake_snapshots('archive')",
            [],
            |row| row.get(0),
        )?;
        if let Some(pending) = &self.pending {
            let actual = self.read_remote().await?;
            if actual.as_ref().is_some_and(|r| r.manifest == *pending) {
                self.remote = actual;
            } else {
                ensure!(
                    actual.as_ref().map(|r| &r.etag) == self.remote.as_ref().map(|r| &r.etag),
                    "another writer advanced the catalog checkpoint"
                );
            }
            self.pending = None;
        }
        if let Some(remote) = &self.remote {
            ensure!(
                watermark.0 >= remote.manifest.watermark,
                "local DuckLake catalog is older than its S3 checkpoint"
            );
            ensure!(
                remote
                    .manifest
                    .snapshot_id
                    .is_none_or(|id| snapshot_id >= id),
                "local DuckLake snapshot is older than its S3 checkpoint"
            );
            if !force
                && watermark.0 == remote.manifest.watermark
                && remote.manifest.snapshot_id == Some(snapshot_id)
            {
                return Ok(());
            }
        }

        let checkpoint = TemporaryCatalog::new(&self.directory);
        copy_catalog(lake, &checkpoint.0)?;
        let mut file = File::open(&checkpoint.0)?;
        let mut known: HashSet<_> = self
            .remote
            .iter()
            .flat_map(|r| r.manifest.chunks.iter().cloned())
            .collect();
        let mut manifest = Manifest {
            format: 1,
            archive: self.archive.clone(),
            watermark: watermark.0,
            snapshot_id: Some(snapshot_id),
            catalog_bytes: file.metadata()?.len(),
            chunks: Vec::new(),
        };
        let mut uploaded = 0;
        loop {
            let mut chunk = Vec::with_capacity(CHUNK_BYTES);
            Read::by_ref(&mut file)
                .take(CHUNK_BYTES as u64)
                .read_to_end(&mut chunk)?;
            if chunk.is_empty() {
                break;
            }
            let digest = chunk_digest(&chunk);
            if known.insert(digest.clone()) {
                uploaded += chunk.len();
                // A concurrent upload to the same content address writes identical bytes.
                self.client
                    .put_object()
                    .bucket(&self.bucket)
                    .key(self.key(&format!("chunks/{digest}")))
                    .body(ByteStream::from(chunk))
                    .send()
                    .await
                    .context("upload catalog chunk")?;
            }
            manifest.chunks.push(digest);
        }
        let bytes = serde_json::to_vec(&manifest)?;
        ensure!(
            bytes.len() <= MANIFEST_BYTES,
            "catalog checkpoint manifest exceeds size budget"
        );
        self.pending = Some(manifest.clone());
        let put = |body| {
            self.client
                .put_object()
                .bucket(&self.bucket)
                .key(self.key("latest.json"))
                .content_type("application/json")
                .body(ByteStream::from(body))
        };
        let published = match &self.remote {
            None => put(bytes).if_none_match("*").send().await,
            Some(remote) => {
                let etag = &remote.etag;
                let unquoted = etag.strip_prefix('"').and_then(|tag| tag.strip_suffix('"'));
                if let Some(unquoted) = unquoted {
                    match put(bytes.clone()).if_match(etag).send().await {
                        // Some S3-compatible endpoints require the unquoted ETag.
                        // Both attempts condition the write on the same object version.
                        Err(error)
                            if error
                                .raw_response()
                                .is_some_and(|response| response.status().as_u16() == 412) =>
                        {
                            put(bytes).if_match(unquoted).send().await
                        }
                        result => result,
                    }
                } else {
                    put(bytes).if_match(etag).send().await
                }
            }
        }
        .context("publish S3 catalog checkpoint manifest")?;
        let etag = published
            .e_tag()
            .context("missing published checkpoint ETag")?
            .to_owned();
        self.remote = Some(Remote { manifest, etag });
        self.pending = None;
        println!(
            "Published DuckLake catalog checkpoint through sequence {} (snapshot {snapshot_id}); uploaded {uploaded} chunk bytes",
            watermark.0
        );
        Ok(())
    }
}

fn chunk_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .flat_map(|byte| [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]])
        .map(char::from)
        .collect()
}

fn copy_catalog(lake: &Connection, backup: &Path) -> Result<()> {
    let path = backup
        .to_str()
        .context("catalog checkpoint path must be UTF-8")?
        .replace('\'', "''");
    lake.execute_batch(&format!("ATTACH '{path}' AS catalog_checkpoint"))?;
    let copied = lake.execute_batch(
        "COPY FROM DATABASE __ducklake_metadata_archive TO catalog_checkpoint; CHECKPOINT catalog_checkpoint;",
    );
    let detached = lake.execute_batch("DETACH catalog_checkpoint");
    copied.context("make a consistent copy of the DuckLake metadata database")?;
    detached.context("close the DuckLake catalog copy")?;
    Ok(())
}

async fn limited_body(mut body: ByteStream, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.context("read catalog checkpoint object")?;
        ensure!(
            chunk.len() <= limit - bytes.len(),
            "catalog checkpoint object exceeds size budget"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
