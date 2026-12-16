<p align="center">
  <img src="docs/bucketstream-banner.svg" width="100%" alt="Browser events flow into a Bucketstream storage bucket and appear on a traffic chart">
</p>

<h1 align="center">Bucketstream</h1>

<p align="center">
  <strong>Self-hosted web analytics. One container. Your own S3 bucket.</strong><br>
  Watch traffic live and keep your event history in Parquet.
</p>

<p align="center">
  <a href="Cargo.toml"><img alt="Rust 1.96+" src="https://img.shields.io/badge/Rust-1.96%2B-C35D38?style=flat-square&amp;logo=rust&amp;labelColor=14273D"></a>
  <a href="#test-coverage"><img alt="Rust line coverage snapshot of 86.82%" src="https://img.shields.io/badge/Rust_coverage-86.82%25-087D72?style=flat-square&amp;labelColor=14273D"></a>
  <a href="#how-it-stays-fast"><img alt="DuckDB 2.0.1" src="https://img.shields.io/badge/DuckDB-2.0.1-FFCF44?style=flat-square&amp;logo=duckdb&amp;labelColor=14273D"></a>
  <a href="compose.yaml"><img alt="Docker Compose" src="https://img.shields.io/badge/Docker-Compose-246DB9?style=flat-square&amp;logo=docker&amp;logoColor=white&amp;labelColor=14273D"></a>
  <a href="charts/bucketstream/README.md"><img alt="Helm chart" src="https://img.shields.io/badge/Helm-chart-575AB4?style=flat-square&amp;logo=helm&amp;logoColor=white&amp;labelColor=14273D"></a>
  <a href="LICENSE"><img alt="Elastic License 2.0" src="https://img.shields.io/badge/license-ELv2-496882?style=flat-square&amp;labelColor=14273D"></a>
</p>

<p align="center">
  <a href="#try-it-locally">Quick start</a> ·
  <a href="#dashboard">Dashboard</a> ·
  <a href="docs/tracking.md">Tracking</a> ·
  <a href="#performance">Benchmarks</a> ·
  <a href="#helm-quickstart-with-aws-s3">Deploy</a> ·
  <a href="#documentation">Docs</a>
</p>

---

Add one script to your site to see which pages people visit, where they came from, and how often a visit turns into a signup.

- **Live traffic.** Check the last five minutes of activity across your sites, then drill into a single domain.
- **Goals and funnels.** Track custom events and see where visitors drop off between steps like viewing `/pricing` and signing up.
- **Storage you control.** DuckDB queries Parquet files in your S3-compatible bucket alongside recent events in SQLite. The API needs no persistent volume.

> [!WARNING]
> **Upgrading an existing deployment?** The storage format has changed. [Preserve your old archive](docs/ducklake-catalog-checkpoints.md#upgrade-an-existing-deployment) and start with a fresh data directory and S3 prefix.

## Try it locally

Run these commands from the repository root with Docker Compose. The demo starts a local RustFS bucket and registers `example.com`, so you can try it without a cloud account.

**1. Start the demo.**

```sh
docker compose up --build --wait
```

**2. Send a pageview for `/pricing`.**

```sh
curl -fsS http://127.0.0.1:8080/api/event \
  -H 'Content-Type: application/json' \
  -d '{"domain":"example.com","name":"pageview","url":"https://example.com/pricing"}'
```

**3. [Open the dashboard](http://127.0.0.1:8081/)** and select **example.com**. Look for the pageview in the five-minute live count.

Run `docker compose down` to stop the demo and keep the RustFS bucket. [Local deployment guide](docs/deployment.md#local-demo-with-rustfs)

> [!IMPORTANT]
> The demo binds to localhost. **Bucketstream has no built-in dashboard authentication.** For remote access, put the dashboard behind an access gateway such as OAuth2 Proxy or Cloudflare Access and block direct access. Keep health probes and metrics private. Only `/api/event` and, if you serve the tracker, `/tracker.js` need public HTTPS access. [Deployment security](docs/deployment.md#expose-the-listeners)

## Dashboard

[![Page analytics dashboard](docs/screenshots/site-report.png)](docs/screenshots/site-report.png)

<details>
<summary>View the dashboard overview</summary>

[![Overview page](docs/screenshots/overview.png)](docs/screenshots/overview.png)

</details>

## Performance

Benchmarked all 18 API routes locally with RustFS, using 1 million synthetic visitors and 2 million events spread across 30 days.

### Report API response times

Median response time for 30-day reports. The initial web dashboard now loads count breakdowns first.

| Report | Previous uncached (`684e8cb`) | Current uncached | Current cached |
| --- | ---: | ---: | ---: |
| Initial web dashboard | 2,831 ms | **816 ms** | 0.22 ms |
| Dashboard with visitor breakdowns | 2,831 ms | 1,594 ms | 0.31 ms |
| All visitor breakdowns | 2,418 ms | 962 ms | 0.27 ms |
| All count breakdowns | 319 ms | 299 ms | 0.26 ms |
| Overview | — | 445 ms | 0.21 ms |
| Daily stats | 460 ms | 441 ms | 0.21 ms |
| Hourly stats | — | 432 ms | 0.27 ms |

### Event ingestion

| Concurrent workers | Burst duration | Accepted events/s | Latency p95 | HTTP 503 |
| ---: | ---: | ---: | ---: | ---: |
| 8 | 5 s | 2,059 | 6.28 ms | 0 |
| 64 | 5 s | 12,265 | 7.30 ms | 0 |
| 192 | 20 s | **17,311** | 23.09 ms | 0 |

Realtime reads during ingestion took **3.56 ms** at p95.

[Benchmark tooling and earlier runs](benchmark/README.md)

## How it stays fast

The Rust server groups up to 256 events into one SQLite transaction. Once it commits, the server can acknowledge the whole batch while a background worker writes the events to S3.

By default, the worker flushes every 30 seconds or when 32,768 events are pending, whichever comes first. **An accepted event can still be lost** if temporary storage disappears before the next successful checkpoint. [Storage and recovery](#storage-and-recovery)

The timing annotations below come from earlier local benchmarks.

```mermaid
sequenceDiagram
    participant C as Client
    participant R as Rust server
    participant Q as Local SQLite
    participant S as Remote S3
    C->>R: POST /api/event
    R->>Q: Batch up to 256 events per transaction
    Q-->>R: SQLite COMMIT · 0.33 ms median
    R-->>C: 202 Accepted
    Note over C,R: Request to response · p95 24.42 ms at 256 workers
    Note over R,S: Flush after 30 s or when 32,768 events are pending
    R->>Q: Read committed events
    R->>S: Upload Parquet · 3.75 ms median per PUT
    R->>S: Publish catalog checkpoint · 85 ms median
    Note over R,S: Prepare, upload and checkpoint 256 events · 202 ms median
```

After each nonempty archive batch, Bucketstream saves a copy of the DuckLake catalog to S3. A fresh server restores this checkpoint to find the Parquet files it should query.

DuckDB combines hourly summaries with raw events for partial hours and pending SQLite rows. Bucketstream caches completed reports for 30 seconds. [Architecture](docs/architecture.md) · [Commit and upload timings](benchmark/README.md#local-commit-and-upload-timings)

## Helm quickstart with AWS S3

Run Bucketstream on Kubernetes 1.32 or later with Helm, Traefik, and a private AWS S3 bucket. Traefik serves `/api/event` and `/tracker.js` over HTTPS. The dashboard and site administration stay inside the cluster.

1. Create the `bucketstream` namespace. In it, provision a `bucketstream-s3` Secret with `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, and a `bucketstream-collector-tls` Secret with a certificate for your tracking hostname. Point that hostname's DNS at Traefik. [S3 permissions and image pull credentials](charts/bucketstream/README.md#prepare) · [Traefik TLS setup](https://doc.traefik.io/traefik/reference/routing-configuration/kubernetes/ingress/#enabling-tls-via-annotations)
2. Save the following as `values-aws.yaml`. Replace the image tag with a published version, set your bucket name in both S3 URIs, and replace `track.autotradelab.example` with your tracking hostname. If your bucket is outside `eu-central-1`, update both the region and the endpoint.

```yaml
image:
  tag: "REPLACE_WITH_PUBLISHED_VERSION"
s3:
  endpoint: https://s3.eu-central-1.amazonaws.com
  region: eu-central-1
  archiveUri: s3://your-analytics-bucket/events/
  sitesUri: s3://your-analytics-bucket/config/sites.json
  existingSecret: bucketstream-s3
siteAdmin: true
collector:
  publicUrl: https://track.autotradelab.example
  ingress:
    enabled: true
    className: traefik
    host: track.autotradelab.example
    annotations:
      traefik.ingress.kubernetes.io/router.entrypoints: websecure
      traefik.ingress.kubernetes.io/router.tls: "true"
    tls:
      - secretName: bucketstream-collector-tls
        hosts: [track.autotradelab.example]
```

From the repository root, install the chart and open a local tunnel to the dashboard.

```sh
helm upgrade --install bucketstream ./charts/bucketstream -n bucketstream -f values-aws.yaml

# Once the pod is ready, forward the private dashboard to http://127.0.0.1:8081/.
kubectl -n bucketstream port-forward svc/bucketstream-bucketstream-dashboard 8081:80
```

Open the [local dashboard](http://127.0.0.1:8081/), select **Add website**, and copy the generated tracking snippet into your site. Restrict dashboard access to trusted operators who can manage sites. [Helm deployment guide](charts/bucketstream/README.md)

## Quickstart with Hetzner Object Storage

This example runs Bucketstream with a private, unversioned Hetzner bucket and no persistent volume. To try it locally without cloud credentials, use the [RustFS demo](docs/deployment.md#local-demo-with-rustfs).

**Visitor continuity.** The daily visitor secret and active sessions stay local. Recreating the container starts fresh inferred sessions. A returning default visitor can count twice that day, a funnel can split across visits and attribution can change. Archived events recover from S3.

### 1. Set up `.env.hetzner`

Create `.env.hetzner` in the repository root with your bucket name, location, and S3 keys from the same Hetzner project. Restrict access with `chmod 600 .env.hetzner`. [Hetzner S3 setup](https://docs.hetzner.com/storage/object-storage/getting-started/using-s3-api-tools/)

```dotenv
# Use a private, unversioned Hetzner bucket and S3 keys from the same project.
HETZNER_BUCKET=your-analytics-bucket
HETZNER_LOCATION=fsn1
AWS_ACCESS_KEY_ID=your-hetzner-access-key
AWS_SECRET_ACCESS_KEY=your-hetzner-secret-key

# Hostnames to register when the S3 site manifest is first created.
# BUCKETSTREAM_BOOTSTRAP_SITES_JSON='["example.com","app.example.com"]'

# Flush every 30 seconds or sooner when a batch fills.
# BUCKETSTREAM_FLUSH_SECONDS=30

# Optional pruning. Both defaults are 0 (keep indefinitely). These examples use 90 and 180 days.
# BUCKETSTREAM_RETENTION_DAYS=90
# BUCKETSTREAM_HISTORY_RETENTION_DAYS=180

# No proxies are trusted by default. List your proxy IPs or CIDRs.
# BUCKETSTREAM_TRUSTED_PROXIES=192.0.2.10,10.10.0.0/24
# Default x-real-ip. Use x-forwarded-for for a sanitized proxy chain.
# BUCKETSTREAM_CLIENT_IP_HEADER=x-real-ip

# Exclude internal or synthetic traffic by client IP or CIDR.
# BUCKETSTREAM_IGNORE_IPS=192.0.2.100,198.51.100.0/24

# Optional per-IP rate limit across all sites. The default of 0 disables it.
# BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND=100
# Burst capacity per IP. Positive integer, default 200 when limiting is enabled.
# BUCKETSTREAM_INGEST_IP_BURST=200
```

### 2. Start Bucketstream

Use the [included Hetzner Compose file](compose.hetzner.yaml). Both ports bind to loopback. Site administration is disabled by default. Set `BUCKETSTREAM_SITE_ADMIN=true` in `.env.hetzner` only if all dashboard users are authorized to add sites and edit goals and funnels.

<details>
<summary>View the complete Docker Compose configuration</summary>

The complete PoC below is also available as `compose.hetzner.yaml` in the repository root.

```yaml
name: bucketstream-hetzner
services:
  bucketstream:
    build: .
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    tmpfs:
      - /tmp:rw,noexec,nosuid,nodev,size=64m
    # Publish both listeners on loopback. Keep the dashboard behind authenticated access.
    ports:
      - "127.0.0.1:8080:8080"
      - "127.0.0.1:8081:8081"
    environment:
      BUCKETSTREAM_BIND: 0.0.0.0:8080
      BUCKETSTREAM_DASHBOARD_BIND: 0.0.0.0:8081
      # Use your access gateway for dashboard sign-in.
      BUCKETSTREAM_REPORT_AUTH: "off"
      AWS_ACCESS_KEY_ID: ${AWS_ACCESS_KEY_ID:?set your Hetzner access key}
      AWS_SECRET_ACCESS_KEY: ${AWS_SECRET_ACCESS_KEY:?set your Hetzner secret key}
      AWS_REGION: ${HETZNER_LOCATION:-fsn1}
      AWS_DEFAULT_REGION: ${HETZNER_LOCATION:-fsn1}
      BUCKETSTREAM_S3_ENDPOINT: https://${HETZNER_LOCATION:-fsn1}.your-objectstorage.com
      BUCKETSTREAM_S3_URL_STYLE: vhost
      # Use a dedicated archive prefix and keep the site manifest outside it.
      BUCKETSTREAM_S3_URI: s3://${HETZNER_BUCKET:?set your bucket name}/events/
      BUCKETSTREAM_SITES_S3_URI: s3://${HETZNER_BUCKET:?set your bucket name}/config/sites.json
      # A replacement container restores the latest catalog checkpoint from S3.
      BUCKETSTREAM_DUCKLAKE_CHECKPOINTS: "true"
      # Time between scheduled archive flushes, in seconds.
      BUCKETSTREAM_FLUSH_SECONDS: ${BUCKETSTREAM_FLUSH_SECONDS:-30}
      BUCKETSTREAM_COMPACT_SECONDS: "${BUCKETSTREAM_COMPACT_SECONDS:-900}"
      BUCKETSTREAM_ARCHIVE_BATCH_SIZE: "${BUCKETSTREAM_ARCHIVE_BATCH_SIZE:-32768}"
      BUCKETSTREAM_COMPACT_TARGET_MIB: "${BUCKETSTREAM_COMPACT_TARGET_MIB:-32}"
      BUCKETSTREAM_COMPACT_MAX_FILES: "${BUCKETSTREAM_COMPACT_MAX_FILES:-16}"
      BUCKETSTREAM_DUCKDB_THREADS: "${BUCKETSTREAM_DUCKDB_THREADS:-2}"
      BUCKETSTREAM_DUCKDB_MEMORY_MIB: "${BUCKETSTREAM_DUCKDB_MEMORY_MIB:-768}"
      BUCKETSTREAM_APPROXIMATE_VISITORS: "${BUCKETSTREAM_APPROXIMATE_VISITORS:-false}"
      # Bootstrap sites only when the S3 site manifest is missing.
      BUCKETSTREAM_AUTO_SETUP: "true"
      BUCKETSTREAM_BOOTSTRAP_SITES_JSON: '${BUCKETSTREAM_BOOTSTRAP_SITES_JSON:-["example.com","app.example.com"]}'
      # Enable only when dashboard users are authorized to administer sites.
      BUCKETSTREAM_SITE_ADMIN: ${BUCKETSTREAM_SITE_ADMIN:-false}
      BUCKETSTREAM_FAVICON_URL: ${BUCKETSTREAM_FAVICON_URL:-}
      # Only these proxy IPs or CIDRs can supply forwarded client IPs and location headers.
      BUCKETSTREAM_TRUSTED_PROXIES:
      BUCKETSTREAM_CLIENT_IP_HEADER: ${BUCKETSTREAM_CLIENT_IP_HEADER:-x-real-ip}
      # Exclude client IPs or CIDRs from collection, or cache browser preflights for this many seconds.
      BUCKETSTREAM_IGNORE_IPS:
      BUCKETSTREAM_CORS_MAX_AGE:
      # Prefer the local GeoIP database to proxy location headers.
      BUCKETSTREAM_SKIP_LOCATION_HEADERS: ${BUCKETSTREAM_SKIP_LOCATION_HEADERS:-false}
      # For a custom MMDB, mount the file read-only and set its path inside the container.
      BUCKETSTREAM_GEO_DATABASE_PATH:
      # Opt-in limit shared by each client IP across all tracked sites.
      BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND: ${BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND:-0}
      BUCKETSTREAM_INGEST_IP_BURST: ${BUCKETSTREAM_INGEST_IP_BURST:-200}
      # Raw retention rolls up older events. History retention deletes raw events and summaries.
      BUCKETSTREAM_RETENTION_DAYS: ${BUCKETSTREAM_RETENTION_DAYS:-0}
      BUCKETSTREAM_HISTORY_RETENTION_DAYS: ${BUCKETSTREAM_HISTORY_RETENTION_DAYS:-0}
    healthcheck:
      test: ["CMD", "/usr/local/bin/bucketstream", "healthcheck"]
      interval: 5s
      timeout: 3s
      retries: 20
    stop_grace_period: 35s # Give SIGTERM time to flush pending events and publish the checkpoint.
```

</details>

Start the container.

```sh
docker compose --env-file .env.hetzner -f compose.hetzner.yaml up --build --wait
```

Send a test pageview. If you changed the bootstrap hostnames, use one of your registered hosts in both the domain and URL.

```sh
curl -fsS http://127.0.0.1:8080/api/event \
  -H 'Content-Type: application/json' \
  -d '{"domain":"example.com","name":"pageview","url":"https://example.com/strategies"}'
```

Open the dashboard, select **example.com**, and check the five-minute live count. If Docker runs on a remote server, first open a tunnel from your laptop with `ssh -L 127.0.0.1:8081:127.0.0.1:8081 user@your-server`. [Local dashboard](http://127.0.0.1:8081/)

### 3. Track your site

For a fresh bucket, set `BUCKETSTREAM_BOOTSTRAP_SITES_JSON` in `.env.hetzner` to your hostnames before starting the container. To add a site after the manifest exists, enable site administration on a private or protected dashboard and use **Add website**.

Install the browser tracker once your public collector URL is set up. [Install the tracker](docs/tracking.md#install-the-browser-tracker)

<details>
<summary>Install the Hetzner example on Kubernetes with Helm</summary>

Use Kubernetes 1.32 or later and Helm. The chart uses temporary pod storage with a 10 GiB limit by default. Choose a dedicated private, unversioned bucket for this installation. Run one writer per archive, including when trying Compose and Helm side by side.

In the `bucketstream` namespace, provision an S3 Secret named `bucketstream-s3` with the keys `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`. For a private container image, also provision a registry pull Secret named `ghcr-pull`. Create the namespace first if needed.

Save the following as `values-hetzner.yaml`. Replace the image tag with a published commit SHA and replace the bucket and site names. Adjust the region and endpoint together if the bucket is outside `fsn1`.

```yaml
image:
  tag: "REPLACE_WITH_PUBLISHED_COMMIT_SHA"
imagePullSecrets:
  - name: ghcr-pull
s3:
  endpoint: https://fsn1.your-objectstorage.com
  region: fsn1
  urlStyle: vhost
  archiveUri: s3://your-helm-bucket/events/
  sitesUri: s3://your-helm-bucket/config/sites.json
  existingSecret: bucketstream-s3
sites:
  - example.com
```

From the repository root, install the chart and open a local tunnel to the dashboard. Both services stay inside the cluster and site administration is disabled.

```sh
helm upgrade --install bucketstream ./charts/bucketstream \
  --namespace bucketstream -f values-hetzner.yaml --wait --timeout 10m
kubectl -n bucketstream port-forward svc/bucketstream-bucketstream-dashboard 8081:80
```

Open the dashboard and select **example.com**. To collect browser traffic, configure HTTPS ingress for the collector. The chart guide covers DNS, TLS, and authenticated dashboard access. [Local dashboard](http://127.0.0.1:8081/) · [Helm deployment guide](charts/bucketstream/README.md)

</details>

## Production setup

- **Reverse proxy and WAF.** Forward only `POST` and `OPTIONS` on `/api/event` and, if needed, `GET /tracker.js` to the collector on port **8080**. Preserve the browser's `Origin` header. Keep port **8081** private and require your own access gateway for remote dashboard access. [Listener setup](docs/deployment.md#expose-the-listeners)
- **Forwarded client IP.** List your proxy IPs or CIDRs in `BUCKETSTREAM_TRUSTED_PROXIES`. Use `X-Real-IP` for one verified client IP or set `BUCKETSTREAM_CLIENT_IP_HEADER=x-forwarded-for` for a proxy chain. Bucketstream skips trusted hops from right to left. Strip client-supplied location headers at the proxy. [Proxy settings](docs/configuration.md#trusted-proxies-and-client-ip)
- **Collector rate limit.** Off by default. To enable it, set `BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND` to a positive value. Each client IP shares one limit across all tracked sites. Tune `BUCKETSTREAM_INGEST_IP_BURST` for bursts from shared IPs. [Collector API](docs/tracking.md#send-events)
- **Archive and monitoring.** Run one writer per archive, with a dedicated prefix in a private bucket that supports conditional writes. Keep the metrics listener private and use it to monitor collector and archive health. [Storage setup](docs/deployment.md#set-up-sites-and-storage) · [Operational metrics](docs/deployment.md#operational-metrics)
- **Country lookup.** The bundled snapshot supports offline IP-to-country lookup. Mount your own MMDB file to use a different dataset. [GeoIP setup](docs/deployment.md#geoip-database)

## Storage and recovery

**S3 flush interval.** Set `BUCKETSTREAM_FLUSH_SECONDS=10` in your Compose environment file or `flushSeconds: 10` in Helm values to schedule an upload every 10 seconds. The default is 30 seconds. A full batch triggers an earlier upload. Use a whole number from 1 to 86,400. Apply the change by recreating the container or upgrading the Helm release. [Choosing an interval](docs/deployment.md#choosing-an-s3-flush-interval)

**Graceful shutdown.** On `SIGTERM`, Bucketstream stops accepting new events, drains the collector, and flushes pending events to S3 without waiting for the next scheduled flush. With checkpoints enabled, it saves the updated DuckLake catalog to S3 before completing shutdown.

**Recovery from S3.** A replacement starts from the last published checkpoint. If the temporary disk is lost, newer events are lost too. Slow uploads, backlogs or an outage can extend the loss window beyond the default 30-second interval. [S3 permissions](docs/deployment.md#set-up-sites-and-storage)

**Existing deployments.** Drain the old writer before switching. Keep its files and checkpoint separate. The new schema has no in-place migration. API clients supplying `session_id` must send an unsigned integer.

**Retention and pruning.** Bucketstream keeps all event history by default. Set `BUCKETSTREAM_RETENTION_DAYS=90` to keep the current UTC day and the preceding 90 days as raw events, then roll older events up into daily summaries. Set `BUCKETSTREAM_HISTORY_RETENTION_DAYS` to put an age limit on both raw events and summaries. With checkpoints enabled, Bucketstream publishes the updated catalog before deleting obsolete Parquet files. Let Bucketstream manage archive cleanup so active files stay available to reports and recovery. [Retention, cleanup, and S3 permissions](docs/deployment.md#roll-up-older-events)

## Documentation

| Task | Guides |
| --- | --- |
| Track your site | [Browser tracker](docs/tracking.md#install-the-browser-tracker) · [Goals](docs/tracking.md#set-up-a-custom-event-goal) · [Funnels](docs/tracking.md#build-a-session-funnel) · [API](docs/tracking.md#api) |
| Deploy Bucketstream | [Helm with AWS S3](#helm-quickstart-with-aws-s3) · [Compose with AWS S3](docs/deployment.md#host-with-aws-s3) · [Hetzner](#quickstart-with-hetzner-object-storage) · [Helm chart](charts/bucketstream/README.md) |
| Operate the service | [Deployment](docs/deployment.md) · [Configuration](docs/configuration.md) · [Environment variables](#environment-variables) · [Metrics](docs/deployment.md#operational-metrics) |
| Explore the code | [Architecture](docs/architecture.md) · [Development](docs/development.md) · [Benchmarks](benchmark/README.md) |

## Test coverage

The badge shows an **86.82% Rust line coverage** snapshot from 136 passing tests (5,931 of 6,831 lines). The measurement includes the startup integration tests, excludes dedicated test source files, and still counts tests defined inline. Dashboard, tracker, and Python tests are outside this Rust total.

The Rust workflow runs the coverage suite on pushes and pull requests, enforces an 82% line coverage floor, and attaches a fresh report to each successful run. The optional DuckLake test requires a locally installed extension and runs with `-- --include-ignored`.

[Run the tests](docs/development.md) · [Rust workflow](.github/workflows/rust.yaml) · [Dashboard and tracker workflow](.github/workflows/tracker.yaml) · [Helm workflow](.github/workflows/helm.yaml)

## Contributing

Before submitting a pull request, read [Contributing to Bucketstream](CONTRIBUTING.md) and the [Contributor License Agreement](CLA.md). For private vulnerability reports, see [SECURITY.md](SECURITY.md).

Bucketstream was vibe-coded with AI assistance.

## License

Bucketstream is source-available under the [Elastic License 2.0](LICENSE). [Third-party notices](NOTICE) · [License audit](LICENSE_AUDIT.md)

Country reports use the bundled **DB-IP Country Lite snapshot from December 2026**, licensed under CC BY 4.0. [IP Geolocation by DB-IP](https://db-ip.com/) · [Dataset notice and checksums](vendor/db-ip/README.md)

## Environment variables

<details>
<summary>Full environment variable reference</summary>

These tables list Bucketstream settings, the S3 variables used by its examples, and the inputs for the included Compose, build, and benchmark tools. Server defaults apply when a setting is unset. Compose and Helm can override them. Boolean server settings accept `true` or `false`.

### S3 storage and lifecycle

| Variable | Server default | Values and purpose |
| --- | --- | --- |
| `BUCKETSTREAM_S3_ENDPOINT` | Required | HTTP(S) object storage endpoint with no path or credentials, such as `http://127.0.0.1:19000`. |
| `BUCKETSTREAM_S3_URL_STYLE` | `path` | Use `path` for path-style addressing or `vhost` for virtual-hosted addressing. |
| `BUCKETSTREAM_S3_URI` | Required | Archive location, such as `s3://bucket/events/`. |
| `BUCKETSTREAM_SITES_S3_URI` | Required | Private site manifest, such as `s3://bucket/config/sites.json`. The object must sit outside the archive prefix. |
| `BUCKETSTREAM_DUCKLAKE_CHECKPOINTS` | `true` | Publish DuckLake catalog checkpoints to S3. Both Compose examples require `true`. Legacy installations with retained storage can opt out with `false`. Helm requires `persistence.ephemeral: false` for `ducklakeCheckpoints: false`. |
| `BUCKETSTREAM_CHECKPOINT_KEEP` | `3` | Keep this many published catalog checkpoints including the current one (1–32). |
| `BUCKETSTREAM_CHECKPOINT_GC` | `true` | Reclaim chunks outside the retained checkpoints. Disable before relying on separately saved manifests. [Cleanup and permissions](docs/ducklake-catalog-checkpoints.md#remove-obsolete-catalog-chunks) |
| `BUCKETSTREAM_FLUSH_SECONDS` | `30` | Archive interval in seconds, from 1 to 86,400. |
| `BUCKETSTREAM_COMPACT_SECONDS` | `900` | Base delay between passes. A full pass shortens the next delay to one quarter. Set to `0` to disable compaction. |
| `BUCKETSTREAM_ARCHIVE_BATCH_SIZE` | `32768` | Pending event count that triggers an early flush and maximum events per archive transaction, from 1 to 100,000. |
| `BUCKETSTREAM_COMPACT_TARGET_MIB` | `32` | Target merged Parquet size in MiB, from 1 to 1,024. |
| `BUCKETSTREAM_COMPACT_MAX_FILES` | `16` | Input file limit per table per compaction pass, from 2 to 1,024. |
| `BUCKETSTREAM_DUCKDB_THREADS` | `2` | DuckDB worker threads, from 1 to 256. |
| `BUCKETSTREAM_DUCKDB_MEMORY_MIB` | `768` | Buffer manager budget in MiB, at least 128. Allow extra process memory. |
| `BUCKETSTREAM_APPROXIMATE_VISITORS` | `false` | Estimate unique visitors in stats with HyperLogLog. Sessions remain exact. |
| `BUCKETSTREAM_RETENTION_DAYS` | `0` (off) | Keep raw events for this many UTC days, plus the current UTC day. Older days become exact daily counts. |
| `BUCKETSTREAM_HISTORY_RETENTION_DAYS` | `0` (off) | Discard raw events and daily summaries beyond this many complete UTC days. A positive value must cover the raw event retention window. |
| `BUCKETSTREAM_SHUTDOWN_SECONDS` | `20` | Drain-and-flush budget in seconds, from 1 to 3,600. HTTP shutdown can take up to 5 more seconds. |
| `BUCKETSTREAM_DATA_DIR` | `data` | Local spool, catalog, extensions, lock, and visitor key. The image uses `/var/lib/bucketstream`. |

### Collector, dashboard, and sites

| Variable | Server default | Values and purpose |
| --- | --- | --- |
| `BUCKETSTREAM_BIND` | `127.0.0.1:8080` | Collector listen address. |
| `BUCKETSTREAM_DASHBOARD_BIND` | `127.0.0.1:8081` | Dashboard listen address. |
| `BUCKETSTREAM_REPORT_AUTH` | Required, must be `off` | Acknowledge that dashboard routes rely on your access gateway for authentication. |
| `BUCKETSTREAM_DASHBOARD_DIR` | `web/dist` if built | Directory containing the dashboard’s `index.html`. The image uses `/opt/bucketstream/dashboard`. |
| `BUCKETSTREAM_PUBLIC_COLLECTOR_URL` | Unset | Public HTTP(S) origin, such as `https://collect.example.com`, to prefill the installation settings. Use `collector.publicUrl` in Helm. |
| `BUCKETSTREAM_FAVICON_URL` | DuckDuckGo | Set to `off` to disable remote dashboard favicons, or use an HTTPS provider URL with a `{{domain}}` placeholder. Use `dashboard.faviconUrl` in Helm. |
| `BUCKETSTREAM_AUTO_SETUP` | `false` | Create the site manifest if the object is missing. The bucket must already exist. |
| `BUCKETSTREAM_BOOTSTRAP_SITES_JSON` | Unset | JSON array of hostnames, such as `["example.com","app.example.com"]`, for auto-setup when the object is missing. |
| `BUCKETSTREAM_BOOTSTRAP_SITES_FILE` | Unset | Path to a JSON file containing the same hostname array. Takes precedence over the inline value and is read only when auto-setup needs to create the object. |
| `BUCKETSTREAM_SITE_ADMIN` | `false` | Let dashboard users add sites and edit goals and funnels. The local RustFS demo enables it on loopback. |
| `BUCKETSTREAM_METRICS_ENABLED` | `false` | Enable operational Prometheus metrics and the separate internal listener. |
| `BUCKETSTREAM_METRICS_BIND` | `127.0.0.1:9090` | Listen address for `GET /metrics` when metrics are enabled. |

### Proxy, traffic limits, and attribution

| Variable | Server default | Values and purpose |
| --- | --- | --- |
| `BUCKETSTREAM_TRUSTED_PROXIES` | Unset | Comma-separated IP addresses or CIDRs allowed to supply forwarded headers. |
| `BUCKETSTREAM_CLIENT_IP_HEADER` | `x-real-ip` | Header from a trusted proxy. Use `x-forwarded-for` for a chain of trusted proxies. |
| `BUCKETSTREAM_IGNORE_IPS` | Unset | Comma-separated client IP addresses or CIDRs to exclude from event collection. |
| `BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND` | `0` (off) | Sustained `POST /api/event` requests per client IP across all sites. Accepts integers from 0 to 1,000,000,000. |
| `BUCKETSTREAM_INGEST_IP_BURST` | `200` | Maximum immediate burst per client IP. Must be positive. Capacity replenishes continuously at the configured rate. |
| `BUCKETSTREAM_CORS_MAX_AGE` | Unset | Nonnegative integer in seconds for browser caching of collector preflights. |
| `BUCKETSTREAM_GEO_DATABASE_PATH` | Bundled DB-IP Country Lite | Override the bundled database with a local MMDB file. Mount the file read-only for a container deployment. |
| `BUCKETSTREAM_SKIP_LOCATION_HEADERS` | `false` | Use only the GeoIP database for location. This also ignores location in event payloads. |
| `BUCKETSTREAM_DEVICE_RULES_DIR` | `vendor/device-detector/regexes` | Local Matomo detection rules. The image uses `/opt/bucketstream/device-detector/regexes`. |
| `BUCKETSTREAM_REFERRER_RULES` | Snowplow YAML | Read at startup from `vendor/snowplow-referer-parser/referers.yml` in the checkout or `/opt/bucketstream/snowplow-referer-parser/referers.yml` in Docker. Set a path to a replacement YAML file or `off` to disable provider matching. |
| `BUCKETSTREAM_GA4_SOURCE_CATEGORIES` | Unset | Enable an optional source-category fallback with an operator-supplied CSV containing `source,source category` columns. |
| `BUCKETSTREAM_GEO_PROXY_IP` | Unset | Legacy single trusted proxy IP. Applies when `BUCKETSTREAM_TRUSTED_PROXIES` is unset. |
| `BUCKETSTREAM_TRUST_PROXY_HEADERS` | `false` | Legacy trust-any setting. Applies when `BUCKETSTREAM_TRUSTED_PROXIES` is unset. Only enable when a sanitizing proxy controls all access to the collector. |

[Trusted proxy configuration](docs/configuration.md#trusted-proxies-and-client-ip) · [GeoIP overrides](docs/deployment.md#geoip-database)

### S3 credentials and Compose

| Variable | Example default | Values and purpose |
| --- | --- | --- |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Required for Hetzner. Local demo uses local-only credentials. | S3 credential pair. |
| `AWS_SESSION_TOKEN` | Unset | Session token when using temporary environment credentials. |
| `AWS_REGION`, `AWS_DEFAULT_REGION` | Hetzner location or `us-east-1` for RustFS | S3 signing region. |
| `AWS_PROFILE` | SDK default profile | Named profile for shared AWS configuration. |
| `AWS_EC2_METADATA_DISABLED` | `true` in the RustFS example | Set to `true` to skip EC2 instance metadata lookup. |
| `HETZNER_BUCKET` | Required | Name of the private Hetzner bucket. |
| `HETZNER_LOCATION` | `fsn1` in the Hetzner file | Region such as `fsn1`. Set it in the Hetzner quickstart’s `.env.hetzner`. |
| `BUCKETSTREAM_COLLECTOR_PORT` | `8080` | Host port for the collector in the RustFS demo. |
| `BUCKETSTREAM_DASHBOARD_PORT` | `8081` | Host port for the dashboard in the RustFS demo. |
| `BUCKETSTREAM_BOOTSTRAP_FILE` | `./sites.example.json` | Host file mounted as the seed site array by the RustFS demo. |
| `BUCKETSTREAM_STOP_GRACE_PERIOD` | `35s` | Docker stop timeout in the RustFS demo. Allow time for the shutdown flush and HTTP drain. |
| `RUSTFS_IMAGE` | Digest pinned in `compose.yaml` | Object storage image for the local demo. |
| `RUSTFS_PORT` | `19000` | Published loopback port of the demo object store. |
| `RUSTFS_ACCESS_KEY`, `RUSTFS_SECRET_KEY` | Mapped from the local AWS credential pair | RustFS container credentials. Set the AWS variables in the demo to override them. |
| `RUSTFS_CONSOLE_ENABLE` | `false` in the local demo | Controls the RustFS container’s web console. |

### Build, development, and benchmarks

| Variable | Default | Values and purpose |
| --- | --- | --- |
| `BUCKETSTREAM_API_TARGET` | `http://127.0.0.1:8081` | Upstream for the Vite dashboard proxy. |
| `DUCKDB_LIB_DIR` | Build environment’s library search path | Directory containing the DuckDB shared library at build time. The Docker builder sets `/opt/duckdb`. |
| `LD_LIBRARY_PATH`, `DYLD_LIBRARY_PATH` | Runtime loader defaults | Linux or macOS library search path for native builds. The image sets `LD_LIBRARY_PATH=/opt/duckdb`. |
| `BENCHMARK_FLUSH_SECONDS` | `30` | Archive flush interval in the benchmark Compose stack. |
| `BUCKETSTREAM_BIN` | `target/debug/bucketstream` | Binary used by the local restart proof. |
| `BUCKETSTREAM_PROOF_PORT` | `18080` | Starting port for the restart proof. Its other listeners use the next three ports. |
| `AWS_PAGER` | Cleared by the restart proof | AWS CLI pager setting used by the proof script. |

[Deployment and tooling details](docs/configuration.md) · [Benchmark setup](benchmark/README.md)

</details>
