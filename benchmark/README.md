# Bucketstream benchmark

The benchmark shares the app's local spool with the runner for read-only checks.
The standard Compose deployment only persists RustFS objects.

The Compose project builds the release server and a Go HTTP load generator, starts RustFS, and creates a bucket. It uses its own network and volumes and publishes no host ports. Run the commands from the repository root with a recent Docker Compose that supports `!reset` and `up --wait`.

```sh
docker compose -f benchmark/compose.yaml up -d --build --wait bucketstream
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark
```

The full run sends **10 million events** through the collector for the reports, in addition to the ingest sweep. Allow several GB of free space in Docker for the images, SQLite, and Parquet. Build time and the time to populate the archive depend on the machine.

For a quick end-to-end check, use the following command in place of the default runner command. Each phase waits for the archive to drain. To shorten those waits, set `BENCHMARK_FLUSH_SECONDS=1` when starting the stack.

```sh
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark \
  -events=10000 -duration=2s -concurrency=8,64,256 -seed-workers=64 -queries=3
```

Each run needs fresh volumes. Remove the benchmark project's containers and synthetic data with the following command, then start the stack again for another run. Use the same Compose project name for setup, run, and teardown if you supply `-p`.

```sh
docker compose -f benchmark/compose.yaml down --volumes
```

## All breakdowns

The [million-event results](results/million-api-2026-12-11.md) cover every individual dimension, the visible and combined sections, and the other dashboard GET routes.

Use a fresh benchmark project as above. The `-rich` fixture adds referrers, all five campaign fields, geography, three user agents, four custom event names and up to 1,000 paths. It also collects latency percentiles for accepted seed requests. Keep two events per visitor and a multiple of ten events for the report checks.

```sh
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark \
  -rich -seed-only -events=1000000 -events-per-visitor=2 -duration=0 -seed-workers=192
docker compose -f benchmark/compose.yaml restart bucketstream
docker compose -f benchmark/compose.yaml up -d --wait bucketstream
```

Run `report_matrix.py` with Python 3.10+ and access to the dashboard. The benchmark network is private by default. For example, from the repository root on the same UTC day as seeding, run a Python container on that network. Adjust the network if you supplied a different Compose project name.

```sh
docker run --rm --network bucketstream-benchmark_default \
  -v "$PWD/benchmark:/bench" -w /bench python:3.12-slim \
  sh -c 'python report_matrix.py --address bucketstream:8081 --to "$(date -u -d tomorrow +%F)" --trial 1 --output results/trial1.jsonl'
```

Restart only the API before each additional trial. Increment `--trial` to change the order and choose a new output file. The default site manifest has no funnels. To measure a configured funnel, add one to the history site before restarting. Each JSON line records timings in milliseconds. Failed requests or checks are marked with `error` and cause a nonzero exit.

## Reading the results

- **Ingest throughput.** The default sweep runs 32, 128, and 512 workers for 30 seconds each. Each worker keeps one `POST /api/event` in flight. The runner reports attempted requests per second, locally accepted events per second, the HTTP 503 count and share, and p50/p95/p99 latency for accepted requests. Rates use wall time through the final in-flight response. The sweep makes no retries and waits for the spool to drain between stages. Compare accepted events per second alongside the 503 share and tail latency to see where the collector starts to saturate.
- **Report latency.** The runner seeds a separate site through `POST /api/event`, retrying HTTP 503 with the same event ID. Events use 100 paths and a mix of pageviews and signups, with one session per synthetic visitor. Bucketstream timestamps events on receipt. After a read-only spool check confirms archiving finished, the runner measures HTTP response times through the last byte for realtime, daily stats, top pages, and the dashboard's visible breakdowns. Historical requests default to 30 UTC days and end at midnight after the current UTC day. The runner checks the report-cache headers and verifies the event and visitor totals in the stats response. Realtime uses the live five-minute window.
- **Environment.** Archiving runs throughout the sweep and seeding, with the same 30-second flush interval as the standard deployment by default. The benchmark inherits the server deployment’s default S3 catalog checkpoints. Compaction and retention are disabled. The load generator, server, and object store share Docker's CPU, memory, and disk. Results describe this setup and synthetic workload. For comparisons, record the revision, RustFS image, Docker resources, and command-line settings.

Use `-events=0` for ingest only or `-duration=0` for reports only. Run the benchmark service with `-help` for all flags. Set `BENCHMARK_FLUSH_SECONDS` when starting the stack to compare a different archive flush interval.

## Comparing 30-second and 1-second flushes

These historical results predate early flushes when a batch fills. Current runs use the configured interval and also wake the worker at the batch threshold.

On December 11, 2026, we ran the same release image from `6d2f9bf` twice on an Apple M1 Pro. Docker provided 10 CPUs and 11.7 GiB of memory. Each run started with an empty SQLite spool and a fresh RustFS bucket. Checkpoints were enabled. Compaction, retention and IP rate limiting were disabled. We ran the one-second test first. [Raw measurements](results/flush-intervals-2026-12-11.json)

### Ingestion under continuous load

Each worker sent the next request immediately after receiving the previous response. Each stage lasted 30 seconds with no retries. The runner waited for the spool to drain before starting the next stage. Latency percentiles cover HTTP 202 responses only.

| Flush | Workers | Requests/s | Accepted/s | HTTP 503 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 30 s | 8 | 1,906 | 1,906 | 0% | 6.58 ms | 9.94 ms |
| 30 s | 64 | 12,887 | 3,498 | 72.86% | 7.76 ms | 11.42 ms |
| 30 s | 256 | 37,958 | 3,594 | 90.53% | 18.34 ms | 23.06 ms |
| 1 s | 8 | 1,934 | 1,934 | 0% | 4.79 ms | 8.99 ms |
| 1 s | 64 | 10,762 | 10,762 | 0% | 10.50 ms | 19.65 ms |
| 1 s | 256 | 14,837 | 13,539 | 8.75% | 35.03 ms | 65.50 ms |

The server holds 100,000 pending events. Each archive pass takes a snapshot of the last sequence and drains through that point. With one pass every 30 seconds, a full spool allows about 3,333 events/s over many cycles. A 30-second stage can exceed that rate briefly if the worker frees space near the end. During seeding, read-only SQLite checks showed 100,000 pending events, then 83,778 during a successful drain and 100,000 again six seconds later. The collector responds with HTTP 503 when it has no room. A fast rejection lets a worker send its next request sooner, increasing the attempted rate.

### Report timings

The runner posted two million events for one million synthetic visitors to a separate site and verified the totals after the archive drained. The events arrived during seeding, within a single UTC day of a 30-day query window. Each report ran once after seeding and twice more after separate API restarts. RustFS stayed running. Times include the HTTP response through its last byte on the Docker network.

| Flush | Report | First | Refresh | Repeat |
| --- | --- | ---: | ---: | ---: |
| 30 s | Realtime | 2.00 ms | — | 0.330 ms |
| 30 s | Visible breakdowns | 238.89 ms | 133.35 ms | 0.165 ms |
| 30 s | Daily stats | 996.76 ms | 935.29 ms | 0.185 ms |
| 30 s | Top pages | 278.85 ms | 209.10 ms | 0.147 ms |
| 1 s | Realtime | 2.55 ms | — | 0.380 ms |
| 1 s | Visible breakdowns | 248.17 ms | 140.83 ms | 0.157 ms |
| 1 s | Daily stats | 1077.42 ms | 974.12 ms | 0.165 ms |
| 1 s | Top pages | 302.51 ms | 209.90 ms | 0.176 ms |

First and refresh columns are medians of three cache misses each. Refresh forces recomputation immediately after the first request. The repeat column is the median of 30 subsequent calls per endpoint. Realtime bypasses the response cache and covers only the latest five minutes, so the two realtime windows include different numbers of events.

Loading the history site at 30 seconds took 578.80 seconds with 110,061 retries. At 1 second it took 132.71 seconds with 2,816 retries. These times exclude waiting for the last archive pass. The worker published 260 and 256 catalog checkpoints respectively for those two million events. Both runs regularly filled the 8,192-event archive batches. The number of checkpoints does not measure total S3 requests or predict request volume at low traffic.

### Repeat the comparison

Choose a unique Compose project and fresh volumes for each interval. Set `BENCHMARK_FLUSH_SECONDS` to `30` or `1` before starting the stack. Run the tests sequentially to avoid resource contention.

```sh
export BENCHMARK_FLUSH_SECONDS=30
export COMPOSE_PROJECT_NAME="bucketstream-comparison-${BENCHMARK_FLUSH_SECONDS}-$$"
docker compose -f benchmark/compose.yaml up -d --build --wait bucketstream
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark \
  -duration=30s -concurrency=8,64,256 -events=2000000 -events-per-visitor=2 \
  -seed-workers=256 -queries=10
for trial in 2 3; do
  docker compose -f benchmark/compose.yaml restart bucketstream
  docker compose -f benchmark/compose.yaml up -d --no-recreate --wait bucketstream
  docker compose -f benchmark/compose.yaml run --rm --no-deps benchmark \
    -reports-only -duration=0 -events=2000000 -events-per-visitor=2 -queries=10
done
```

Save the output, then run `docker compose -f benchmark/compose.yaml down --volumes` in the same shell to discard that project's synthetic data.

## Reproduce the local benchmarks

The December 8, 2026 runs used release builds on an Apple M1 Pro with 10 cores, 32 GiB of RAM, and macOS 27.2.1. The Linux ARM64 Docker VM exposed 10 CPUs and 11.7 GiB of RAM. The benchmarks used local RustFS with S3 catalog checkpoints enabled, a one-second archive flush interval, and compaction and retention disabled.

### Ingestion

The published run measured the previous fixed-window quota of 1,000,000 submissions per site per minute. The current benchmark stack disables the per-IP limiter so a single load generator can exercise collector throughput. Set `BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND` and `BUCKETSTREAM_INGEST_IP_BURST` when starting the stack to test with a per-IP quota. The runner stops if it encounters HTTP 429. [Raw ingestion measurements](results/ingest-rate-limit-2026-12-08.json)

```sh
BENCHMARK_FLUSH_SECONDS=1 docker compose -f benchmark/compose.yaml up --build --wait bucketstream
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark \
  -events=0 -duration=30s -concurrency=8,64,256
```

### Report API

The published report measurements used the release backend at `caa90db`, before the collector quota was added. [Raw report measurements and image digest](results/local-2026-12-08.json)

On a fresh stack, seed two million events through the collector with two events per visitor. This is a one-million-visitor workload in a 30-day report window. The events arrive during the benchmark run and keep their original receipt timestamps.

```sh
BENCHMARK_FLUSH_SECONDS=1 docker compose -f benchmark/compose.yaml up --build --wait bucketstream
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark \
  -events=2000000 -events-per-visitor=2 -duration=0 -seed-workers=256 -queries=10
```

For stats and top pages, the report API table shows the first cache miss, one forced refresh, and the median of ten immediate cache hits. The realtime result is the median of eleven calls.

### Breakdown lookbacks

The dashboard breakdown rows use three fresh fixtures scaled to a rate of one million distinct visitors per 30 days, with two events per visitor. Use `-lookback-days` and `-events` of `30` and `2000000`, `7` and `466666`, or `1` and `66666`. Each fixture is seeded through the collector during its benchmark run, so the events are concentrated in a short period within the lookback.

On a fresh stack, seed the fixture first. Restart Bucketstream and wait for it to be ready before each measurement trial. The commands below show the 30-day fixture.

```sh
BENCHMARK_FLUSH_SECONDS=1 docker compose -f benchmark/compose.yaml up --build --wait bucketstream
docker compose -f benchmark/compose.yaml run --build --rm --no-deps benchmark \
  -seed-only -events=2000000 -events-per-visitor=2 -duration=0 -seed-workers=256 -lookback-days=30
docker compose -f benchmark/compose.yaml restart bucketstream
BENCHMARK_FLUSH_SECONDS=1 docker compose -f benchmark/compose.yaml up --wait bucketstream
docker compose -f benchmark/compose.yaml run --rm --no-deps benchmark \
  -reports-only -events=2000000 -events-per-visitor=2 -duration=0 -lookback-days=30 -queries=10
```

Each trial times visible breakdowns before any other historical report. **Cold** is the first request after a Bucketstream restart. **Warm refresh** immediately recomputes the report using `refresh=true`. Both return `X-Bucketstream-Report-Cache: MISS`. RustFS stays running and operating-system caches can persist between trials. The table shows medians across three restarts for cold and warm refresh, and across 30 cache hits for cached responses.

## Local commit and upload timings

On December 8, 2026, a native release build on an Apple M1 Pro sent archive writes to RustFS in local Docker. Up to 32 concurrent HTTP clients posted 256 pageviews per wave through the collector. Each wave waited for its archive batch to finish. The run used a three-second flush interval and excluded the first warmup wave. The eleven measured batches contained 2,816 events. The request-to-response p95 in the README diagram comes from the separate 256-worker ingest benchmark.

| Timed operation | Median | Samples |
| --- | ---: | ---: |
| SQLite transaction COMMIT call, after the row writes | 0.33 ms | 127 transactions, median 23 events each |
| Parquet HTTP PUT, timed through a loopback proxy to RustFS | 3.75 ms | 55 requests |
| Catalog checkpoint, from catalog copy through S3 manifest publication | 85 ms | 11 checkpoints |
| Whole archive batch, from staging the events through successful checkpoint publication | 202 ms | 11 batches of 256 events |

The release build used temporary monotonic timers around SQLite commit, archive staging through publication, and checkpoint synchronization. The whole-batch time includes DuckDB processing, Parquet writes and checkpoint publication. The scheduled wait and the later SQLite spool cleanup are outside that measurement. [Per-batch timing samples](results/archive-timings-2026-12-08.json)
