# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
ARG BUILDKIT_SBOM_SCAN_CONTEXT=true

FROM node:24-bookworm-slim@sha256:f3690d9da7fcdea20facb2f14f08cbd0f6e442164d8b4bae44f11e850597b48f AS dashboard
RUN install -d -o node -g node /build/web
WORKDIR /build/web
COPY --chown=node:node web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN npm install --global "$(node -p 'require("./package.json").packageManager')"
USER node
RUN pnpm install --frozen-lockfile
COPY --chown=node:node web/ ./
COPY LICENSE NOTICE LICENSE_AUDIT.md /build/
COPY licenses/ /build/licenses/
COPY vendor/ /build/vendor/
RUN pnpm run build

FROM rust:1.96-bookworm@sha256:a339861ae23e9abb272cea45dfafde21760d2ce6577a70f8a926153677902663 AS server
ARG TARGETARCH
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) checksum=e25502612fed533a243b61f23a2a574daad030e7e88906222a5f0ab30d06769e ;; \
      arm64) checksum=811e8b4d0226f5e531f583aadc798070ffb33b350e3823be563a2ebeb2c68593 ;; \
      *) echo "Unsupported DuckDB architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    archive="duckdb-shared-libs-linux-$TARGETARCH.tar.gz"; \
    curl --fail --silent --show-error --location --retry 3 \
      "https://github.com/duckdb/duckdb/releases/download/v2.0.1/$archive" -o "/tmp/$archive"; \
    echo "$checksum  /tmp/$archive" | sha256sum -c -; \
    mkdir -p /opt/duckdb; \
    tar -xzf "/tmp/$archive" -C /opt/duckdb; \
    rm "/tmp/$archive"
RUN cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" /tmp/rust-library-notices.html
ENV DUCKDB_LIB_DIR=/opt/duckdb
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ ./src/
COPY vendor/ ./vendor/
COPY --from=dashboard /build/web/public/tracker.js ./web/public/tracker.js
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target,id=bucketstream-target-$TARGETARCH \
    cargo build --release --locked \
    && install target/release/bucketstream /build/bucketstream

FROM cgr.dev/chainguard/glibc-dynamic:latest@sha256:975a3e321b5169d7c78fcc559481eaacbe4220659c713ff4e896d9766f534f34 AS runtime
LABEL org.opencontainers.image.licenses="Elastic-2.0"
ENV BUCKETSTREAM_DATA_DIR=/var/lib/bucketstream \
    BUCKETSTREAM_DASHBOARD_DIR=/opt/bucketstream/dashboard \
    BUCKETSTREAM_DEVICE_RULES_DIR=/opt/bucketstream/device-detector/regexes \
    BUCKETSTREAM_REFERRER_RULES=/opt/bucketstream/snowplow-referer-parser/referers.yml \
    LD_LIBRARY_PATH=/opt/duckdb
# Initialize the ownership of newly created Compose volumes.
COPY --chown=10001:10001 <<EOF /var/lib/bucketstream/.keep
EOF
COPY --from=server /opt/duckdb/libduckdb.so* /opt/duckdb/
COPY --from=server /build/bucketstream /usr/local/bin/bucketstream
COPY vendor/snowplow-referer-parser/ /opt/bucketstream/snowplow-referer-parser/
COPY vendor/device-detector/ /opt/bucketstream/device-detector/
COPY --from=dashboard /build/web/dist/ /opt/bucketstream/dashboard/
COPY LICENSE NOTICE /opt/bucketstream/
COPY licenses/server-dependencies.txt licenses/duckdb-notices.txt /opt/bucketstream/licenses/
COPY vendor/db-ip/README.md /opt/bucketstream/licenses/db-ip.md
COPY --from=server /tmp/rust-library-notices.html /opt/bucketstream/licenses/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bucketstream"]
