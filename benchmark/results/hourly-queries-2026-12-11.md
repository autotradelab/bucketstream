# Hourly archive query checks

These local runs used DuckDB 2.0.1 with two threads and a 768 MiB buffer manager budget. Timings are scope-specific. They do not predict production S3 latency.

## HTTP smoke test

The debug binary ingested 40,000 events for 20,000 visitors in 6.24 seconds with 48 workers and zero HTTP 503 retries. One warmup event went to a separate site. The test used loopback MinIO, a preloaded manifest, local catalog, disabled S3 checkpoints and a two-second flush interval. The benchmark client used local addresses and a temporary spool path. It queried a 30-day window with all events concentrated in one hour. The server restarted on the same local catalog between modes.

| Report | Exact first request | Exact forced refresh | Estimates first request | Estimates forced refresh |
| --- | ---: | ---: | ---: | ---: |
| Visible counts | 99.2 ms | 42.4 ms | 84.0 ms | 37.1 ms |
| Stats | 88.4 ms | 56.3 ms | 90.9 ms | 59.1 ms |
| Page counts | 32.0 ms | 32.8 ms | 29.5 ms | 29.1 ms |

Only stats uses the estimate setting. The client checked event and visitor totals, nonempty breakdown sections and response cache status. Estimated stats took slightly longer on this small fixture. Each cell represents one request.

## Isolated DuckDB measurements

- **Layout.** One month, 1,048,576 synthetic rows across 64 interleaved sites and a subset of columns. A single-site Parquet query counting distinct visitors and paths took a median 11 ms unsorted and 4 ms sorted after warmup over five reads. Both returned 16,384 visitors and 625 paths. One bulk DuckLake insert took 142 ms unsorted and 384 ms sorted.
- **Identity type.** Two million in-memory rows, one million visitors with two events each, one host. Counting distinct host and visitor pairs took a median 86 ms as strings and 66 ms as UUIDs over five alternating runs.
- **Visitor estimates.** Two million in-memory rows, one host, two consecutive events per visitor and 33,334 events per UTC hour. IDs were MD5 digests of the integer visitor number interpreted as UUIDs. Five warmed runs gave a median 52 ms for exact distinct pairs from hourly visitors and 9 ms for the sketch merge including the daily and overall estimates. The overall estimate was 1,024,981 for 1,000,000 visitors, 2.50% high. These times exclude constructing both summaries, session metrics, HTTP and storage I/O.
