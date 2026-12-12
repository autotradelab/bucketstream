# One million events · API comparison

December 11, 2026 · [Full comparison CSV](million-api-2026-12-11-comparison.csv) · [Previous samples](million-api-2026-12-11-6d2f9bf.jsonl) · [Current samples](million-api-2026-12-11.jsonl)

Previous is commit `6d2f9bf`. Current is the hourly archive working tree from the [million-event run](million-api-2026-12-11.md). Each version processed one million synthetic events and served 1,347 GETs. All response checks passed. Negative latency changes mean faster responses. Percentages use unrounded medians.

## Reporting latency

Median milliseconds across three API restarts per version. First requests and forced refreshes were confirmed report-cache misses. Requests in a trial shared DuckDB and operating-system caches. The CSV includes verified hits and direct calls.

| Report | Previous | Current | Change | Previous refresh | Current refresh | Change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Dashboard with funnel | 1,709.4 | 1,286.0 | -24.8% | 1,693.0 | 1,280.7 | -24.4% |
| Daily stats | 319.8 | 203.4 | -36.4% | 329.3 | 211.7 | -35.7% |
| Hourly stats | 319.3 | 206.0 | -35.5% | 318.7 | 207.2 | -35.0% |
| Two-site overview | 366.9 | 244.6 | -33.3% | 341.2 | 227.6 | -33.3% |
| Visible counts | 82.3 | 51.6 | -37.3% | 80.3 | 48.9 | -39.1% |
| Visible with visitors | 358.7 | 263.9 | -26.4% | 356.4 | 264.4 | -25.8% |
| All counts | 212.7 | 136.6 | -35.8% | 216.2 | 137.0 | -36.6% |
| All with visitors | 1,219.7 | 1,017.6 | -16.6% | 1,184.8 | 1,025.7 | -13.4% |
| All with visitors and funnel | 1,351.3 | 1,086.6 | -19.6% | 1,348.4 | 1,107.5 | -17.9% |

## Individual breakdowns

First report-cache miss in milliseconds. Entry pages, exit pages and custom events have no distinct visitor field. Both request modes were timed. Other dimensions automatically use estimated visitor rankings at this volume. Headline visitor counts are exact.

| Dimension | Previous counts | Current counts | Change | Previous with visitors | Current with visitors | Change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `browsers` | 76.6 | 46.8 | -38.8% | 194.1 | 111.4 | -42.6% |
| `campaign_content` | 78.1 | 47.1 | -39.7% | 191.2 | 115.5 | -39.6% |
| `campaign_media` | 77.8 | 46.0 | -40.8% | 191.1 | 111.3 | -41.8% |
| `campaign_sources` | 78.3 | 46.8 | -40.2% | 205.2 | 114.0 | -44.4% |
| `campaign_terms` | 78.6 | 50.2 | -36.2% | 191.4 | 113.2 | -40.9% |
| `campaigns` | 77.1 | 47.8 | -38.0% | 191.6 | 114.1 | -40.4% |
| `channels` | 78.2 | 49.2 | -37.1% | 196.4 | 117.3 | -40.3% |
| `cities` | 77.8 | 47.3 | -39.3% | 198.0 | 112.9 | -43.0% |
| `countries` | 77.4 | 47.6 | -38.6% | 191.5 | 113.6 | -40.7% |
| `devices` | 77.2 | 47.3 | -38.7% | 191.5 | 112.0 | -41.5% |
| `entry_pages` | 179.4 | 124.3 | -30.7% | 181.3 | 121.4 | -33.0% |
| `events` | 76.4 | 48.0 | -37.1% | 79.0 | 47.9 | -39.4% |
| `exit_pages` | 177.5 | 120.9 | -31.9% | 186.9 | 122.4 | -34.5% |
| `operating_systems` | 76.2 | 49.1 | -35.5% | 192.4 | 113.1 | -41.2% |
| `pages` | 93.8 | 55.6 | -40.8% | 193.0 | 112.1 | -41.9% |
| `referrers` | 78.9 | 50.7 | -35.7% | 200.8 | 119.5 | -40.5% |
| `regions` | 76.3 | 51.0 | -33.2% | 192.5 | 115.7 | -39.9% |
| `sources` | 76.3 | 49.1 | -35.6% | 190.4 | 108.6 | -43.0% |

## Ingest and file layout

One run per version. Higher acceptance throughput is better. Latencies cover successful POSTs, with archiving continuing in the background.

| Measure | Previous | Current | Change |
| --- | ---: | ---: | ---: |
| Accepted events/s | 16,702.86 | 16,337.20 | -2.2% |
| Seconds to accept 1M | 59.87 | 61.21 | +2.2% |
| POST p50 ms | 9.63 | 9.19 | -4.6% |
| POST p95 ms | 20.66 | 20.60 | -0.3% |
| POST p99 ms | 33.27 | 40.83 | +22.7% |
| HTTP 503 retries | 0 | 0 | — |
| Raw Parquet objects including warmup | 131 | 42 | -67.9% |

## What the comparison covers

- Same native release configuration, local MinIO, preloaded manifest, two DuckDB threads, 768 MiB buffer manager, local catalog, no S3 checkpoints, four-second flush interval and 192 seed workers. The current run preceded the previous build. The two versions used independent stores and the default batch sizes of 8,192 previously and 32,768 currently.
- The same generator supplied 900,000 pageviews and 100,000 custom events across 500,000 visitors and sessions. The previous API used a UUID encoding of each session number. The new API took that number directly. Both versions recorded events in arrival order, so concurrent writes can change entry, exit and funnel results. The checks cover totals and populated sections. Rankings can differ between runs.
- Both used the same 30-day window ending at midnight UTC on December 12. All events landed within one UTC hour. This isolates a concentrated burst and whole-hour summary reads. It cannot predict remote S3 performance, concurrent dashboard load or a month of spread-out events.
- Three sequential, shuffled report trials per version used matching seeds and fresh API processes. No storage cache flushes were performed. Small differences may reflect run-to-run variation. This comparison measures all changes together.

## Independent funnel check

A direct scan of both Parquet archives verified 500,000 visitor sessions with two events each. In each archive, 930 sessions reached `/page/0` and 72 contained both that pageview and a signup. The previous run recorded the pageview first in 34 sessions and the signup first in 38. The current run recorded the pageview first in 47 and the signup first in 25. The API matched the stored event sequence in both runs. The difference reflects arrival order under concurrent ingestion.
