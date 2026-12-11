# Architecture

One Rust process runs two Actix Web HTTP listeners. The **collector** serves the tracker, accepts events, and exposes health probes. The **dashboard** serves the React bundle, reports, and optional site administration. The site registry loads from a private JSON object on S3 at startup.

```mermaid
flowchart LR
    Browser["Browser tracker"] --> Collector["Collector :8080"]
    Collector --> Queue["Bounded ingest queue"]
    Queue --> SQLite["SQLite spool and live counters"]
    SQLite --> Worker["Archive worker"]
    Worker --> Catalog["Local DuckLake catalog"]
    Worker --> Parquet["Parquet on S3"]
    SQLite --> Reports["Dashboard and reports :8081"]
    Catalog --> Reports
    Parquet --> Reports
    Manifest["Site manifest on S3"] --> Collector
    Manifest --> Reports
```

1. **Accept.** The collector checks that the tracking domain and page hostname belong to the same site. The SQLite writer commits the event, retry deduplication record, and live counter in one durable WAL transaction. The collector then returns `202 Accepted`.
2. **Archive.** A background worker copies pending rows in batches to DuckLake, which stores event data as Parquet on S3. The batch and its last sequence number commit together. SQLite rows are reclaimed after the archive commit, and the sequence lets the worker reconcile an interrupted flush on restart.
3. **Report.** Live reports read five minutes of SQLite counters. Historical reports use DuckDB to query the archive and include pending SQLite events. The archive sequence number tells each report where to split the two sources so an event is counted once during a flush.
