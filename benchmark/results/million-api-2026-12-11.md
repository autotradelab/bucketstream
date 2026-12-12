# One million events through the Bucketstream API

December 11, 2026 · [Medians in CSV](million-api-2026-12-11.csv) · [Raw HTTP timings and validation counts](million-api-2026-12-11.jsonl)

## Ingest

The Go client sent 1,000,000 synthetic events through `POST /api/event` with 192 concurrent workers. Bucketstream accepted them in 61.21 seconds, about 16,337 per second, with zero HTTP 503 retries. Accepted POST latency was 9.19 ms at p50, 20.60 ms at p95 and 40.83 ms at p99. Acceptance measures the local SQLite commit. The runner waited for the pending queue to drain before starting read trials.

The history site had 900,000 pageviews, 100,000 custom events, 500,000 unique visitors and 500,000 visits. The overview also includes a separate one-event warmup site. Each visitor had two events. The fixture alternated the root and www host and varied all five UTM fields, paths, location, referrers and user agents.

## Report latency

All times are milliseconds, measured through the last HTTP response byte. The first request for a key and the immediate forced refresh both returned a report-cache MISS. Each column gives the median of three trials. The hit column combines seven subsequent verified HITs per trial. Individual endpoints share warmed data within a trial.

| Report | First miss | Forced refresh | Hit |
| --- | ---: | ---: | ---: |
| Daily stats | 203.4 | 211.7 | 0.271 |
| Hourly stats | 206.0 | 207.2 | 0.251 |
| Two-site overview | 244.6 | 227.6 | 0.195 |
| Dashboard with funnel | 1,286.0 | 1,280.7 | 0.277 |
| Visible counts | 51.6 | 48.9 | 0.202 |
| Visible with visitors | 263.9 | 264.4 | 0.226 |
| All counts | 136.6 | 137.0 | 0.247 |
| All with visitors | 1,017.6 | 1,025.7 | 0.256 |
| All with visitors and funnel | 1,086.6 | 1,107.5 | 0.294 |

## Individual breakdowns

The count and visitor columns use the same time range. Visitor mode adds an estimated distinct ranking for dimensions that support it. Entry pages and exit pages count sessions. Events count occurrences. Those three return null visitor counts even in visitor mode.

| Section | Count miss | Refresh | Hit | Visitors miss | Refresh | Hit |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `browsers` | 46.8 | 47.5 | 0.247 | 111.4 | 111.8 | 0.223 |
| `campaign_content` | 47.1 | 47.6 | 0.208 | 115.5 | 114.2 | 0.229 |
| `campaign_media` | 46.0 | 45.8 | 0.222 | 111.3 | 113.9 | 0.206 |
| `campaign_sources` | 46.8 | 46.8 | 0.224 | 114.0 | 115.9 | 0.238 |
| `campaign_terms` | 50.2 | 47.7 | 0.235 | 113.2 | 113.5 | 0.219 |
| `campaigns` | 47.8 | 47.7 | 0.211 | 114.1 | 113.4 | 0.215 |
| `channels` | 49.2 | 47.2 | 0.226 | 117.3 | 114.2 | 0.218 |
| `cities` | 47.3 | 48.6 | 0.239 | 112.9 | 113.0 | 0.235 |
| `countries` | 47.6 | 46.1 | 0.228 | 113.6 | 112.5 | 0.208 |
| `devices` | 47.3 | 47.6 | 0.228 | 112.0 | 108.3 | 0.225 |
| `entry_pages` | 124.3 | 124.9 | 0.234 | 121.4 | 121.9 | 0.228 |
| `events` | 48.0 | 46.4 | 0.224 | 47.9 | 47.8 | 0.224 |
| `exit_pages` | 120.9 | 121.5 | 0.218 | 122.4 | 121.0 | 0.241 |
| `operating_systems` | 49.1 | 48.9 | 0.205 | 113.1 | 111.3 | 0.208 |
| `pages` | 55.6 | 52.2 | 0.207 | 112.1 | 111.5 | 0.225 |
| `referrers` | 50.7 | 49.9 | 0.247 | 119.5 | 117.4 | 0.234 |
| `regions` | 51.0 | 46.2 | 0.226 | 115.7 | 115.9 | 0.191 |
| `sources` | 49.1 | 45.5 | 0.229 | 108.6 | 114.1 | 0.220 |

## Other dashboard GETs

These routes do not use the report cache. Each median covers 33 calls.

| Route | Median ms |
| --- | ---: |
| sites | 0.180 |
| tracking-setup | 0.141 |
| favicon-config | 0.139 |
| realtime | 0.366 |

## Method and limitations

- Native ARM64 macOS release build from the working tree, DuckDB 2.0.1 with two threads and a 768 MiB buffer manager, local MinIO on loopback, local catalog, S3 checkpoints disabled. The writer flushed every four seconds with a 32,768-event batch limit. There were 42 raw Parquet objects including warmup. No production service was used.
- The API received the million events in a single UTC hour on December 11. The report range was November 12 through December 11 inclusive. This tests a concentrated archive with complete hourly summaries. It does not measure a month of distributed traffic, remote S3 latency or simultaneous dashboard readers.
- Each trial restarted Bucketstream against the same archive, left MinIO running, and shuffled historical queries with a different seed. The Python client ran requests sequentially on a persistent connection. The OS and object store could retain data. A first miss is not a fully cold storage measurement. Stats, overview and dashboard can share cached archive totals. The JSONL records the archive header when present.
- The client checked HTTP status, populated sections, visitor field presence, stats and series totals, non-page dimension totals, report-cache headers and hit payload equality. Page, entry and exit rankings are truncated. Headline visitors were exact. Breakdown visitor estimates were selected automatically above 250,000 pageviews. The configured funnel matched a pageview of `/page/0` followed by `signup` in the same session.
- See [benchmark instructions](../README.md#all-breakdowns) and [report client](../report_matrix.py) for reruns. This run used the native Go client with addresses and SQLite path set to the temporary local deployment.
