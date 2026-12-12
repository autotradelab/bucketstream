# Environment variables

Values below are the Rust binary's defaults. Compose and Helm provide their own deployment values. Boolean server settings accept `true` or `false`.

## Rust server

| Variable | Default | Purpose |
| --- | --- | --- |
| `BUCKETSTREAM_REPORT_AUTH` | Required, must be `off` | Acknowledge that dashboard routes rely on your access gateway for authentication. |
| `BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND` | `0` (off) | Sustained `POST /api/event` requests per client IP across all sites. Set a positive value to enable. |
| `BUCKETSTREAM_INGEST_IP_BURST` | `200` | Maximum immediate burst per client IP. Must be positive. Capacity replenishes continuously at the configured rate. |
| `BUCKETSTREAM_BIND` | `127.0.0.1:8080` | Collector listen address. |
| `BUCKETSTREAM_DASHBOARD_BIND` | `127.0.0.1:8081` | Dashboard listen address. |
| `BUCKETSTREAM_METRICS_ENABLED` | `false` | Enable operational Prometheus metrics and the separate internal listener. |
| `BUCKETSTREAM_METRICS_BIND` | `127.0.0.1:9090` | Metrics listen address; only used when enabled. Serves `GET /metrics`. |
| `BUCKETSTREAM_PUBLIC_COLLECTOR_URL` | Unset | Public HTTP(S) origin, such as `https://collect.example.com`, to prefill the installation settings. Use `collector.publicUrl` in Helm. |
| `BUCKETSTREAM_FAVICON_URL` | DuckDuckGo | HTTPS favicon service URL with one `{{domain}}` placeholder in the path or query. Use `off` to disable remote favicon requests. In Helm, set `dashboard.faviconUrl`. |
| `BUCKETSTREAM_DASHBOARD_DIR` | `web/dist` if built | Static dashboard directory. An explicit path must contain `index.html`. The dashboard API works without a bundle. |
| `BUCKETSTREAM_DATA_DIR` | `data` | Directory for the SQLite spool, DuckLake catalog, DuckDB extensions, process lock, and daily visitor key. |
| `BUCKETSTREAM_DEVICE_RULES_DIR` | `vendor/device-detector/regexes` | Local Matomo detection rules; the container sets this to `/opt/bucketstream/device-detector/regexes`. |
| `BUCKETSTREAM_S3_ENDPOINT` | Required | HTTP(S) object storage endpoint with no path or credentials, such as `http://127.0.0.1:19000`. |
| `BUCKETSTREAM_S3_URI` | Required | Archive location, such as `s3://bucket/events/`. |
| `BUCKETSTREAM_DUCKLAKE_CHECKPOINTS` | `true` | Publish DuckLake catalog checkpoints to S3. Both Compose examples require `true`. Legacy installations with retained storage can opt out with `false`. Helm requires `persistence.ephemeral: false` for `ducklakeCheckpoints: false`. |
| `BUCKETSTREAM_S3_URL_STYLE` | `path` | Use `path` for path-style addressing or `vhost` for virtual-hosted addressing. |
| `BUCKETSTREAM_SITES_S3_URI` | Required | Private site manifest, such as `s3://bucket/config/sites.json`. The object must sit outside the archive prefix. |
| `BUCKETSTREAM_AUTO_SETUP` | `false` | Create the site manifest if the object is missing. The bucket must already exist. |
| `BUCKETSTREAM_BOOTSTRAP_SITES_JSON` | Unset | JSON array of hostnames, such as `["example.com","app.example.com"]`, for auto-setup when the object is missing. |
| `BUCKETSTREAM_BOOTSTRAP_SITES_FILE` | Unset | Path to a JSON file containing the same hostname array. Takes precedence over the inline value and is read only when auto-setup needs to create the object. |
| `BUCKETSTREAM_SITE_ADMIN` | `false` | Enable site creation through the dashboard. |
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
| `BUCKETSTREAM_TRUSTED_PROXIES` | Unset | Comma-separated IP addresses or CIDRs allowed to supply forwarded headers. |
| `BUCKETSTREAM_CLIENT_IP_HEADER` | `x-real-ip` | Header from a trusted proxy. Use `x-forwarded-for` for a chain of trusted proxies. |
| `BUCKETSTREAM_IGNORE_IPS` | Unset | Comma-separated client IP addresses or CIDRs to exclude from event collection. |
| `BUCKETSTREAM_GEO_DATABASE_PATH` | Bundled DB-IP Country Lite | Override the bundled database with a local MMDB file. Mount the file read-only for a container deployment. |
| `BUCKETSTREAM_SKIP_LOCATION_HEADERS` | `false` | Use only the GeoIP database for location. This also ignores location in event payloads. |
| `BUCKETSTREAM_CORS_MAX_AGE` | Unset | Number of seconds browsers may cache a collector preflight. |
| `BUCKETSTREAM_REFERRER_RULES` | Snowplow YAML | Read at startup from `vendor/snowplow-referer-parser/referers.yml` in the checkout or `/opt/bucketstream/snowplow-referer-parser/referers.yml` in Docker. Set a path to a replacement YAML file or `off` to disable provider matching. |
| `BUCKETSTREAM_GA4_SOURCE_CATEGORIES` | Unset | Enable an optional source-category fallback with an operator-supplied CSV containing `source,source category` columns. |

### Custom datasets

All dataset overrides are local and read at startup. To use your own files in
Docker Compose, add an override file like this and keep only the paths you need.
For Kubernetes, see [custom datasets in Helm](../charts/bucketstream/README.md#custom-datasets).

```yaml
services:
  bucketstream:
    volumes:
      - ./datasets:/mnt/datasets:ro
    environment:
      BUCKETSTREAM_REFERRER_RULES: /mnt/datasets/referers.yml
      BUCKETSTREAM_DEVICE_RULES_DIR: /mnt/datasets/regexes
      BUCKETSTREAM_GEO_DATABASE_PATH: /mnt/datasets/country.mmdb
      BUCKETSTREAM_GA4_SOURCE_CATEGORIES: /mnt/datasets/categories.csv
```

Use a complete Matomo regexes directory, an uncompressed country MMDB, and
a source-category CSV with the columns listed above. The CSV is optional.
Restart Bucketstream when changing files.

The referrer YAML replaces all provider rules. For example, to classify a search
engine and an AI assistant, use the following file.

```yaml
search:
  Example Search:
    domains: [search.example.com]
chatbot:
  Example Assistant:
    domains: [assistant.example.com]
    utm_sources: [example-assistant]
```

With `off`, campaign tags, optional CSV classification and referral hostnames
still work. A standalone binary without the default YAML logs a warning and
uses the same fallback. A missing default dashboard also produces a warning
and leaves its API available. Explicit dataset paths are checked before the S3
manifest lookup. If a dataset cannot be read or parsed, startup stops and
standard error identifies the setting, path and cause. Custom YAML
can classify private domains. Remote favicons for custom rules are limited to
the built-in public provider list. The full favicon registry requires the exact
[reviewed Snowplow snapshot](../vendor/snowplow-referer-parser/README.md).

### Trusted proxies and client IP

List only network addresses that belong to your proxies. For `X-Forwarded-For`, Bucketstream first checks that the socket peer is trusted. It then reads the chain from right to left, skips trusted hops, and uses the first untrusted IP as the client. A custom header should contain a single IP verified by the immediate proxy. IP limits, traffic exclusions, and visitor attribution share this resolver.

The legacy `BUCKETSTREAM_GEO_PROXY_IP` and `BUCKETSTREAM_TRUST_PROXY_HEADERS` settings take effect only when `BUCKETSTREAM_TRUSTED_PROXIES` is unset. When migrating a legacy `X-Forwarded-For` setup, list each proxy in the chain so Bucketstream can resolve the client from the right.

## S3 credentials and region

The AWS SDK manages the site manifest and catalog checkpoints. DuckDB uses its AWS credential chain for Parquet files. Use a workload role where available or inject your provider's credentials through your deployment secret store. The variables below are used by the project's deployment examples or tools. Other AWS provider-chain inputs depend on your credential setup. [AWS SDK for Rust credential providers](https://docs.aws.amazon.com/sdk-for-rust/latest/dg/credproviders.html)

| Variable | Purpose |
| --- | --- |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Credential pair for S3-compatible storage when using environment credentials. |
| `AWS_SESSION_TOKEN` | Session token for temporary credentials. |
| `AWS_REGION`, `AWS_DEFAULT_REGION` | S3 signing region. Helm sets both. The Compose demo sets `AWS_DEFAULT_REGION=us-east-1`. |
| `AWS_PROFILE` | Select a named AWS profile when using local shared AWS configuration. |
| `AWS_EC2_METADATA_DISABLED` | Set to `true` to skip EC2 instance metadata lookup. Compose and the recovery proof set it for local RustFS. |

## Compose

These variables are read by [compose.yaml](../compose.yaml). Set them in the shell or in Compose's `.env` file.

| Variable | Compose default | Purpose |
| --- | --- | --- |
| `BUCKETSTREAM_COLLECTOR_PORT` | `8080` | Published collector port on loopback. |
| `BUCKETSTREAM_DASHBOARD_PORT` | `8081` | Published dashboard port on loopback. |
| `RUSTFS_PORT` | `19000` | Published RustFS port on loopback. |
| `RUSTFS_IMAGE` | Digest pinned in `compose.yaml` | RustFS image reference for the local demo. |
| `BUCKETSTREAM_BOOTSTRAP_FILE` | `./sites.example.json` | Host file that Compose mounts for `BUCKETSTREAM_BOOTSTRAP_SITES_FILE`. |
| `BUCKETSTREAM_STOP_GRACE_PERIOD` | `35s` | Container stop grace period. |
| `BUCKETSTREAM_SITE_ADMIN` | `true` | Site creation setting for the demo. |
| `BUCKETSTREAM_FLUSH_SECONDS`, `BUCKETSTREAM_SHUTDOWN_SECONDS` | `30`, `20` | Archive and shutdown intervals passed through to the server. |
| `BUCKETSTREAM_RETENTION_DAYS` | `0` | Opt-in raw event retention, passed through to the server. |
| `BUCKETSTREAM_HISTORY_RETENTION_DAYS` | `0` | Opt-in cutoff for discarding older analytics history, passed through to the server. |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Local demo credentials | Compose shares these between the server, bucket initializer, and RustFS. |

Inside the RustFS container, Compose maps the credential pair to `RUSTFS_ACCESS_KEY` and `RUSTFS_SECRET_KEY` and sets `RUSTFS_CONSOLE_ENABLE=false`.

## Build and development tools

| Variable | Default or use |
| --- | --- |
| `BUCKETSTREAM_API_TARGET` | Vite dev and preview proxy for dashboard API requests. Defaults to `http://127.0.0.1:8081`. |
| `DUCKDB_LIB_DIR` | Directory containing the DuckDB shared library when building outside the Docker image. Set it if the linker cannot find the library. |
| `LD_LIBRARY_PATH` | Add the DuckDB library directory if the Linux runtime loader needs it. The image sets it to `/opt/duckdb`. |
| `DYLD_LIBRARY_PATH` | Add the DuckDB library directory if the macOS runtime loader needs it. |
| `BUCKETSTREAM_BIN` | Binary used by the recovery proof. Defaults to `target/debug/bucketstream`. |
| `BUCKETSTREAM_PROOF_PORT` | Recovery proof collector port. Defaults to `18080`, with the next three ports used by its other listeners. The proof also reads `RUSTFS_PORT`. |
| `AWS_PAGER` | The recovery proof clears this for AWS CLI calls. |
