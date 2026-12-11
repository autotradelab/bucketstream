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
const JOURNAL: &str = "catalog-checkpoint.json";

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

// An ETag protects a running writer, but a stale disk can read a newer ETag
// on restart. Remember the precise checkpoint this disk was built from.
#[derive(Debug, Serialize, Deserialize)]
struct Lineage {
    archive: String,
    published: Option<String>,
    publishing: Option<String>,
}

fn identity(manifest: &Manifest) -> Result<String> {
    Ok(chunk_digest(&serde_json::to_vec(manifest)?))
}

impl Lineage {
    fn verify(&self, archive: &str, remote: Option<&Manifest>) -> Result<()> {
        let current = remote.map(identity).transpose()?;
        ensure!(
            self.archive == archive
                && (current == self.published || (current.is_some() && current == self.publishing)),
            "S3 checkpoint diverged from this data directory; preserve this volume and inspect both histories before recovery"
        );
        Ok(())
    }

    fn store(&self, directory: &Path) -> Result<()> {
        let temporary = TemporaryCatalog::new(directory);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary.0)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary.0, directory.join(JOURNAL))?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }
}

// One-time upgrade from releases without a local journal. A shared numeric
// snapshot ID alone cannot distinguish two branches after a disk replacement.
fn verify_legacy_catalog(catalog: &Path, restored: &Path) -> Result<()> {
    let db = Connection::open(catalog)?;
    let backup = restored
        .to_str()
        .context("checkpoint path must be UTF-8")?
        .replace('\'', "''");
    db.execute_batch(&format!(
        "ATTACH '{backup}' AS published (TYPE duckdb, READ_ONLY)"
    ))?;
    let shared: bool = db.query_row(
        "WITH head AS (SELECT max(snapshot_id) AS id FROM published.ducklake_snapshot)
         SELECT EXISTS(
             SELECT * FROM published.ducklake_snapshot
             WHERE snapshot_id = (SELECT id FROM head)
             INTERSECT SELECT * FROM main.ducklake_snapshot
         ) AND NOT EXISTS (
             SELECT data_file_id, table_id, begin_snapshot, path FROM published.ducklake_data_file
             WHERE end_snapshot IS NULL
             EXCEPT
             SELECT data_file_id, table_id, begin_snapshot, path FROM main.ducklake_data_file, head
             WHERE begin_snapshot <= id AND (end_snapshot IS NULL OR end_snapshot > id)
         )",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        shared,
        "local DuckLake history does not contain the published snapshot"
    );
    Ok(())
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
    pub journal: crate::ingest_journal::Journal,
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
        let bucket = config
            .data_path
            .host_str()
            .context("missing archive bucket")?
            .to_owned();
        let mut checkpoint = Self {
            journal: crate::ingest_journal::Journal::new(
                client.clone(),
                bucket.clone(),
                &data_prefix,
            ),
            client,
            bucket,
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
        let exists = catalog.try_exists()?;
        let journal = directory.join(JOURNAL);
        let remote = checkpoint.remote.as_ref().map(|r| &r.manifest);
        if journal.try_exists()? {
            let lineage: Lineage = serde_json::from_reader(File::open(journal)?)?;
            lineage.verify(&checkpoint.archive, remote)?;
        } else if let Some(manifest) = remote {
            if exists {
                let backup = TemporaryCatalog::new(directory);
                checkpoint.restore(manifest, &backup.0).await?;
                verify_legacy_catalog(&catalog, &backup.0)?;
            } else {
                ensure!(
                    !directory.join(crate::config::SPOOL_FILE).try_exists()?,
                    "unpaired SQLite spool; preserve the volume and restore the matching catalog"
                );
            }
        }
        if !exists {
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
        checkpoint.record(remote, None)?;
        Ok(Some(checkpoint))
    }

    fn record(&self, published: Option<&Manifest>, publishing: Option<&Manifest>) -> Result<()> {
        Lineage {
            archive: self.archive.clone(),
            published: published.map(identity).transpose()?,
            publishing: publishing.map(identity).transpose()?,
        }
        .store(&self.directory)
        .context("persist local checkpoint lineage")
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
                self.record(Some(pending), None)?;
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
        // If the process dies during PUT, either exact manifest can be live.
        self.record(self.remote.as_ref().map(|r| &r.manifest), Some(&manifest))?;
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
        self.record(Some(&manifest), None)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_recorded_heads_may_survive_a_restart() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("lineage-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir)?;
        let published = Manifest {
            format: 1,
            archive: "s3://bucket/events/".to_owned(),
            watermark: 5,
            snapshot_id: Some(42),
            catalog_bytes: 1,
            chunks: vec![chunk_digest(b"a")],
        };
        let mut candidate = published.clone();
        candidate.chunks[0] = chunk_digest(b"b");
        let mut fork = candidate.clone();
        fork.chunks[0] = chunk_digest(b"c");
        let archive = &published.archive;
        let mut journal = Lineage {
            archive: archive.clone(),
            published: Some(identity(&published)?),
            publishing: Some(identity(&candidate)?),
        };
        journal.store(&dir)?;
        let saved: Lineage = serde_json::from_reader(File::open(dir.join(JOURNAL))?)?;
        saved.verify(archive, Some(&published))?;
        saved.verify(archive, Some(&candidate))?;
        assert!(saved.verify(archive, Some(&fork)).is_err());
        assert!(saved.verify(archive, None).is_err());
        assert!(
            saved
                .verify("s3://other/events/", Some(&published))
                .is_err()
        );
        journal.published = journal.publishing.take();
        journal.store(&dir)?;
        let saved: Lineage = serde_json::from_reader(File::open(dir.join(JOURNAL))?)?;
        saved.verify(archive, Some(&candidate))?;
        assert!(saved.verify(archive, Some(&published)).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn adoption_requires_matching_snapshot_and_active_files() -> Result<()> {
        let dir = std::env::temp_dir();
        let local = TemporaryCatalog::new(&dir);
        let published = TemporaryCatalog::new(&dir);
        for path in [&local.0, &published.0] {
            Connection::open(path)?.execute_batch(
                "CREATE TABLE ducklake_snapshot AS SELECT 1 AS snapshot_id, 123 AS snapshot_time;
                 CREATE TABLE ducklake_data_file AS SELECT 0 AS data_file_id, 2 AS table_id,
                     1 AS begin_snapshot, NULL::INTEGER AS end_snapshot, 'original.parquet' AS path;"
            )?;
        }
        Connection::open(&local.0)?.execute_batch(
            "INSERT INTO ducklake_snapshot VALUES (2, 456);
             UPDATE ducklake_data_file SET end_snapshot = 2;",
        )?;
        verify_legacy_catalog(&local.0, &published.0)?;
        Connection::open(&published.0)?
            .execute_batch("UPDATE ducklake_snapshot SET snapshot_time = 789;")?;
        assert!(verify_legacy_catalog(&local.0, &published.0).is_err());
        Connection::open(&published.0)?.execute_batch(
            "UPDATE ducklake_snapshot SET snapshot_time = 123;
             UPDATE ducklake_data_file SET path = 'different.parquet';",
        )?;
        assert!(verify_legacy_catalog(&local.0, &published.0).is_err());
        Ok(())
    }
}
