# Development

## Run Rust on the host

Use Rust 1.96.0 or later, the [DuckDB 2.0.1 shared library](https://github.com/duckdb/duckdb/releases/tag/v2.0.1) for your architecture, Docker Compose, AWS CLI, and curl. Point `DUCKDB_LIB_DIR` at the matching library if needed. DuckDB installs its extensions on first archive use or historical query.

Run from the repository root. These example credentials must match the RustFS container.

```sh
export AWS_ACCESS_KEY_ID=bucketstream-local
export AWS_SECRET_ACCESS_KEY=bucketstream-local-secret
export AWS_DEFAULT_REGION=us-east-1
export BUCKETSTREAM_S3_ENDPOINT=http://127.0.0.1:19000
export BUCKETSTREAM_S3_URI=s3://bucketstream/events/
export BUCKETSTREAM_SITES_S3_URI=s3://bucketstream/config/sites.json
export BUCKETSTREAM_REPORT_AUTH=off

docker compose up -d rustfs
curl --retry 15 --retry-delay 1 --retry-all-errors -fsS "$BUCKETSTREAM_S3_ENDPOINT/health"
aws --endpoint-url "$BUCKETSTREAM_S3_ENDPOINT" s3api create-bucket --bucket bucketstream

BUCKETSTREAM_AUTO_SETUP=true \
  BUCKETSTREAM_BOOTSTRAP_SITES_JSON="$(cat sites.example.json)" \
  cargo run --locked
```

After bootstrap, use `cargo run --locked` with the same exported settings.

## Build the dashboard and tracker

Use Node.js 24 and the pnpm version pinned in `web/package.json`. To install that version, run `npm install --global "$(node -p 'require("./web/package.json").packageManager')"` from the repository root. With the Rust dashboard listener running, start Vite and open [the development dashboard](http://localhost:5173/).

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web run dev
```

Build the production assets and test the tracker bundle.

```sh
pnpm --dir web run build
pnpm --dir web run test:tracker
```

The production build writes to `web/dist/`. Rust serves the static bundle directly. Edit the tracker in [web/tracker/src](../web/tracker/src) and commit the regenerated [web/public/tracker.js](../web/public/tracker.js). Use `pnpm --dir web run build:tracker` to rebuild it independently, or `watch:tracker` and `typecheck:tracker` during development. Rust embeds the tracker at compile time, so rebuild and restart it after tracker changes.

## Update report responses

The [report schema](reports.schema.json) indexes the Rust responses under `$defs`. The top-level object groups the types for generation. Each route returns its own response. The web client infers its types from [generated Zod validators](../web/src/lib/reports.generated.ts). Only tests need the Rust schema generator.

After changing a serialized report or site type, run these commands from the repository root and commit both generated files.

```sh
UPDATE_REPORT_SCHEMA=1 cargo test --locked report_contract
pnpm --dir web run generate:reports
node --test web/test/*.test.ts
```

The Rust and web tests check each step for drift. Keep older-server compatibility in [the generator](../web/scripts/generate-reports.mjs) and labels, colors and icons in [reporting.ts](../web/src/lib/reporting.ts).

## Format and lint

CI checks formatting and linting on pull requests and pushes to `main`. Rust uses Rustfmt and Clippy. The dashboard and tracker use [Biome](https://biomejs.dev/), with the generated tracker bundle and generated Astryx theme module excluded from formatting.

Run these commands from the repository root to apply formatting automatically.

```sh
cargo fmt --all
pnpm --dir web run format
```

Run the same checks as CI before pushing. Install Rustfmt and Clippy with `rustup component add rustfmt clippy` if needed.

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-targets --all-features --locked
pnpm --dir web run check
```

Rust tests need the DuckDB 2.0.1 shared library described above. CI downloads the same checksum-verified Linux library used by the container before running the tests. Package lints forbid unsafe application code and flag debug macros, unfinished `todo!` calls, and redundant clones.

To apply Biome's safe fixes and organize imports, run `pnpm --dir web run check --write`.

## Browser report regressions

Run `./scripts/browser-tests/run.sh` with Docker Compose, Node.js 24, npm, and Google Chrome installed. The runner builds the dashboard and server in an isolated Compose project, ingests real pageviews, and removes its containers and volumes on exit. The same command runs in the dashboard CI workflow.

The tests watch the rendered counts while the Netherlands popup stays open through a dashboard refresh, and while the all-sites overview serves a cached response and then refreshes its site cards. The overview check waits through the real 30-second report cache lifetime.

## Verify recovery

With the DuckDB CLI, jq, and sqlite3 installed alongside the host development dependencies, run the [recovery proof](../scripts/prove-restart.sh).

```sh
cargo test --locked
cargo build --locked
./scripts/prove-restart.sh
```

The proof creates a disposable RustFS instance and checks site setup, live reporting before archival, retry deduplication after a forced restart and stable counts through compaction. It checks recovery from a published checkpoint on an empty disk, local acceptance during a storage outage, legacy catalog adoption and refusal to publish from a superseded volume. It verifies that the archived Parquet contains the test pageview exactly once.

Run `python3 -B -m unittest discover -s scripts` to check the offline [catalog chunk cleanup](ducklake-catalog-checkpoints.md#remove-obsolete-catalog-chunks) with simulated object storage.

## Code map

| File | Responsibility |
| --- | --- |
| [src/config/mod.rs](../src/config/mod.rs) | Server environment variables, defaults, validation, and fixed operational limits |
| [src/main.rs](../src/main.rs) | Listener startup, shared service wiring, and graceful shutdown |
| [src/http/](../src/http/) | Collector, reporting, and site-administration routes, request validation, and HTTP responses |
| [src/model/mod.rs](../src/model/mod.rs), [src/site_manifest.rs](../src/site_manifest.rs) | Site and event types, hostname lookup, and the S3 site registry |
| [src/spool/mod.rs](../src/spool/mod.rs), [src/archive/mod.rs](../src/archive/mod.rs) | Durable ingestion, archiving, and compaction |
| [reporting types](../src/reporting/types.rs), [snapshots](../src/reporting/snapshot.rs) | Time ranges, site selection, and consistent SQLite and DuckLake reads |
| [src/reporting/service.rs](../src/reporting/service.rs), [stats](../src/reporting/service/stats/mod.rs) | Snapshot coordination, historical totals, and visit metrics |
| [src/breakdowns/](../src/breakdowns/mod.rs), [src/funnels/](../src/funnels/mod.rs) | Ranked dimensions and ordered session funnels |
| [src/telemetry/mod.rs](../src/telemetry/mod.rs), [src/visitor.rs](../src/visitor.rs) | Attribution, geography, device enrichment, and daily visitor IDs |
| [web/src](../web/src), [web/tracker/src](../web/tracker/src) | React dashboard and standalone TypeScript tracker |
