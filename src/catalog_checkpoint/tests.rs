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
        previous: vec![],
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
                 1 AS begin_snapshot, NULL::INTEGER AS end_snapshot, 'original.parquet' AS path;",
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

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
use aws_sdk_s3::config::{Credentials, Region, retry::RetryConfig};
use std::net::TcpListener;

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("checkpoint-tests-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct MockS3 {
    client: Client,
    server: actix_web::rt::task::JoinHandle<std::io::Result<()>>,
}

impl MockS3 {
    fn start(
        respond: impl Fn(HttpRequest, web::Bytes) -> HttpResponse + Send + Sync + 'static,
    ) -> Result<Self> {
        let respond = web::Data::new(respond);
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("http://{}", listener.local_addr()?);
        let server = HttpServer::new(move || {
            let respond = respond.clone();
            App::new().default_service(web::to(move |request, body| {
                let respond = respond.clone();
                async move { respond(request, body) }
            }))
        })
        .workers(1)
        .disable_signals()
        .listen(listener)?
        .run();
        let client = Client::from_conf(
            aws_sdk_s3::config::Builder::new()
                .behavior_version_latest()
                .endpoint_url(endpoint)
                .force_path_style(true)
                .region(Region::new("us-east-1"))
                .credentials_provider(Credentials::new("test", "test", None, None, "test"))
                .retry_config(RetryConfig::disabled())
                .build(),
        );
        Ok(Self {
            client,
            server: actix_web::rt::spawn(server),
        })
    }

    async fn open(&self, directory: &TestDirectory) -> Result<CatalogCheckpoint> {
        let archive = "s3://bucket/events/".parse()?;
        CatalogCheckpoint::open_with_client(&directory.0, &archive, self.client.clone()).await
    }
}

impl Drop for MockS3 {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn manifest(watermark: i64, data: &[u8]) -> Manifest {
    Manifest {
        format: 1,
        archive: "s3://bucket/events/".into(),
        watermark,
        snapshot_id: Some(1),
        catalog_bytes: data.len() as u64,
        chunks: data.chunks(CHUNK_BYTES).map(chunk_digest).collect(),
        previous: vec![],
    }
}

fn object_missing() -> HttpResponse {
    HttpResponse::NotFound()
        .content_type("application/xml")
        .body("<Error><Code>NoSuchKey</Code></Error>")
}

fn empty_listing() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/xml")
        .body("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>")
}

fn manifest_response(body: Vec<u8>, etag: &'static str) -> HttpResponse {
    HttpResponse::Ok().insert_header(("ETag", etag)).body(body)
}

#[actix_web::test]
async fn restores_repeated_chunks_and_records_the_published_head() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = TestDirectory::new()?;
    let data = [vec![5; CHUNK_BYTES * 2], vec![7; 15]].concat();
    let published = manifest(100, &data);
    let response = serde_json::to_vec(&published)?;
    let first = published.chunks[0].clone();
    let last = published.chunks[2].clone();
    let downloads = std::sync::Arc::new(AtomicUsize::new(0));
    let observed = downloads.clone();
    let s3 = MockS3::start(move |request, _| {
        if request.path().ends_with("/latest.json") {
            manifest_response(response.clone(), "\"head\"")
        } else if request.path().ends_with(&first) {
            observed.fetch_add(1, Ordering::Relaxed);
            HttpResponse::Ok().body(vec![5; CHUNK_BYTES])
        } else if request.path().ends_with(&last) {
            observed.fetch_add(1, Ordering::Relaxed);
            HttpResponse::Ok().body(vec![7; 15])
        } else {
            object_missing()
        }
    })?;

    let checkpoint = s3.open(&dir).await?;
    assert_eq!(fs::read(dir.0.join(DUCKLAKE_CATALOG_FILE))?, data);
    assert_eq!(downloads.load(Ordering::Relaxed), 2);
    assert_eq!(checkpoint.remote.unwrap().manifest, published);
    let lineage: Lineage = serde_json::from_reader(File::open(dir.0.join(JOURNAL))?)?;
    assert_eq!(lineage.published, Some(identity(&published)?));
    assert_eq!(lineage.publishing, None);
    Ok(())
}

#[actix_web::test]
async fn failed_restore_preserves_existing_catalog_and_removes_partial_download() -> Result<()> {
    for (response, reason) in [
        (
            Some(vec![8; 15]),
            "catalog chunk checksum or length mismatch",
        ),
        (
            Some(vec![7; 14]),
            "catalog chunk checksum or length mismatch",
        ),
        (None, "download catalog chunk"),
    ] {
        let dir = TestDirectory::new()?;
        let target = dir.0.join(DUCKLAKE_CATALOG_FILE);
        fs::write(&target, b"existing catalog")?;
        let expected = [vec![5; CHUNK_BYTES], vec![7; 15]].concat();
        let published = manifest(100, &expected);
        let payload = serde_json::to_vec(&published)?;
        let first = published.chunks[0].clone();
        let s3 = MockS3::start(move |request, _| {
            if request.path().ends_with("/latest.json") {
                manifest_response(payload.clone(), "\"head\"")
            } else if request.path().ends_with(&first) {
                HttpResponse::Ok().body(vec![5; CHUNK_BYTES])
            } else {
                response.as_ref().map_or_else(object_missing, |bytes| {
                    HttpResponse::Ok().body(bytes.clone())
                })
            }
        })?;
        let Err(error) = s3.open(&dir).await else {
            anyhow::bail!("restored a damaged catalog");
        };
        assert_eq!(error.to_string(), reason);
        assert_eq!(fs::read(&target)?, b"existing catalog");
        assert_eq!(fs::read_dir(&dir.0)?.count(), 1);
    }
    Ok(())
}

#[actix_web::test]
async fn rejects_invalid_checkpoint_metadata_and_unpaired_spool() -> Result<()> {
    let dir = TestDirectory::new()?;
    let good = manifest(100, b"catalog");
    let mut invalid = good.clone();
    invalid.watermark = -1;
    let mut wrong_archive = good.clone();
    wrong_archive.archive = "s3://other/prefix/".into();
    let mut wrong_size = good.clone();
    wrong_size.catalog_bytes += CHUNK_BYTES as u64;
    let mut invalid_digest = good.clone();
    invalid_digest.chunks[0] = "invalid-digest".into();

    for (checkpoint, reason) in [
        (invalid, "invalid catalog checkpoint manifest"),
        (wrong_archive, "invalid catalog checkpoint manifest"),
        (wrong_size, "invalid catalog checkpoint manifest"),
        (invalid_digest, "invalid checkpoint chunk digest"),
    ] {
        let payload = serde_json::to_vec(&checkpoint)?;
        let s3 = MockS3::start(move |_, _| manifest_response(payload.clone(), "\"head\""))?;
        let Err(error) = s3.open(&dir).await else {
            anyhow::bail!("accepted invalid checkpoint metadata");
        };
        assert_eq!(error.to_string(), reason);
        assert_eq!(fs::read_dir(&dir.0)?.count(), 0);
    }

    fs::write(dir.0.join(crate::config::SPOOL_FILE), b"unpaired spool")?;
    let payload = serde_json::to_vec(&good)?;
    let s3 = MockS3::start(move |_, _| manifest_response(payload.clone(), "\"head\""))?;
    let Err(error) = s3.open(&dir).await else {
        anyhow::bail!("accepted an unpaired spool");
    };
    assert!(error.to_string().contains("unpaired SQLite spool"));
    assert_eq!(fs::read_dir(&dir.0)?.count(), 1);
    Ok(())
}

#[actix_web::test]
async fn rejects_archive_objects_when_catalog_and_checkpoint_are_missing() -> Result<()> {
    let dir = TestDirectory::new()?;
    let s3 = MockS3::start(move |request, _| {
        if request.path().ends_with("/latest.json") {
            object_missing()
        } else {
            HttpResponse::Ok().content_type("application/xml").body(
                "<ListBucketResult><IsTruncated>false</IsTruncated>                <Contents><Key>events/event.parquet</Key></Contents></ListBucketResult>",
            )
        }
    })?;
    let Err(error) = s3.open(&dir).await else {
        anyhow::bail!("started against an archive without a catalog");
    };
    assert_eq!(
        error.to_string(),
        "archive files exist without a local catalog or an S3 checkpoint"
    );
    assert_eq!(fs::read_dir(&dir.0)?.count(), 0);
    Ok(())
}

#[actix_web::test]
async fn enforces_checkpoint_object_size_budget() -> Result<()> {
    assert_eq!(
        limited_body(ByteStream::from_static(b"123"), 3).await?,
        b"123"
    );
    assert_eq!(
        limited_body(ByteStream::from_static(b"1234"), 3)
            .await
            .unwrap_err()
            .to_string(),
        "catalog checkpoint object exceeds size budget"
    );
    Ok(())
}

// Supply only the catalog and snapshot query used by publishing so these
// tests exercise the S3 protocol without requiring a downloaded extension.
fn test_lake() -> Result<Connection> {
    let lake = Connection::open_in_memory()?;
    lake.execute_batch(
        "ATTACH ':memory:' AS __ducklake_metadata_archive;
         CREATE TABLE __ducklake_metadata_archive.ducklake_snapshot AS SELECT 1 AS snapshot_id;
         CREATE MACRO ducklake_snapshots(ignored_name) AS TABLE
             SELECT snapshot_id FROM __ducklake_metadata_archive.ducklake_snapshot;",
    )?;
    Ok(lake)
}

#[actix_web::test]
async fn chunk_upload_failure_does_not_publish_or_rewrite_lineage() -> Result<()> {
    use actix_web::http::Method;
    let dir = TestDirectory::new()?;
    let s3 = MockS3::start(|request, _| {
        if request.method() == Method::PUT {
            HttpResponse::ServiceUnavailable().finish()
        } else if request.path().ends_with("/latest.json") {
            object_missing()
        } else {
            empty_listing()
        }
    })?;
    let mut checkpoint = s3.open(&dir).await?;
    let lake = test_lake()?;
    let before = fs::read(dir.0.join(JOURNAL))?;
    let error = checkpoint.save(&lake, Sequence(10)).await.unwrap_err();
    assert_eq!(error.to_string(), "upload catalog chunk");
    assert!(checkpoint.pending.is_none());
    assert!(checkpoint.remote.is_none());
    assert_eq!(fs::read(dir.0.join(JOURNAL))?, before);
    assert_eq!(fs::read_dir(&dir.0)?.count(), 1);
    Ok(())
}

#[actix_web::test]
async fn reconciles_uncertain_publication_and_rejects_a_concurrent_head() -> Result<()> {
    use actix_web::http::Method;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Published {
        body: Option<Vec<u8>>,
        conditions: Vec<(Option<String>, Option<String>)>,
    }

    let dir = TestDirectory::new()?;
    let stored = Arc::new(Mutex::new(Published::default()));
    let response_state = stored.clone();
    let s3 = MockS3::start(move |request, body| {
        let mut state = response_state.lock().unwrap();
        let latest = request.path().ends_with("/latest.json");
        if request.method() == Method::PUT && latest {
            let header = |name| {
                request
                    .headers()
                    .get(name)
                    .map(|value| value.to_str().unwrap().to_owned())
            };
            let if_none_match = header("If-None-Match");
            let if_match = header("If-Match");
            state
                .conditions
                .push((if_none_match.clone(), if_match.clone()));
            match (if_none_match.as_deref(), if_match.as_deref()) {
                (Some("*"), None) if state.body.is_none() => {
                    // Simulate a published object whose success response was lost.
                    state.body = Some(body.to_vec());
                    HttpResponse::InternalServerError().finish()
                }
                _ => HttpResponse::PreconditionFailed().finish(),
            }
        } else if request.method() == Method::PUT {
            HttpResponse::Ok().finish()
        } else if latest {
            let etag = if state.conditions.len() > 1 {
                "\"concurrent\""
            } else {
                "\"published\""
            };
            state.body.as_ref().map_or_else(object_missing, |bytes| {
                manifest_response(bytes.clone(), etag)
            })
        } else {
            empty_listing()
        }
    })?;

    let mut checkpoint = s3.open(&dir).await?;
    let lake = test_lake()?;
    let first = checkpoint.save(&lake, Sequence(10)).await.unwrap_err();
    assert_eq!(first.to_string(), "publish S3 catalog checkpoint manifest");
    assert!(checkpoint.pending.is_some());
    checkpoint.save(&lake, Sequence(10)).await?;
    let journal: Lineage = serde_json::from_reader(File::open(dir.0.join(JOURNAL))?)?;
    assert_eq!(
        journal.published,
        Some(identity(&checkpoint.remote.as_ref().unwrap().manifest)?)
    );
    assert!(journal.publishing.is_none());
    assert!(checkpoint.pending.is_none());
    assert_eq!(
        stored.lock().unwrap().conditions,
        [(Some("*".into()), None)]
    );

    let published = journal.published;
    let second = checkpoint.save(&lake, Sequence(11)).await.unwrap_err();
    assert_eq!(second.to_string(), "publish S3 catalog checkpoint manifest");
    let journal: Lineage = serde_json::from_reader(File::open(dir.0.join(JOURNAL))?)?;
    assert_eq!(journal.published, published);
    assert_eq!(
        journal.publishing,
        Some(identity(checkpoint.pending.as_ref().unwrap())?)
    );
    let third = checkpoint.save(&lake, Sequence(11)).await.unwrap_err();
    assert_eq!(
        third.to_string(),
        "another writer advanced the catalog checkpoint"
    );
    assert_eq!(
        stored.lock().unwrap().conditions,
        [
            (Some("*".into()), None),
            (None, Some("\"published\"".into())),
            (None, Some("published".into())),
        ]
    );
    Ok(())
}

#[actix_web::test]
async fn retries_interrupted_publication_and_restores_the_published_catalog() -> Result<()> {
    use actix_web::http::Method;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Objects {
        puts: usize,
        chunks: HashMap<String, Vec<u8>>,
        latest: Option<Vec<u8>>,
    }

    let dir = TestDirectory::new()?;
    let stored = Arc::new(Mutex::new(Objects::default()));
    let response_state = stored.clone();
    let s3 = MockS3::start(move |request, body| {
        let mut state = response_state.lock().unwrap();
        let latest = request.path().ends_with("/latest.json");
        if request.method() == Method::PUT && latest {
            if state.latest.is_some()
                || request
                    .headers()
                    .get("If-None-Match")
                    .and_then(|v| v.to_str().ok())
                    != Some("*")
            {
                return HttpResponse::PreconditionFailed().finish();
            }
            state.puts += 1;
            if state.puts == 1 {
                return HttpResponse::ServiceUnavailable().finish();
            }
            state.latest = Some(body.to_vec());
            manifest_response(Vec::new(), "\"published\"")
        } else if request.method() == Method::PUT {
            state
                .chunks
                .insert(request.path().to_owned(), body.to_vec());
            HttpResponse::Ok().finish()
        } else if latest {
            state.latest.as_ref().map_or_else(object_missing, |bytes| {
                manifest_response(bytes.clone(), "\"published\"")
            })
        } else if request.query_string().contains("list-type=2") {
            empty_listing()
        } else {
            state
                .chunks
                .get(request.path())
                .map_or_else(object_missing, |bytes| {
                    HttpResponse::Ok().body(bytes.clone())
                })
        }
    })?;
    let mut checkpoint = s3.open(&dir).await?;
    let lake = test_lake()?;
    let error = checkpoint.save(&lake, Sequence(10)).await.unwrap_err();
    assert_eq!(error.to_string(), "publish S3 catalog checkpoint manifest");
    assert!(stored.lock().unwrap().latest.is_none());

    checkpoint.save(&lake, Sequence(10)).await?;
    assert_eq!(stored.lock().unwrap().puts, 2);
    assert!(checkpoint.pending.is_none());
    let restored = TestDirectory::new()?;
    let reopened = s3.open(&restored).await?;
    assert_eq!(reopened.remote.unwrap().manifest.watermark, 10);
    let restored_lake = Connection::open(restored.0.join(DUCKLAKE_CATALOG_FILE))?;
    let snapshot: i64 =
        restored_lake.query_row("SELECT snapshot_id FROM ducklake_snapshot", [], |row| {
            row.get(0)
        })?;
    assert_eq!(snapshot, 1);
    Ok(())
}

#[actix_web::test]
async fn keeps_last_publications_across_restart_and_collects_only_unreferenced_chunks() -> Result<()>
{
    use actix_web::http::Method;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Store {
        head: Option<Vec<u8>>,
        chunks: HashMap<String, Vec<u8>>,
        deletes: Vec<String>,
        changed: bool,
        fail_delete: bool,
    }

    let stored = Arc::new(Mutex::new(Store::default()));
    let server = stored.clone();
    let s3 = MockS3::start(move |request, body| {
        let mut state = server.lock().unwrap();
        let latest = request.path().ends_with("/latest.json");
        if request.method() == Method::PUT {
            if latest {
                state.head = Some(body.to_vec());
            } else {
                state
                    .chunks
                    .insert(request.path().to_owned(), body.to_vec());
            }
            return manifest_response(vec![], "\"head\"");
        }
        if latest {
            let tag = if state.changed {
                "\"changed\""
            } else {
                "\"head\""
            };
            return state
                .head
                .as_ref()
                .map_or_else(object_missing, |b| manifest_response(b.clone(), tag));
        }
        if request.method() == Method::POST {
            state
                .deletes
                .push(String::from_utf8(body.to_vec()).unwrap());
            return HttpResponse::Ok()
                .content_type("application/xml")
                .body(if state.fail_delete {
                    "<DeleteResult><Error><Code>AccessDenied</Code></Error></DeleteResult>"
                } else {
                    "<DeleteResult/>"
                });
        }
        if request.query_string().contains("list-type=2") {
            let Some(bytes) = &state.head else {
                return empty_listing();
            };
            if request.query_string().contains("start-after") {
                return empty_listing();
            }
            let head: Manifest = serde_json::from_slice(bytes).unwrap();
            let prefix = "events/_bucketstream/catalog-v1/chunks/";
            let mut keys = vec![
                format!("{prefix}notes"),
                format!("elsewhere/{}", chunk_digest(b"other")),
            ];
            for version in std::iter::once(&head).chain(&head.previous) {
                keys.extend(version.chunks.iter().map(|d| format!("{prefix}{d}")));
            }
            keys.push(format!("{prefix}{}", chunk_digest(b"orphan")));
            let entries = keys
                .iter()
                .map(|k| format!("<Contents><Key>{k}</Key></Contents>"))
                .collect::<String>();
            return HttpResponse::Ok()
                .content_type("application/xml")
                .body(format!(
                    "<ListBucketResult><IsTruncated>true</IsTruncated>{entries}</ListBucketResult>"
                ));
        }
        state
            .chunks
            .get(request.path())
            .map_or_else(object_missing, |b| HttpResponse::Ok().body(b.clone()))
    })?;
    let dir = TestDirectory::new()?;
    let mut writer = s3.open(&dir).await?;
    assert_eq!(writer.gc_wait(), Some(Duration::ZERO));
    assert_eq!(writer.collect_page(None).await?, None);
    let lake = test_lake()?;
    for seq in 1..=4 {
        lake.execute_batch(&format!(
            "UPDATE __ducklake_metadata_archive.ducklake_snapshot SET snapshot_id = {seq}"
        ))?;
        writer.save(&lake, Sequence(seq)).await?;
    }
    drop(writer);
    let fresh = TestDirectory::new()?;
    let mut writer = s3.open(&fresh).await?;
    let head = writer.remote.as_ref().unwrap().manifest.clone();
    assert_eq!(head.watermark, 4);
    assert_eq!(
        head.previous
            .iter()
            .map(|m| m.watermark)
            .collect::<Vec<_>>(),
        [3, 2]
    );
    assert!(head.previous.iter().all(|m| m.previous.is_empty()));
    assert!(head.history(1).is_empty());
    writer.pending = Some(head);
    assert!(writer.collect_page(None).await.is_err());
    writer.pending = None;
    stored.lock().unwrap().changed = true;
    assert!(writer.collect_page(None).await.is_err());
    assert!(stored.lock().unwrap().deletes.is_empty());
    stored.lock().unwrap().changed = false;
    stored.lock().unwrap().fail_delete = true;
    assert!(writer.collect_page(None).await.is_err());
    stored.lock().unwrap().fail_delete = false;
    let cursor = writer.collect_page(None).await?.unwrap();
    assert_eq!(writer.collect_page(Some(&cursor)).await?, None);
    let state = stored.lock().unwrap();
    assert_eq!(state.deletes.len(), 2);
    for xml in &state.deletes {
        assert_eq!(xml.matches("<Key>").count(), 1);
        assert!(xml.contains(&format!(
            "<Key>events/_bucketstream/catalog-v1/chunks/{}</Key>",
            chunk_digest(b"orphan")
        )));
    }
    Ok(())
}
