# Bucketstream license audit

Reviewed on November 24, 2026 against the current workspace and lockfiles.

License selection updated December 1, 2026: original Bucketstream code is now
source-available under Elastic License 2.0 (`Elastic-2.0`), with root LICENSE and
NOTICE files and matching package metadata. Third-party components retain their
own terms. Snowplow data is shipped as a separate runtime file. Review the mixed-license distribution before public release. Earlier dependency inventories remain
historical snapshots rather than an audit of the current release artifacts.

The review covers declared dependency licenses, available local license texts, vendored data, frontend assets, and the top-level licenses of external runtime components. Declared metadata is evidence for triage. A complete binary/container compliance review also needs the precise release artifacts and their bundled third-party notices.

## Release notice bundle, December 8, 2026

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

## Historical dependency inventories

The [full CSV inventory](licenses/dependency-inventory.csv) lists every package, version, declared license expression, and evidence source. The inventories overlap and their counts must not be added as distinct dependencies.

| Inventory | Entries | Evidence |
| --- | ---: | --- |
| Resolved Rust dependencies | 250 | Offline locked Cargo metadata, registry manifests, top-level notice filenames |
| npm lock | 209 | web/package-lock.json, including optional platform packages |
| pnpm lock | 203 | web/pnpm-lock.yaml, exact installed/locked metadata and npm registry metadata for 25 additional platform versions |
| Installed frontend packages | 134 | Local pnpm package manifests, including leftover packages |

All 250 Rust dependencies declare a license. The Rust graph contains permissive licenses or permissive alternatives, including MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, CC0, and the Unlicense. The LGPL alternative on r-efi is optional alongside MIT and Apache-2.0. Preserve notices for every selected alternative and all conjunctive requirements. Slash-form legacy declarations are preserved verbatim in the inventory and need normalization when generating a release notice bundle.

Actix Web and Tokio use MIT. DuckDB's Rust bindings and rusqlite use MIT. ua-parser uses Apache-2.0, maxminddb uses ISC, and ip_network uses BSD-2-Clause. Crypto dependencies offer MIT/Apache alternatives. SQLite itself is public domain. The SQLCipher source present inside the registry crate is outside the selected bundled-SQLite feature path. [SQLite copyright](https://www.sqlite.org/copyright.html)

Most frontend dependencies use MIT, ISC, Apache-2.0, or BSD. Additional terms include Lucide’s ISC and inherited MIT notices, OFL font files, MPL-2.0 build tools, CC-BY-4.0 browser data, and BlueOak-1.0.0 tooling. The exact packages appear in the CSV.

At the time of the historical inventory, the npm and pnpm locks resolved different versions. The current dashboard notice bundle uses the clean pnpm installation described above. Dependencies used only to build the app generally have different distribution implications from libraries and assets shipped in the browser bundle.

## Bundled datasets and assets

| Component | Terms and evidence | Release assessment |
| --- | --- | --- |
| uap-core regexes.yaml | Apache-2.0. Bundled notice credits Google Inc. The snapshot came with ua-parser 0.2.2. | Open-source compatible. Preserve the copyright notice and supply the full Apache-2.0 text in distributions. The current vendor LICENSE contains a short notice and URL, rather than the full text. |
| Snowplow referers.yml | Upstream explicitly credits Matomo data, copyright 2012 Matthieu Aubry, under GPLv3. COPYING is bundled. | The image ships the YAML, notice and GPL separately. The server reads a configurable file at startup. Review the scope of GPL obligations for the distributed combination. |
| GA4 source categories | Operator-supplied CSV only. | The Google dataset was removed from the current source tree and image. |
| DB-IP Country Lite, December 2026 | CC BY 4.0. The snapshot is bundled unchanged, with source and checksums in its [dataset notice](vendor/db-ip/README.md). | The image includes the dataset notice, and the dashboard links to DB-IP on pages using country data. |
| Astryx core and Neutral theme | MIT. Installed from Meta's public Astryx packages; the generated theme registry and agent documentation identify the exact integration. | Commercial and public use are permitted subject to the MIT notice requirements. |
| Browser Logos assets | The project states that logos and trademarks belong to their respective owners and makes everything else available under MIT. A distribution notice is bundled in web/public/third-party/browser-logos. | Use is limited to identifying the corresponding browsers; retain the notice and do not imply endorsement. |
| Operating System Logos assets | MIT package and repository license, copyright 2019 Yıldıray Eyüp Erdoğan. Full text is bundled in web/public/third-party/operating-system-logos/LICENSE. Individual OS marks remain their owners' trademarks. | Permissive for commercial and public distribution with the MIT notice retained; use marks only for identification. |
| Map geometry | Natural Earth v5.1.2 admin-0 country boundaries, 1:110m scale. Public domain. | The dashboard bundles the boundaries with reduced coordinate precision and country-code metadata. Keep the source link in the README. |
| mapcn, MapLibre GL JS, and Lucide | mapcn is MIT. The upstream mapcn, MapLibre, and Lucide license texts are included in web/public/third-party/mapcn. | Preserve the notices with the distributed dashboard. |
| favicon.svg, tracker, application code | Locally authored files according to session provenance. | Original code is covered by the project’s Elastic License 2.0. Similar metrics, the published hash idea, and a comparable layout do not establish that Plausible code was copied. This review did not perform a source-similarity or design-rights analysis. |

Sources for the table are [Snowplow's copyright statement](https://github.com/snowplow-referer-parser/referer-parser#copyright-and-license), [Google's channel definitions and download](https://support.google.com/analytics/answer/9756891?hl=en), [Google's table](https://storage.googleapis.com/support-kms-prod/qn1xhBu8MVcZPIZ2WZMNdI40FtZXFPGYxj2K), [DB-IP licensing](https://db-ip.com/db/lite.php), [Astryx](https://github.com/meta/astryx), [Browser Logos](https://github.com/alrra/browser-logos), [Operating System Logos](https://github.com/ngeenx/operating-system-logos), [world-atlas license](https://github.com/topojson/world-atlas/blob/master/LICENSE), and [Natural Earth terms](https://www.naturalearthdata.com/about/terms-of-use/).

Google's help page offers a download but does not state an open-data license. Google's general terms retain intellectual-property rights. Downloadability, third-party reuse, and attribution do not independently establish a redistribution grant. Whether these factual classifications attract copyright or database rights, and any applicable exception, remains a legal question. Taking a fresh copy directly from Google would improve provenance while leaving this permission question open. [Google content terms](https://policies.google.com/terms#toc-content)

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

The README requires DuckDB 2.0.1. Local Homebrew installs include 2.0.1, and the Rust binding is 1.20001.0. No complete SBOM of the shared library or downloaded extension artifacts was generated in this audit.

External license evidence includes [DuckDB](https://github.com/duckdb/duckdb/blob/main/LICENSE), [DuckLake](https://github.com/duckdb/ducklake/blob/main/LICENSE), [httpfs](https://github.com/duckdb/duckdb-httpfs/blob/main/LICENSE), [aws extension](https://github.com/duckdb/duckdb-aws/blob/main/LICENSE), [RustFS](https://github.com/rustfs/rustfs/blob/main/LICENSE), and [Mozilla's MPL FAQ](https://www.mozilla.org/en-US/MPL/2.0/FAQ/).

## Release decisions remaining

1. Review whether the packaged Snowplow data and ELv2 application qualify as independent works for the public distribution.
2. Preserve the Astryx, Browser Logos, and Operating System Logos notices in frontend distributions, and use the third-party trademarks only for identification.
3. Original project code now uses ELv2 with matching manifest metadata and third-party exceptions in NOTICE. Resolve compatibility and redistribution questions for the actual combined artifacts before release.
4. Recheck the release notices when dependency versions or distributed artifacts change.

Preserving the source and credit for a dataset is necessary where its terms require it, and it does not by itself settle redistribution or derivative-work obligations. The remaining questions concern the exact distribution and intended project license.

## Device parser change — November 26, 2026

The active ingestion parser now uses `device-detector-rs` 0.1.1 (MIT), replacing
`ua-parser`. Pinned Matomo rule files are distributed separately under
`vendor/device-detector/` with their LGPL-3.0-or-later headers and upstream LICENSE.
The container retains those files and their notices. The former uap-core snapshot
has been removed from the active source tree. Historical inventory counts above predate this dependency change and are not a release audit
of the updated dependency graph.
