# Deploy and operate Bucketstream

## Host with AWS S3

Bucketstream can use AWS S3 directly. RustFS is an optional local demo. For a single-container deployment, save this as `compose.s3.yaml` in the repository root.

```yaml
services:
  bucketstream:
    build: .
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    tmpfs:
      - /tmp:rw,noexec,nosuid,nodev,size=64m
    ports:
      - "127.0.0.1:8080:8080" # Ingest API and tracker
      - "127.0.0.1:8081:8081" # Dashboard and reports
    environment:
      BUCKETSTREAM_BIND: "0.0.0.0:8080"
      BUCKETSTREAM_DASHBOARD_BIND: "0.0.0.0:8081"
      BUCKETSTREAM_REPORT_AUTH: "off"
      AWS_ACCESS_KEY_ID: ${AWS_ACCESS_KEY_ID:?set AWS_ACCESS_KEY_ID}
      AWS_SECRET_ACCESS_KEY: ${AWS_SECRET_ACCESS_KEY:?set AWS_SECRET_ACCESS_KEY}
      AWS_SESSION_TOKEN: # Optional. Compose forwards it when set.
      AWS_REGION: eu-central-1
      AWS_DEFAULT_REGION: eu-central-1
      BUCKETSTREAM_S3_ENDPOINT: https://s3.eu-central-1.amazonaws.com
      BUCKETSTREAM_S3_URL_STYLE: vhost
      BUCKETSTREAM_S3_URI: s3://your-bucket-name/events/
      BUCKETSTREAM_SITES_S3_URI: s3://your-bucket-name/config/sites.json
      BUCKETSTREAM_DUCKLAKE_CHECKPOINTS: "true"
      BUCKETSTREAM_AUTO_SETUP: "true"
      BUCKETSTREAM_BOOTSTRAP_SITES_JSON: '["example.com","app.example.com"]'
    stop_grace_period: 35s
```

Replace `your-bucket-name` with an existing private bucket, set the region and endpoint to match it, and use your website hostname in the bootstrap JSON. Supply the AWS credentials in your shell or Compose's `.env` file. See the [S3 permissions for setup and archiving](#set-up-sites-and-storage) and [AWS S3 regional endpoints](https://docs.aws.amazon.com/general/latest/gr/s3.html).

```sh
docker compose -f compose.s3.yaml up --build -d
curl --retry 20 --retry-delay 1 --retry-all-errors -fsS http://127.0.0.1:8080/readyz
```

The ingest API is at `http://127.0.0.1:8080/api/event` and the [dashboard](http://127.0.0.1:8081/) is on port 8081. Before collecting internet traffic, [configure the public proxy routes](#expose-the-listeners) and [add the tracker to your site](tracking.md#install-the-browser-tracker).

## Local demo with RustFS

To try Bucketstream without an AWS account, start the bundled Docker Compose demo with its local RustFS object store.

```sh
docker compose up --build -d
curl --retry 20 --retry-delay 1 --retry-all-errors -fsS http://127.0.0.1:8080/readyz
```

Open the [dashboard](http://127.0.0.1:8081/). On first start, Compose creates a private demo bucket and seeds the site registry from [sites.example.json](../sites.example.json). Send a pageview for the example site and confirm it appears in the live report.

```sh
curl -fsS http://127.0.0.1:8080/api/event \
  -H 'Content-Type: application/json' \
  -d '{"domain":"example.com","name":"pageview","url":"https://example.com/pricing"}'

curl -fsS http://127.0.0.1:8081/api/v1/sites/example.com/realtime
```

The demo uses local credentials, publishes its ports on loopback, and enables **Add site** on the dashboard. To stop it, run `docker compose down`. The `objects` volume retains the RustFS bucket, including the site manifest, catalog checkpoints and Parquet files. Removing that volume deletes the demo's durable data. The API container uses temporary disk.

## Deployment

Run one Bucketstream writer per archive, even across different data directories. The [Helm chart](../charts/bucketstream/README.md) provides a single-replica StatefulSet, temporary pod storage, separate Services and optional ingresses. See the [production values example](../charts/bucketstream/values-production.example.yaml). For an existing installation, [preserve the old archive and use a fresh prefix](ducklake-catalog-checkpoints.md#upgrade-an-existing-deployment).

### Expose the listeners

Collector rate limiting is opt-in. A reverse proxy can terminate HTTPS, preserve the browser's `Origin` header, and supply a verified client IP. If you enable the limit, configure proxy trust so visitors get quotas based on their client IPs. With metrics enabled, monitor collector HTTP 429s in `bucketstream_http_requests_total`. [Collector limit](tracking.md#send-events) · [Proxy settings](configuration.md#rust-server)

On the public collector hostname, forward only exact matches for `POST /api/event`, `OPTIONS /api/event` and, if Bucketstream hosts your tracker, `GET /tracker.js` to port 8080. Terminate TLS at the proxy and preserve the browser's `Origin` header. Keep `/healthz` and `/readyz` available to internal probes, and keep the metrics listener private. If your website or CDN hosts the script, point `data-endpoint` at the public collector's `/api/event`. [Tracker installation](tracking.md#install-the-browser-tracker)

Bucketstream has no built-in dashboard authentication. For remote dashboard access, configure your own authentication and authorization on the entire dashboard hostname, including the report and admin APIs. Use an access gateway such as OAuth2 Proxy or Cloudflare Access and restrict direct access to port 8081 to the gateway and trusted operators. With Cloudflare Tunnel, enable **Protect with Access** on the dashboard route. Keep site administration disabled unless everyone who can reach the admin API is authorized to modify site settings. [OAuth2 Proxy integrations](https://oauth2-proxy.github.io/oauth2-proxy/configuration/integrations/) · [Cloudflare Tunnel Access settings](https://developers.cloudflare.com/tunnel/reference/origin-parameters/#access-settings)

### GeoIP database

Bucketstream ships a pinned DB-IP Country Lite snapshot and looks up countries locally. Trusted proxy location headers can supply more detail. To use a different snapshot or provider, download an **MMDB** with country data. [Bundled snapshot and checksums](../vendor/db-ip/README.md) · [DB-IP Country Lite downloads](https://db-ip.com/db/download/ip-to-country-lite)

For a gzip-compressed download, extract the file into the git-ignored `data` directory.

```sh
mkdir -p data
gzip -dc /path/to/downloaded-country.mmdb.gz > data/country.mmdb
```

Save this overlay as `compose.geoip.yaml` in the repository root.

```yaml
services:
  bucketstream:
    environment:
      BUCKETSTREAM_GEO_DATABASE_PATH: /etc/bucketstream/country.mmdb
    volumes:
      - ./data/country.mmdb:/etc/bucketstream/country.mmdb:ro
```

```sh
docker compose --env-file .env.hetzner -f compose.hetzner.yaml -f compose.geoip.yaml up --build --wait
```

DB-IP Country Lite is licensed under CC BY 4.0. Bucketstream credits DB-IP in the dashboard footer and ships the dataset notice in its image. To update your override, replace the mounted file and recreate Bucketstream with `up --force-recreate --wait` using the same two Compose files. [DB-IP Lite licensing](https://db-ip.com/db/lite.php)

### Container build and runtime

`docker compose build bucketstream` builds the image for your local Docker platform. The Container workflow builds native Linux amd64 and arm64 images, publishes them to GHCR with BuildKit SBOM and provenance attestations, then publishes a multi-architecture manifest. The Dockerfile uses digest-pinned Node and Rust builders and a shell-less Chainguard glibc runtime. It uses locked pnpm and Cargo dependencies and a checksum-verified DuckDB shared library. Refresh the base digests periodically for OS and toolchain updates. Releases can be deployed from the published manifest digest using `image.digest` in Helm. [Docker build attestations](https://docs.docker.com/build/metadata/attestations/)

The server runs as UID and GID `10001`. Compose and Helm drop all Linux capabilities and block privilege escalation. Compose uses the container's writable layer for local data and runs `bucketstream healthcheck` against `/readyz`. Helm uses a read-only root filesystem with writable mounts for the data directory and `/tmp`. DuckDB downloads extensions into the data directory on first use. A replacement with empty storage needs access to the extension repository as well as object storage.

### Set up sites and storage

Use [sites.example.json](../sites.example.json) as the bootstrap hostname list. On first setup, each canonical hostname becomes its own site ID. An existing S3 manifest takes precedence and retains its stored IDs. Each site record has one `host`. Before upgrading an older registry, replace each single-element `hosts` array with its `host` string and retain the other fields. The default S3 checkpoints require a dedicated archive prefix such as `events/` and conditional writes. Keep the site manifest outside that prefix. Keep buckets private and use HTTPS for remote endpoints. [Checkpoint setup and recovery](ducklake-catalog-checkpoints.md)

Grant the server `s3:GetObject` for the site manifest. For auto-setup or dashboard site creation, allow `s3:PutObject` on the manifest key and use storage that supports conditional writes. The archive and its checkpoints need read and write access to the archive prefix. On AWS S3, auto-setup and checkpoint bootstrap also need `s3:ListBucket` to distinguish missing keys from denied access and check for existing archive files. [S3 GetObject permissions](https://docs.aws.amazon.com/AmazonS3/latest/API/API_GetObject.html) · [S3 conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html)

With site administration enabled, anyone admitted to the dashboard can add sites. A successful write updates the S3 manifest and the collector's in-memory registry immediately. Restart Bucketstream to pick up changes made directly in S3. Before upgrading a multi-host manifest, split it by hostname and migrate historical rows. See [the chart migration notes](../charts/bucketstream/README.md#splitting-a-multi-host-site).

### Choosing an S3 flush interval

The collector acknowledges each local SQLite commit immediately. Changing the interval controls when the background worker picks up pending events. Reports can include those events before the next upload.

| Deployment | Example for 10 seconds | Default |
| --- | --- | --- |
| Server or Compose | `BUCKETSTREAM_FLUSH_SECONDS=10` | 30 seconds |
| Helm values | `flushSeconds: 10` | 30 seconds |
| Benchmark Compose | `BENCHMARK_FLUSH_SECONDS=10` | 30 seconds |

Use whole seconds from 1 to 86,400. The server reads the value at startup. For Compose, update the environment file and rerun `docker compose up -d --wait` with the same project and files. For Helm, apply the updated values with a release upgrade. Allow the old writer to finish its shutdown flush.

Shorter intervals reduce the time events spend only on local disk. Longer intervals can reduce S3 writes at low traffic. Each pass splits the backlog into batches of up to 32,768 events by default. A batch can write several Parquet files and catalog objects, so the interval alone does not determine the request count.

A commit that brings the pending count to `BUCKETSTREAM_ARCHIVE_BATCH_SIZE` wakes the archive worker early. At 5,000 events per second the default batch fills in about 6.6 seconds. After each pass the worker checks for another full batch, allowing shutdown and maintenance between passes. A restored full batch also triggers a pass on startup. Failed uploads retain their retry delay.

The spool holds up to 100,000 pending events. Leave room above the batch size for incoming traffic during uploads. Monitor `bucketstream_spool_pending_events` and HTTP `503` responses under sustained traffic.

### Storage and shutdown

The default deployment uses temporary local disk for SQLite, the DuckLake catalog and query spill. After replacement the server restores the latest published checkpoint. Losing the disk discards newer events, typically around one flush interval or less under normal conditions. Outages and slow uploads can extend that window. A replacement resets active sessions and the rotating daily visitor key. A returning visitor can count twice that day. [Recovery and visitor continuity](ducklake-catalog-checkpoints.md#restart-and-recovery)

Bucketstream schedules cleanup when compaction is enabled, including when you keep the catalog on local storage with S3 checkpoints disabled. Grant the writer `s3:DeleteObject` on the archive prefix for this cleanup.

On `SIGTERM`, the collector closes admission and fails readiness. The server finishes queued writes and attempts a final archive flush. If the flush fails, preserve the local data directory to recover pending events. Deployments with checkpoints disabled require the original data directory. Configure the Kubernetes termination grace period above the flush budget plus five seconds for HTTP shutdown. The chart defaults to 35 seconds. Expect a brief service gap during a single-replica rollout. [Kubernetes pod termination](https://kubernetes.io/docs/concepts/workloads/pods/pod-termination/)

### Query storage and tuning

Start with an empty data directory and a fresh archive prefix. Bucketstream rejects the previous event schema. Drain the previous writer on its own version and keep that archive separate.

DuckDB defaults to two threads and a 768 MiB buffer manager budget. Leave room for other process allocations. Evicted remote file blocks share the 4 GiB `duckdb-temp` limit with query spills. Use local SSD storage for this directory. The cache validates remote blocks and is disposable on restart. The 30-second HTTP report cache is independent.

Raw events are partitioned by UTC year and month, then sorted by site, date, event name, host and timestamp. Each transaction decodes the pending rows once and writes both raw data and hourly summaries. Summaries include counts by dimension, page prefixes, entry and exit pages, session metrics, distinct visitor IDs and sparse HyperLogLog registers. Reports combine complete UTC hours with partial hours and pending data, using the snapshot watermark to avoid counting a batch twice. Retention removes hourly data alongside the corresponding raw events.

The default compaction pass merges up to 16 files per table toward 32 MiB. A saturated pass reduces the next delay from 900 to 225 seconds. Larger batches and files can reduce object requests at the cost of more work per write. Monitor queue depth, archive latency, memory and temporary disk use before increasing these limits. See [server settings](configuration.md) for all tuning variables. Helm supports overrides via `extraEnv`.

### Roll up older events

Set `BUCKETSTREAM_RETENTION_DAYS=90` to retain the current UTC day and the preceding 90 UTC days as raw events. In Helm, set `retentionDays: 90`. The archive worker processes one eligible UTC day per maintenance pass, oldest first. It commits daily counts and removes the matching raw rows together. While catching up, the worker waits at most a minute between passes, even with a longer flush interval. Daily file cleanup runs independently of the backlog. Failed retention and cleanup operations each retry after 15 minutes.

The rollups keep total events, pageviews, and counts by custom event name for each site and hostname. They preserve the existing pageview breakdowns for pages, acquisition sources and channels, campaigns and UTM fields, countries, regions, cities, browsers, operating systems, and device categories. Each recorded label is counted, including rare sources. Source reports use Bucketstream's normalized attribution label, which can come from a referrer or a campaign source. Rankings are computed across the selected range. The rollups store each breakdown independently, so event sequences and intersections such as browser by source cannot be reconstructed.

The worker also stores exact daily unique-visitor and session counts by hostname. A day counts each distinct stored ID once per hostname, including IDs found on custom events. The rollup stores only the counts. If late raw events overlap a host and day that was already rolled up, its distinct counts are unavailable because the original IDs are gone.

Set `BUCKETSTREAM_HISTORY_RETENTION_DAYS=180` to discard raw events and daily summaries older than the preceding 180 complete UTC days. In Helm, set `historyRetentionDays: 180`. The default `0` keeps older summaries indefinitely. When both cutoffs are enabled, the history cutoff must cover the raw retention window. A day eligible for discard is removed directly, including any summaries that already exist for it.

DuckLake rewrites files with deleted rows in bounded batches, expires snapshots older than seven days, and removes files queued for deletion for at least two days. With S3 checkpoints enabled, the worker publishes the updated catalog before cleaning up obsolete Parquet files. S3 credentials need `s3:DeleteObject` on the archive prefix. Versioned buckets may retain older object versions under their own lifecycle rules. The writer automatically removes catalog chunks outside the latest three publications. See [checkpoint retention and backup precautions](ducklake-catalog-checkpoints.md#remove-obsolete-catalog-chunks). When replacing the disk, the spool restores the 15-minute retry index and the five-minute live counts from the archive. Pending IDs remain protected until the archive write is durable.

### Approve a container release

In **Actions → Release image → Run workflow**, select `main`, enter a release version such as `1.2.3`, and paste the full main commit SHA you reviewed. Submitting the form as `@sebastien-autotradelab` approves that exact revision. If main moves before dispatch, submit again after reviewing the new revision. For a retry, start a fresh dispatch.

The workflow runs Rust, dashboard/tracker, and Helm checks against the approved commit. Native builders export OCI archives with SBOM and provenance. Only the final publish job can write to GHCR. It uses archives from the same run and publishes the version and full SHA as multi-architecture tags. Pull requests, main pushes, and Git tag pushes do not publish images.


## Operational metrics

Metrics are opt-in: set `BUCKETSTREAM_METRICS_ENABLED=true`. The default listener
is `127.0.0.1:9090`; scrape `GET /metrics`. In containers, explicitly bind an
internal interface using `BUCKETSTREAM_METRICS_BIND=0.0.0.0:9090`. This listener
has no authentication: keep its port private. The collector and report listeners
do not expose Prometheus metrics. Disabling metrics removes the listener and
skips metric registration and recording.

The [Helm monitoring configuration](../charts/bucketstream/README.md#prometheus-and-grafana)
includes optional ServiceMonitor discovery and the **Bucketstream · Operations**
Grafana dashboard, provisioned through a sidecar ConfigMap or Grafana Operator.

| Metric family (`bucketstream_` prefix) | Meaning |
| --- | --- |
| `http_requests_total`, `http_request_duration_seconds`, `http_requests_in_flight` | Collector/dashboard traffic by listener, router pattern, method, and response status; latency measures time to response headers. |
| `ingest_events_total{outcome}` | `stored`, `duplicate`, `conflict`, `spool_full`, `queue_full`, `unavailable`, or `commit_error`. The collector records `stored` after SQLite commit. Invalid payloads are covered by HTTP status metrics. |
| `ingest_queue_events`, `ingest_queue_capacity_events` | Waiting channel submissions and capacity; excludes the batch currently committing. |
| `spool_pending_events`, `spool_capacity_events`, `spool_oldest_pending_age_seconds` | Durable backlog, limit, and oldest event age (zero when empty). |
| `spool_disk_bytes`, `spool_snapshot_success` | SQLite + WAL + SHM footprint and whether this scrape read it successfully. On failure, spool values retain their previous samples; check snapshot health. |
| `archive_events_total`, `archive_last_success_timestamp_seconds` | Acknowledged nonempty archive commits. Timestamp is zero before the first commit; uncertain commits recovered later may not be counted. |
| `operation_duration_seconds{operation,result}` | Histograms for `spool_commit`, `archive_drain`, `archive_flush`, `archive_compact`, `archive_retention`, `archive_cleanup`, `report_stats`, and `report_breakdowns`; results are `success` or `error`. Histogram counts provide attempt/failure rates. Drain attempts can be idle; a failed flush also fails its drain. |
| `report_slots_in_use`, `report_slots_capacity`, `report_capacity_rejections_total` | Historical query concurrency and capacity rejections. |
| `report_queue_wait_seconds` | Time to acquire a historical query slot, including unsuccessful attempts.  |
| `report_sql_duration_seconds{report}` | DuckDB aggregation and row decoding after staging pending events, measured separately from queue wait and end-to-end report execution. |
| `report_cache_evictions_total` | Completed response-cache entries evicted at capacity. |
| `report_cache_total{outcome}` | `hit`, `miss`, or explicit `refresh` for the historical stats archive cache. Breakdowns bypass this cache. |
| `s3_manifest_requests_total{operation,status}`, `s3_manifest_request_duration_seconds{operation}` | Manifest SDK GET/PUT calls, final HTTP status or `transport_error`, and latency including SDK internal retries. GET latency excludes body consumption. |

Labels never include raw URLs, site IDs, visitor IDs, object keys, or error text.
Scrapes read local SQLite with a short lock timeout on a blocking worker; they
never query S3 or DuckLake. Counters reset on process restart; use Prometheus
`rate()`/`increase()` for rates and totals across restarts.

Archive data access happens inside DuckDB/DuckLake, so the S3 manifest metrics do
**not** count archive GET/PUT requests, bytes, throttling, or internal retries.
Use archive flush duration, errors, backlog age, and incoming versus archived
throughput as application pressure signals. Connect the object-storage provider's
metrics/exporter for bucket-level S3 status codes, request counts, and bytes.
CPU, memory, and PVC dashboard panels use existing kubelet/cAdvisor and
kube-state-metrics series, rather than duplicating those collectors in the app.
