# Bucketstream license audit

Original Bucketstream code is available under the [Elastic License 2.0](LICENSE).
Third-party components retain their own licenses. See [NOTICE](NOTICE) for attribution.

This audit covers dependency metadata, local license texts, bundled datasets,
frontend assets and external runtime components. It does not establish license
compatibility for a particular binary or container image.

## Notices in the container image

The Docker build uses `Cargo.lock` and a frozen install of `web/pnpm-lock.yaml` with the pnpm version pinned in `web/package.json`.
[Server notices](licenses/server-dependencies.txt) cover the union of normal
Cargo dependency trees for GNU/Linux amd64 and arm64. [DuckDB notices](licenses/duckdb-notices.txt)
cover the pinned v2.0.1 source distribution, including its third_party and native
extension notices. The builder supplies the Rust standard library copyright file
for the actual toolchain. The pinned Chainguard base supplies the runtime system packages.

[Dashboard notices](web/public/third-party/dashboard-dependencies.txt) cover
the pnpm production dependencies plus Vite and Tailwind, whose output can contain
runtime helpers and styles. The bundle includes package versions, upstream
copyright and license texts. Identical texts are shared across named components.
The Figtree font and artwork notices remain under web/public/third-party/.
Refresh these files when changing the locks, native library, or bundled assets.

## Dependency inventories from November 24, 2026

The [full CSV inventory](licenses/dependency-inventory.csv) lists every package, version, declared license expression, and evidence source. The inventories overlap and their counts must not be added as distinct dependencies.

| Inventory | Entries | Evidence |
| --- | ---: | --- |
| Resolved Rust dependencies | 250 | Offline locked Cargo metadata, registry manifests, top-level notice filenames |
| npm lock | 209 | web/package-lock.json, including optional platform packages |
| pnpm lock | 203 | web/pnpm-lock.yaml, exact installed/locked metadata and npm registry metadata for 25 additional platform versions |
| Installed frontend packages | 134 | Local pnpm package manifests, including leftover packages |

All 250 Rust dependencies declare a license. The Rust graph contains permissive licenses or permissive alternatives, including MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, CC0, and the Unlicense. The LGPL alternative on r-efi is optional alongside MIT and Apache-2.0. Preserve notices for every selected alternative and all conjunctive requirements. Slash-form legacy declarations are preserved verbatim in the inventory and need normalization when generating a notice bundle.

Actix Web and Tokio use MIT. DuckDB's Rust bindings and rusqlite use MIT. ua-parser uses Apache-2.0, maxminddb uses ISC, and ip_network uses BSD-2-Clause. Crypto dependencies offer MIT/Apache alternatives. SQLite itself is public domain. The SQLCipher source present inside the registry crate is outside the selected bundled-SQLite feature path. [SQLite copyright](https://www.sqlite.org/copyright.html)

Most frontend dependencies use MIT, ISC, Apache-2.0, or BSD. Additional terms include Lucide’s ISC and inherited MIT notices, OFL font files, MPL-2.0 build tools, CC-BY-4.0 browser data, and BlueOak-1.0.0 tooling. The exact packages appear in the CSV.

At the time of the historical inventory, the npm and pnpm locks resolved different versions. The current dashboard notice bundle uses the clean pnpm installation described above. Dependencies used only to build the app generally have different distribution implications from libraries and assets shipped in the browser bundle.

## Bundled datasets and assets

| Component | Terms and evidence | Distribution notes |
| --- | --- | --- |
| Device detection | `device-detector-rs` 0.1.1 (MIT) and Matomo rules (LGPL-3.0-or-later). | The container includes the rule files, headers and license from `vendor/device-detector/`. The historical inventory predates the replacement of `ua-parser` and uap-core. |
| Snowplow referers.yml | Upstream explicitly credits Matomo data, copyright 2012 Matthieu Aubry, under GPLv3. COPYING is bundled. | The image ships the YAML, notice and GPL separately. The server loads the replaceable YAML at runtime. Provider matching can be disabled with `BUCKETSTREAM_REFERRER_RULES=off`. This audit does not determine whether the dataset and application qualify as independent works under the GPL. |
| GA4 source categories | Operator-supplied CSV only. | The Google dataset was removed from the current source tree and image. |
| DB-IP Country Lite, December 2026 | CC BY 4.0. The snapshot is bundled unchanged, with source and checksums in its [dataset notice](vendor/db-ip/README.md). | The image includes the dataset notice, and the dashboard links to DB-IP on pages using country data. |
| Astryx core and Neutral theme | MIT. See the [Astryx license](web/public/third-party/astryx/LICENSE). | Commercial and public use are permitted subject to the MIT notice requirements. |
| Browser Logos assets | The project states that logos and trademarks belong to their respective owners and makes everything else available under MIT. A distribution notice is bundled in web/public/third-party/browser-logos. | Use is limited to identifying the corresponding browsers; retain the notice and do not imply endorsement. |
| Operating System Logos assets | MIT package and repository license, copyright 2019 Yıldıray Eyüp Erdoğan. Full text is bundled in web/public/third-party/operating-system-logos/LICENSE. Individual OS marks remain their owners' trademarks. | Permissive for commercial and public distribution with the MIT notice retained; use marks only for identification. |
| Map geometry | Natural Earth v5.1.2 admin-0 country boundaries, 1:110m scale. Public domain. | The dashboard bundles the boundaries with reduced coordinate precision and country-code metadata. Keep the source link in the README. |
| mapcn, MapLibre GL JS, and Lucide | mapcn is MIT. The upstream mapcn, MapLibre, and Lucide license texts are included in web/public/third-party/mapcn. | Preserve the notices with the distributed dashboard. |

Sources for the table are [Snowplow's copyright statement](https://github.com/snowplow-referer-parser/referer-parser#copyright-and-license), [Google's channel definitions and download](https://support.google.com/analytics/answer/9756891?hl=en), [Google's table](https://storage.googleapis.com/support-kms-prod/qn1xhBu8MVcZPIZ2WZMNdI40FtZXFPGYxj2K), [DB-IP licensing](https://db-ip.com/db/lite.php), [Astryx](https://github.com/meta/astryx), [Browser Logos](https://github.com/alrra/browser-logos), [Operating System Logos](https://github.com/ngeenx/operating-system-logos), [world-atlas license](https://github.com/topojson/world-atlas/blob/master/LICENSE), and [Natural Earth terms](https://www.naturalearthdata.com/about/terms-of-use/).

Google's help page offers a download but does not state an open-data license. Google's general terms retain intellectual-property rights. Downloadability, third-party reuse, and attribution do not independently establish a redistribution grant. Whether these factual classifications attract copyright or database rights, and any applicable exception, remains a legal question. [Google content terms](https://policies.google.com/terms#toc-content)

## External software and build tooling

| Component | Upstream license | Distribution implications |
| --- | --- | --- |
| DuckDB shared library and Parquet support | MIT, with bundled dependencies carrying their own notices | Rust manifests do not inventory the native shared library's internal dependencies. Include its complete third-party notices if distributing the library. |
| DuckLake, httpfs, aws extensions | Top-level MIT | Downloaded dynamically by src/archive/connection.rs. Their native bundled dependencies need artifact-specific notices if shipped in an image or binary package. |
| RustFS | Apache-2.0 | Independent S3 service. Compose pins the RustFS image by digest. Releasing a Compose file differs from redistributing the full image. Review that image separately if redistributing it. |
| SQLite bundled through libsqlite3-sys | Public domain SQLite plus MIT wrapper | Keep wrapper notices. Selected features use bundled SQLite. |
| Vite, TypeScript, Tailwind and build dependencies | Mostly MIT/Apache plus MPL-2.0 Lightning CSS and CC-BY-4.0 caniuse-lite | Preserve relevant notices when distributing tools. MPL applies to covered files and their modifications, rather than automatically relicensing generated CSS or the application. |
| Docker/Compose, AWS CLI, curl, jq, SQLite CLI, DuckDB CLI | External user-installed tools with their own licenses | Referencing a tool in scripts does not incorporate its implementation into Bucketstream. Audit each if distributing them together. |
| S3 service | Selected provider's service terms | Using an S3-compatible API does not introduce the provider's code into the application. |

The locally inspected RustFS image reports version 1.0.6 and digest rustfs/rustfs@sha256:ee717072290bec9b11abfc0365f8310b00df1cd9b3639943edae47bdef05044a. Its Apache-2.0 label agrees with the upstream project license. Its base OS packages and complete internal dependency graph were not independently scanned. The latest tag can change.

The project uses DuckDB 2.0.1 and Rust binding 1.20001.0. No complete SBOM of the shared library or downloaded extension artifacts was generated in this audit.

External license evidence includes [DuckDB](https://github.com/duckdb/duckdb/blob/main/LICENSE), [DuckLake](https://github.com/duckdb/ducklake/blob/main/LICENSE), [httpfs](https://github.com/duckdb/duckdb-httpfs/blob/main/LICENSE), [aws extension](https://github.com/duckdb/duckdb-aws/blob/main/LICENSE), [RustFS](https://github.com/rustfs/rustfs/blob/main/LICENSE), and [Mozilla's MPL FAQ](https://www.mozilla.org/en-US/MPL/2.0/FAQ/).
