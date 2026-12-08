#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

# A separate Compose project gives every run an empty archive, spool and response cache.
export COMPOSE_PROJECT_NAME="bucketstream-browser-$$"
export BUCKETSTREAM_BOOTSTRAP_FILE=./scripts/browser-tests/sites.json
export BUCKETSTREAM_COLLECTOR_PORT="${BUCKETSTREAM_COLLECTOR_PORT:-19384}"
export BUCKETSTREAM_DASHBOARD_PORT="${BUCKETSTREAM_DASHBOARD_PORT:-19385}"
export RUSTFS_PORT="${RUSTFS_PORT:-19383}"
cleanup() {
  if [[ "$?" != 0 ]]; then docker compose logs --tail 50 bucketstream >&2; fi
  docker compose down --volumes --rmi local
}
trap cleanup EXIT
npm ci --prefix scripts/browser-tests --no-audit --no-fund
docker compose up --build --wait
node --test scripts/browser-tests/reports.test.mjs
