# Architecture

One Rust process runs two Actix Web HTTP listeners. The **collector** serves the tracker, accepts events, and exposes health probes. The **dashboard** serves the React bundle, reports, and optional site administration. The site registry loads from a private JSON object on S3 at startup.

```mermaid
flowchart LR
    Browser["Browser tracker"] --> Collector["Collector :8080"]
    Collector --> Queue["Bounded ingest queue"]
    Queue --> Writer["Single batch writer"]
    Writer --> Journal["Ingest journal on S3"]
    Writer --> SQLite["SQLite spool and live counters"]
    SQLite --> Worker["Archive worker"]
    Worker --> Catalog["Local DuckLake catalog"]
    Worker --> Parquet["Parquet on S3"]
    Worker --> Checkpoint["Catalog checkpoint on S3"]
    SQLite --> Reports["Dashboard and reports :8081"]
    Catalog --> Reports
    Parquet --> Reports
    Manifest["Site manifest on S3"] --> Collector
    Manifest --> Reports
```

1. **Accept.** The collector checks that the tracking domain and page hostname belong to the same site. The writer groups up to 256 submissions and commits new events, retry IDs and live counts in SQLite. With checkpoints enabled, `202 Accepted` also requires a successful S3 ingest journal write for each new batch. Failed journal writes return `503`.
2. **Archive and recover.** A background worker commits Parquet files and the last archived sequence together in DuckLake. It publishes the catalog checkpoint to S3 before reclaiming covered SQLite rows and journal batches. A replacement restores the catalog and replays journal events newer than its watermark. The bucket must have exactly one writer per archive prefix.
3. **Report.** Live reports read five minutes of SQLite counters. Historical reports use DuckDB to query the archive and include pending SQLite events. The archive sequence number tells each report where to split the two sources so an event is counted once during a flush.
