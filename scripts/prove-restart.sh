#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

for command in docker aws curl jq duckdb sqlite3; do
  command -v "$command" >/dev/null || { echo "required command: $command" >&2; exit 1; }
done
binary="${BUCKETSTREAM_BIN:-$PWD/target/debug/bucketstream}"
test -x "$binary" || { echo "build Bucketstream first or set BUCKETSTREAM_BIN" >&2; exit 1; }

scratch="$(mktemp -d)"
project="bucketstream-proof-$$"
export AWS_ACCESS_KEY_ID=bucketstream-proof
export AWS_SECRET_ACCESS_KEY=bucketstream-proof-local-secret
export AWS_DEFAULT_REGION=us-east-1 AWS_EC2_METADATA_DISABLED=true
unset AWS_SESSION_TOKEN AWS_PROFILE BUCKETSTREAM_S3_URL_STYLE BUCKETSTREAM_TRUST_PROXY_HEADERS BUCKETSTREAM_CLIENT_IP_HEADER
unset BUCKETSTREAM_AUTO_SETUP BUCKETSTREAM_BOOTSTRAP_SITES_JSON BUCKETSTREAM_BOOTSTRAP_SITES_FILE
unset BUCKETSTREAM_SITE_ADMIN BUCKETSTREAM_SHUTDOWN_SECONDS BUCKETSTREAM_DASHBOARD_DIR
unset BUCKETSTREAM_DUCKLAKE_CHECKPOINTS BUCKETSTREAM_TRUSTED_PROXIES BUCKETSTREAM_IGNORE_IPS
unset BUCKETSTREAM_METRICS_ENABLED BUCKETSTREAM_RETENTION_DAYS BUCKETSTREAM_HISTORY_RETENTION_DAYS
export RUSTFS_PORT="${RUSTFS_PORT:-19000}"
export BUCKETSTREAM_S3_ENDPOINT="http://127.0.0.1:$RUSTFS_PORT"
export BUCKETSTREAM_S3_URI=s3://bucketstream/proof/
export BUCKETSTREAM_SITES_S3_URI=s3://bucketstream/config/sites.json
export BUCKETSTREAM_REPORT_AUTH=off
export BUCKETSTREAM_DATA_DIR="$scratch/data"
export BUCKETSTREAM_BIND="127.0.0.1:${BUCKETSTREAM_PROOF_PORT:-18080}"
export BUCKETSTREAM_DASHBOARD_BIND="127.0.0.1:$(( ${BUCKETSTREAM_PROOF_PORT:-18080} + 1 ))"
base="http://$BUCKETSTREAM_BIND"
dashboard="http://127.0.0.1:$(( ${BUCKETSTREAM_PROOF_PORT:-18080} + 1 ))"
race_bind="127.0.0.1:$(( ${BUCKETSTREAM_PROOF_PORT:-18080} + 2 ))"
race_dashboard_bind="127.0.0.1:$(( ${BUCKETSTREAM_PROOF_PORT:-18080} + 3 ))"
site_api="$dashboard/api/v1/sites/example-site/realtime"
IFS='|' read -r report_from report_to <<<"$(sqlite3 :memory: "SELECT date('now','-1 day'), date('now','+2 days')")"
stats_api="$dashboard/api/v1/sites/example-site/stats?from=$report_from&to=$report_to"
event_id="bf385a62-dd74-4674-9dfa-5d053fc38b75"
pid=""
race_pid=""
rustfs_paused=false

compose() { docker compose --project-name "$project" "$@"; }
s3() { AWS_PAGER='' aws --output json --endpoint-url "$BUCKETSTREAM_S3_ENDPOINT" s3api "$@"; }
cleanup() {
  local status=$?
  if "$rustfs_paused"; then compose unpause rustfs >/dev/null 2>&1 || true; fi
  if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  if [[ -n "$race_pid" ]]; then kill "$race_pid" 2>/dev/null || true; wait "$race_pid" 2>/dev/null || true; fi
  if [[ "$status" != 0 ]]; then
    cat "$scratch/server.log" >&2 2>/dev/null || true
    cat "$scratch/startup.log" >&2 2>/dev/null || true
    compose logs --tail 20 rustfs >&2 || true
    echo "Proof files preserved at $scratch" >&2
  else
    rm -rf "$scratch"
  fi
  compose down --volumes >/dev/null 2>&1 || true
  return "$status"
}
trap cleanup EXIT

wait_for() {
  for ((i=0; i<90; i++)); do
    if "$@"; then return 0; fi
    sleep 1
  done
  echo "timed out waiting for $*" >&2
  return 1
}
start() {
  BUCKETSTREAM_FLUSH_SECONDS="$1" BUCKETSTREAM_COMPACT_SECONDS="${2:-0}" \
    "$binary" >>"$scratch/server.log" 2>&1 &
  pid=$!
  wait_for curl --silent --fail "$base/healthz"
  wait_for curl --silent --fail --output /dev/null "$dashboard/api/v1/sites"
  kill -0 "$pid"
}
crash() {
  kill -KILL "$pid"
  wait "$pid" 2>/dev/null || true
  pid=""
}
track() {
  curl --silent --show-error --fail -H 'Content-Type: text/plain' --data-binary "$1" "$base/api/event"
}
realtime() {
  curl --silent --show-error --fail "${1:-$site_api}"
}
stats() {
  curl --silent --show-error --fail -D "$scratch/stats.headers" "$stats_api${1:-}"
}
cache_status() {
  tr -d '\r' <"$scratch/stats.headers" | grep -ix "x-bucketstream-${2:-archive}-cache: $1" >/dev/null
}
one_pageview() {
  jq -e '.events == 1 and .pageviews == 1 and
    ([.series[].events] | add) == 1 and ([.series[].pageviews] | add) == 1' >/dev/null
}
sample='{"event_id":"'"$event_id"'","domain":"example.com","name":"pageview","url":"https://example.com/pricing?private=drop-me"}'

compose up -d rustfs
wait_for curl --silent --fail --output /dev/null "$BUCKETSTREAM_S3_ENDPOINT/health"
s3 create-bucket --bucket bucketstream >/dev/null

expect_start_failure() {
  local message="$1"
  shift
  env "$@" "$binary" >"$scratch/startup.log" 2>&1 &
  pid=$!
  wait_for process_exited "$pid"
  if wait "$pid"; then
    echo "server unexpectedly started: $message" >&2
    exit 1
  fi
  pid=""
  grep -Fq "$message" "$scratch/startup.log"
}

process_exited() { ! kill -0 "$1" 2>/dev/null; }

expect_start_failure 'set BUCKETSTREAM_REPORT_AUTH=off' BUCKETSTREAM_REPORT_AUTH=
expect_start_failure 'BUCKETSTREAM_DASHBOARD_BIND must be a socket address' BUCKETSTREAM_DASHBOARD_BIND=invalid
expect_start_failure 'S3 site manifest is missing'
expect_start_failure 'invalid bootstrap sites' \
  BUCKETSTREAM_AUTO_SETUP=true BUCKETSTREAM_BOOTSTRAP_SITES_JSON='{'
expect_start_failure 'read the S3 site manifest' AWS_ACCESS_KEY_ID=bucketstream-wrong \
  BUCKETSTREAM_AUTO_SETUP=true BUCKETSTREAM_BOOTSTRAP_SITES_JSON="$(cat sites.example.json)"
printf '[{"id":"one","host":"example.com"},{"id":"two","host":"www.example.com"}]\n' >"$scratch/invalid.json"
s3 put-object --bucket bucketstream --key config/invalid.json --body "$scratch/invalid.json" >/dev/null
expect_start_failure 'host example.com is configured more than once' \
  BUCKETSTREAM_SITES_S3_URI=s3://bucketstream/config/invalid.json \
  BUCKETSTREAM_AUTO_SETUP=true BUCKETSTREAM_BOOTSTRAP_SITES_JSON="$(cat sites.example.json)"

export BUCKETSTREAM_AUTO_SETUP=true
BUCKETSTREAM_BOOTSTRAP_SITES_JSON="$(cat sites.example.json)"
export BUCKETSTREAM_BOOTSTRAP_SITES_JSON
jq -c '.[0] = "race-winner.example"' sites.example.json >"$scratch/race-sites.json"
# Race only the site registry. Checkpoints require a single writer per archive.
BUCKETSTREAM_S3_URI=s3://bucketstream/racer/ \
  BUCKETSTREAM_BIND="$race_bind" BUCKETSTREAM_DASHBOARD_BIND="$race_dashboard_bind" \
  BUCKETSTREAM_DATA_DIR="$scratch/racer" BUCKETSTREAM_FLUSH_SECONDS=3600 \
  BUCKETSTREAM_BOOTSTRAP_SITES_FILE="$scratch/race-sites.json" \
  "$binary" >"$scratch/startup.log" 2>&1 &
race_pid=$!
start 3600
wait_for curl --silent --fail "http://$race_bind/healthz"
wait_for curl --silent --fail --output /dev/null "http://$race_dashboard_bind/api/v1/sites"
s3 get-object --bucket bucketstream --key config/sites.json "$scratch/sites.json" >/dev/null
jq -e 'all(.[]; .host == .id)' "$scratch/sites.json" >/dev/null
for origin in "$dashboard" "http://$race_dashboard_bind"; do
  curl -fsS -D "$scratch/sites.headers" "$origin/api/v1/sites" >"$scratch/discovered.json"
  grep -iq '^cache-control: private, no-store' "$scratch/sites.headers"
  diff -u <(jq -S . "$scratch/sites.json") <(jq -S . "$scratch/discovered.json")
done
conditional_status="$(curl -sS -o "$scratch/conditional.log" -w '%{http_code}' \
  --aws-sigv4 'aws:amz:us-east-1:s3' --user "$AWS_ACCESS_KEY_ID:$AWS_SECRET_ACCESS_KEY" \
  -H 'If-None-Match: *' --upload-file "$scratch/invalid.json" \
  "$BUCKETSTREAM_S3_ENDPOINT/bucketstream/config/sites.json")"
if [[ "$conditional_status" != 412 ]]; then
  echo "Expected RustFS to reject a conditional overwrite with HTTP 412, got $conditional_status" >&2
  cat "$scratch/conditional.log" >&2
  exit 1
fi
kill "$race_pid"
wait "$race_pid" || true
race_pid=""
unset BUCKETSTREAM_AUTO_SETUP BUCKETSTREAM_BOOTSTRAP_SITES_JSON

# Keep the rest of the recovery proof independent of which initializer won.
crash
jq -n '[{id:"example-site",host:"example.com"},{id:"second-site",host:"example.net"},{id:"another-site",host:"another-site.example"}]' >"$scratch/existing-sites.json"
s3 put-object --bucket bucketstream --key config/sites.json --body "$scratch/existing-sites.json" >/dev/null
start 3600
curl -fsS "$dashboard/api/v1/sites" | jq -e 'map(.id) == ["example-site", "second-site", "another-site"]'
for path in / /api/v1/sites /api/v1/sites/example-site/stats /api/admin/sites; do
  test "$(curl -sS -o /dev/null -w '%{http_code}' "$base$path")" = 404
done
test "$(curl -sS -o /dev/null -w '%{http_code}' "$dashboard/tracker.js")" = 404
test "$(curl -sS -o /dev/null -w '%{http_code}' -X POST "$dashboard/api/event")" = 404
test "$(curl -sS -o /dev/null -w '%{http_code}' "$dashboard/api/admin/sites")" = 404
if [[ -f web/dist/index.html ]]; then
  curl -fsS "$dashboard/" >"$scratch/dashboard.html"
  diff -u web/dist/index.html "$scratch/dashboard.html"
fi
echo "Verified conditional bootstrap, site discovery, and restart without bootstrap inputs."

test "$(curl -sS -o /dev/null -w '%{http_code}' -H 'Origin: https://example.net' \
  -H 'Content-Type: text/plain' --data-binary "$sample" "$base/api/event")" = 403
curl -fsS -D "$scratch/collector.headers" -H 'Origin: https://www.example.com' \
  -H 'Content-Type: text/plain' --data-binary "$sample" "$base/api/event" \
  | jq -e --arg id "$event_id" '.event_id == $id and .duplicate == false' >/dev/null
grep -Eq '^HTTP/[^ ]+ 202 ' "$scratch/collector.headers"
tr -d '\r' <"$scratch/collector.headers" | grep -ix 'access-control-allow-origin: https://www.example.com'
realtime | jq -e '.events == 1 and .pageviews == 1 and
  .hosts == [{"host":"example.com","events":1,"pageviews":1}]'
s3 list-objects-v2 --bucket bucketstream --prefix proof/ | jq -e '
  any(.Contents[]?; (.Key | startswith("proof/_bucketstream/ingest-v1/")) and .Size > 0) and
  all(.Contents[]?; .Key | endswith(".parquet") | not)'
s3 get-object --bucket bucketstream --key proof/_bucketstream/catalog-v1/latest.json \
  "$scratch/before-flush.json" >/dev/null
jq -e '.watermark == 0' "$scratch/before-flush.json"
test "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" 'PRAGMA journal_mode')" = wal
sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" ".backup '$scratch/before-flush.sqlite'"
stats | one_pageview
cache_status MISS
echo "Verified HTTP 202 with an S3 ingest journal, an empty catalog checkpoint and no Parquet files."

# Lose the entire local spool and catalog before the first scheduled flush.
# Check both reports before retrying so a new submission cannot mask data loss.
crash
mv "$BUCKETSTREAM_DATA_DIR" "$scratch/pre-archive-volume"
start 3600
realtime | jq -e '.events == 1 and .pageviews == 1'
stats | one_pageview
track "$sample" | jq -e --arg id "$event_id" '.event_id == $id and .duplicate == true'
echo "Verified recovery from S3 alone after SIGKILL and disk loss before archival."

crash
start 3
realtime "$site_api?host=example.com" | jq -e '.events == 1 and .pageviews == 1'
track "$sample" | jq -e '.duplicate == true'
echo "Verified one live event after an ungraceful restart and client retry."

parquet_visible() {
  s3 list-objects-v2 --bucket bucketstream --prefix proof/ >"$scratch/objects.json" &&
    jq -e 'any(.Contents[]?; .Key | endswith(".parquet"))' "$scratch/objects.json" >/dev/null
}
pending_reclaimed() {
  [[ "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" 'SELECT count(*) FROM pending')" == 0 ]]
}
history_stable_until_reclaimed() {
  stats '&refresh=true' | one_pageview || exit 1
  pending_reclaimed
}
wait_for history_stable_until_reclaimed
wait_for parquet_visible
wait_for pending_reclaimed
realtime | jq -e '.events == 1 and .pageviews == 1'

crash
# A pre-journal release has an existing DuckLake catalog and a matching S3
# backup. The first upgraded start should derive the same lineage.
mv "$BUCKETSTREAM_DATA_DIR/catalog-checkpoint.json" "$scratch/pre-upgrade-lineage.json"
# Simulate a crash after DuckLake's commit but before SQLite reclaimed the batch.
sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" ".restore '$scratch/before-flush.sqlite'"
test "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" 'SELECT count(*) FROM pending')" = 1
start 3600
diff -u "$scratch/pre-upgrade-lineage.json" "$BUCKETSTREAM_DATA_DIR/catalog-checkpoint.json"
stats '&refresh=true' | one_pageview
test "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" 'SELECT count(*) FROM pending')" = 1
echo "Verified historical stats count one row while the same event exists in both stores."
crash
start 3
realtime "$site_api?host=example.com" | jq -e '.events == 1 and .pageviews == 1'
realtime "$dashboard/api/v1/sites/second-site/realtime" | jq -e '.events == 0 and .pageviews == 0'
test "$(curl -s -o /dev/null -w '%{http_code}' "$dashboard/api/v1/sites/unknown/realtime")" = 404
realtime "$dashboard/api/v1/sites/another-site/realtime" | jq -e '.site == "another-site" and .events == 0'
wait_for pending_reclaimed
parquet_visible

# Read the actual RustFS object through DuckDB, independent of the live counter.
key="$(jq -er '[.Contents[] | .Key | select(contains("/events/") and endswith(".parquet"))] | if length == 1 then .[0] else error("expected exactly one events Parquet object") end' "$scratch/objects.json")"
s3 get-object --bucket bucketstream --key "$key" "$scratch/events.parquet" >/dev/null
duckdb -csv -c "SELECT count(*) AS total, count_if(event_id = '$event_id'::UUID AND site = 'example-site' AND host = 'example.com' AND path = '/pricing') AS matching FROM read_parquet('$scratch/events.parquet');" |
  tr -d '\r' | diff -u <(printf 'total,matching\n1,1\n') -
echo "Verified exactly one Parquet row on RustFS and one realtime count after archive replay."

crash
start 3600
stats | one_pageview
cache_status MISS
cache_status MISS report
stats | one_pageview
cache_status HIT report
cache_status MISS
track '{"domain":"example.com","name":"signup","url":"https://example.com/signup"}' >/dev/null
track '{"domain":"another-site.example","name":"pageview","url":"https://another-site.example/"}' >/dev/null
# An explicit host uses a fresh report key and the same archived rows.
stats '&host=example.com' | jq -e '.events == 2 and .pageviews == 1 and
  .hosts == [{"host":"example.com","events":2,"pageviews":1}] and
  ([.series[].events] | add) == 2'
cache_status MISS report
cache_status HIT
stats '&refresh=true' | jq -e '.events == 2 and .pageviews == 1'
cache_status REFRESH
stats '&refresh=true' | jq -e '.events == 2 and .pageviews == 1'
cache_status HIT report
stats '&host=example.com&interval=hour' | jq -e '.events == 2 and .pageviews == 1 and
  (.series | length) == 72 and ([.series[].events] | add) == 2'
test "$(curl -s -o /dev/null -w '%{http_code}' "$stats_api&host=another-site.example")" = 404
test "$(curl -s -o /dev/null -w '%{http_code}' "$stats_api&interval=minute")" = 400
echo "Verified archived and pending totals, live tail after report refresh, hard refresh, time buckets and host isolation."

crash
start 1 1
counts_unchanged_through_compaction() {
  stats '&refresh=true' | jq -e '.events == 2 and .pageviews == 1' >/dev/null || exit 1
  grep -q 'compacted 2 events files into 1' "$scratch/server.log"
}
wait_for counts_unchanged_through_compaction
wait_for pending_reclaimed
stats '&refresh=true' | jq -e '.events == 2 and .pageviews == 1 and
  ([.series[].events] | add) == 2'
echo "Verified site totals while and after scheduled Parquet compaction."

# Keep an entry page in Parquet and the same session's exit in SQLite.
session="1e275904-a068-4dd0-8559-68e5ecdf43dd"
visitor="0178de97-27df-42d1-b5ab-849cafc90492"
session_page() {
  local path="$1"
  curl -fsS "$base/api/event" -H 'Content-Type: application/json' \
    -A 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36 Vivaldi/7.5.0.0' \
    --data-binary "$(jq -nc --arg path "$path" --arg session "$session" --arg visitor "$visitor" '{
      domain: "example.com", name: "pageview", url: ("https://example.com" + $path),
      session_id: $session, visitor_id: $visitor, referrer: "https://www.google.co.uk/search?q=ignore",
      location: {country: "de", region: "Berlin", city: "Berlin"}
    }')" >/dev/null
}
breakdown_api="$dashboard/api/v1/sites/example-site/breakdowns?from=$report_from&to=$report_to&host=example.com"
session_page "/session-entry"
wait_for pending_reclaimed
crash
start 3600
session_page "/session-exit"
test "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" 'SELECT count(*) FROM pending')" = 1
test "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" "SELECT count(*) FROM pending
    WHERE details LIKE '%Mozilla/%' OR details LIKE '%google.co.uk/search%' OR details LIKE '%q=ignore%'")" = 0
curl -fsS "$breakdown_api" | jq -e '
  .sections as $r |
  any($r.pages[]; .label == "/pricing" and .count == 1) and
  any($r.entry_pages[]; .label == "/session-entry" and .count == 1) and
  any($r.exit_pages[]; .label == "/session-exit" and .count == 1) and
  any($r.channels[]; .label == "Organic search" and .count == 2 and .visitors == 1) and
  any($r.sources[]; .label == "Google" and .count == 2) and
  any($r.countries[]; .label == "DE" and .count == 2) and
  any($r.regions[]; .label == "Berlin" and .country == "DE") and
  any($r.cities[]; .label == "Berlin" and .country == "DE") and
  any($r.browsers[]; .label == "Vivaldi" and .count == 2) and
  any($r.operating_systems[]; .label == "Windows" and .count == 2) and
  any($r.devices[]; .label == "Desktop" and .count == 2)'
track '{"domain":"example.com","name":"pageview","url":"https://example.com/campaign?utm_source=newsletter&utm_medium=email&utm_campaign=launch&utm_content=button&utm_term=beta","referrer":"https://www.google.co.uk/"}' >/dev/null
curl -fsS "$breakdown_api&refresh=true" | jq -e '
  .sections as $r |
  any($r.channels[]; .label == "Email" and .count == 1) and
  any($r.sources[]; .label == "newsletter" and .count == 1) and
  any($r.campaigns[]; .label == "launch") and
  any($r.campaign_sources[]; .label == "newsletter") and
  any($r.campaign_media[]; .label == "email") and
  any($r.campaign_content[]; .label == "button") and
  any($r.campaign_terms[]; .label == "beta")'
echo "Verified acquisition, geography, clients and session entry/exit across Parquet and SQLite."

crash
export BUCKETSTREAM_SITE_ADMIN=true
start 3600
admin_api="$dashboard/api/admin/sites"
create_site() {
  curl -sS -w '%{http_code}' -o "$scratch/create.json" "$admin_api" \
    -H 'Content-Type: application/json' -H 'X-Bucketstream-Admin: 1' -d "$1"
}
new_site='{"host":"new.example"}'
test "$(curl -sS -o /dev/null -w '%{http_code}' "$base/readyz")" = 204
test "$(curl -sS -o /dev/null -w '%{http_code}' "$admin_api")" = 204
test "$(curl -sS -o /dev/null -w '%{http_code}' "$base/api/admin/sites" \
  -H 'Content-Type: application/json' -H 'X-Bucketstream-Admin: 1' -d "$new_site")" = 404
test "$(curl -sS -o /dev/null -w '%{http_code}' "$admin_api" \
  -H 'Content-Type: application/json' -d "$new_site")" = 403
test "$(create_site '{"host":"EXAMPLE.COM"}')" = 200
jq -e '.id == "example-site" and .host == "example.com"' "$scratch/create.json"
test "$(create_site "$new_site")" = 201
test "$(create_site "$new_site")" = 200
test "$(create_site '{"host":"example-site"}')" = 409
curl -fsS "$dashboard/api/v1/sites" | jq -e '.[-1] == {id:"new.example",host:"new.example"}'
sample_new='{"event_id":"b36298d5-e31a-40bb-a30a-66cafd4b8c07","domain":"new.example","name":"pageview","url":"https://www.new.example/first"}'
track "$sample_new" | jq -e '.duplicate == false'
echo "Verified site creation on the private listener and immediate ingest for the new host."

pending_count() {
  sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" 'SELECT count(*) FROM pending'
}
shutdown_and_wait() {
  kill -TERM "$pid"
  wait_for process_exited "$pid"
  local result=0
  wait "$pid" || result=$?
  pid=""
  return "$result"
}

test "$(pending_count)" -gt 0
shutdown_and_wait
test "$(pending_count)" = 0
grep -Fq 'shutdown archive flush completed' "$scratch/server.log"
export BUCKETSTREAM_SHUTDOWN_SECONDS=5
start 3600
new_stats="$dashboard/api/v1/sites/new.example/stats?from=$report_from&to=$report_to"
curl -fsS "$new_stats" | one_pageview
track "$sample_new" | jq -e '.duplicate == true'
echo "Verified SIGTERM archives pending rows before exit and retains site configuration across process replacement."

sample_recovery='{"event_id":"357aa53e-e1bc-4c98-84d3-8a7209fed884","domain":"new.example","name":"pageview","url":"https://new.example/recovery"}'
track "$sample_recovery" | jq -e '.duplicate == false'
outage_id="d940178f-ab3a-4490-b518-e379a95b4777"
sample_outage='{"event_id":"'"$outage_id"'","domain":"example.net","name":"pageview","url":"https://example.net/outage"}'
outage_stats="$dashboard/api/v1/sites/second-site/stats?from=$report_from&to=$report_to"
compose pause rustfs >/dev/null
rustfs_paused=true
# A running collector must not acknowledge a new event while S3 is unavailable.
# The failed request may already have committed to SQLite. Retry the same ID.
test "$(curl -sS --max-time 30 -o "$scratch/outage.json" -w '%{http_code}' "$base/api/event" \
  -H 'Content-Type: application/json' -d "$sample_outage")" = 503
kill -TERM "$pid"
draining() {
  [[ "$(curl -s --max-time 1 -o /dev/null -w '%{http_code}' "$base/readyz")" == 503 ]]
}
wait_for draining
test "$(curl -sS --max-time 1 -o /dev/null -w '%{http_code}' "$base/api/event" \
  -H 'Content-Type: application/json' -d "$sample_recovery")" = 503
wait_for process_exited "$pid"
if wait "$pid"; then
  echo "shutdown unexpectedly succeeded while S3 was unavailable" >&2
  exit 1
fi
pid=""
test "$(sqlite3 "$BUCKETSTREAM_DATA_DIR/spool.sqlite" "SELECT count(*) FROM pending WHERE site='new.example' AND path='/recovery'")" = 1
grep -Eq 'shutdown archive flush (failed|timed out)' "$scratch/server.log"
compose unpause rustfs >/dev/null
rustfs_paused=false
export BUCKETSTREAM_SHUTDOWN_SECONDS=20
start 3600
wait_for curl --silent --fail --output /dev/null "$base/readyz"
track "$sample_recovery" | jq -e '.duplicate == true'
track "$sample_outage" | jq -e --arg id "$outage_id" '.event_id == $id'
track "$sample_outage" | jq -e --arg id "$outage_id" '.event_id == $id and .duplicate == true'
curl -fsS "$outage_stats" | one_pageview
shutdown_and_wait
test "$(pending_count)" = 0
start 3600
curl -fsS "$new_stats" | jq -e '.events == 2 and .pageviews == 2'
shutdown_and_wait
echo "Verified HTTP 503 during an S3 outage, shutdown rejection and exactly-once recovery with stable event IDs."

# Rebuild on a fresh disk, then reject an old volume after the replacement
# publishes a new head. Both starts use the default checkpoint settings.
mv "$BUCKETSTREAM_DATA_DIR" "$scratch/old-volume"
start 3600
curl -fsS "$outage_stats" | one_pageview
track "$sample_outage" | jq -e '.duplicate == true'
curl -fsS "$new_stats" | jq -e '.events == 2 and .pageviews == 2'
realtime "$dashboard/api/v1/sites/new.example/realtime" | jq -e '.events == 2 and .pageviews == 2'
track "$sample_recovery" | jq -e '.duplicate == true'
track '{"domain":"new.example","name":"pageview","url":"https://new.example/restored"}' | jq -e '.duplicate == false'
shutdown_and_wait
expect_start_failure 'S3 checkpoint diverged' BUCKETSTREAM_DATA_DIR="$scratch/old-volume"
start 3600
curl -fsS "$new_stats" | jq -e '.events == 3 and .pageviews == 3'
shutdown_and_wait
echo "Verified fresh-disk recovery, retry identity, and refusal to reuse a superseded volume."

# Simulate a pre-journal version on a volume whose catalog matches S3.
journal="$BUCKETSTREAM_DATA_DIR/catalog-checkpoint.json"
mv "$journal" "$scratch/published-journal.json"
start 3600
cmp "$journal" "$scratch/published-journal.json"
shutdown_and_wait
echo "Verified legacy catalog adoption preserves the published checkpoint."
