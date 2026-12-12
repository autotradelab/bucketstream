# Tracking and reports

## Install the browser tracker

Register your site's hostname in the site manifest or use **Add site** if you enabled site administration. Load the script from your collector and set `data-domain` to a hostname registered to the site.

```html
<script defer referrerpolicy="no-referrer" src="https://collect.example.com/tracker.js" data-domain="example.com"></script>
```

The tracker records pageviews on initial load, client-side path changes, and back/forward cache restores. Call `window.bucketstream.track("signup")` after the script loads to record a custom event. The script posts to its own origin's `/api/event` by default. Set `data-endpoint` to override it. Relative overrides resolve against the script URL.

The tracker captures each route immediately and normally waits for the collector's response before sending the next event from that page. It allows up to 64 outstanding events, skips queued events older than 10 seconds, and times out each request after 5 seconds.

The `track()` promise resolves to the final response, or to `undefined` on overflow, expiry before sending, or network failure. When the page leaves (`pagehide`), queued requests start immediately with `keepalive`. Delivery and ordering during page exit are best effort.

### Set up a custom event goal

Open the site report and choose **Settings → Custom events**. Select a recently observed name or enter a new one, then choose **Add goal**. Copy its tracking call into the code that handles the successful action. For example, call `window.bucketstream.track("signup")` when registration succeeds.

The **Event goals** section counts matching occurrences in the report’s date range and domain filter, including events collected before you saved the goal. Removing a goal keeps its event history. Editing goals requires site administration. Script installation is under **Settings → Installation** and opens automatically after adding a site.

### Build a session funnel

In **Settings → Funnels**, choose **Add funnel**, name it, and enter two to eight steps. For example, choose **Page** `/pricing`, then **Custom event** `signup`. Add further steps or move them up and down before saving. Site administration enables creating, editing, and removing definitions.

The site report shows how many sessions reached each step. Drop-off at a step is the number and percentage of sessions that reached the preceding step and did not reach this one. Overall completion uses the first step as its denominator. Each session counts once per step. An event can advance one step, and unrelated activity between steps is allowed.

Page steps match exact, case-sensitive pageview paths. Bucketstream applies the collector’s URL normalization before matching. For example, `/café` matches `/caf%C3%A9`. Saved paths must fit the 2,048-byte limit after encoding. Event steps match exact custom event names. All matching steps must occur in collector order within the selected period and the same hostname and session ID. Events without a session ID are excluded. Existing raw history can be analyzed immediately. If the range includes rolled-up activity, select a more recent range to see a complete funnel.

Funnel reports evaluate up to 250,000 matching session-linked events and four million event-by-funnel comparisons per request. Above either limit the report asks for a shorter period or a single domain. Other breakdowns remain available. API clients that only need rankings can use `include_funnels=false` on the breakdowns request.

## API

| Listener | Route | Purpose |
| --- | --- | --- |
| Collector | `GET /tracker.js` | Standalone browser tracker. |
| Collector | `POST /api/event` | Record a pageview or custom event. |
| Collector | `GET /healthz`, `GET /readyz` | Check HTTP liveness and whether the spool writer is healthy with room for pending events. After a write failure the writer probes SQLite before restoring readiness. |
| Dashboard | `GET /api/v1/sites` | List configured sites and hostnames in manifest order. |
| Dashboard | `GET /api/v1/tracking-setup` | Public collector URL for the installation snippet, if configured. |
| Dashboard | `GET /api/v1/overview` | Return site identities and traffic reports together for all websites. |
| Dashboard | `GET /api/v1/sites/{site}/realtime` | Last five minutes of event and pageview counts. |
| Dashboard | `GET /api/v1/sites/{site}/dashboard` | Stats and breakdowns from the same reporting snapshot. |
| Dashboard | `GET /api/v1/sites/{site}/stats` | Totals, time series, per-host counts, and visit metrics. |
| Dashboard | `GET /api/v1/sites/{site}/breakdowns` | Rankings by acquisition, page, geography, technology, and custom event. |
| Dashboard | `GET /api/admin/sites` | Check whether site creation is enabled and available. |
| Dashboard | `POST /api/admin/sites` | Create a site. Requires site administration, JSON such as `{"host":"app.example.com"}`, and `X-Bucketstream-Admin: 1`. |
| Dashboard | `PUT /api/admin/sites/{site}/goals` | Add or remove one goal with JSON such as `{"name":"signup","enabled":true}`. Requires site administration and `X-Bucketstream-Admin: 1`. |
| Dashboard | `PUT /api/admin/sites/{site}/funnels` | Save a named sequence with `name` and `steps`, e.g. `[{"kind":"page","value":"/pricing"},{"kind":"event","value":"signup"}]`. Send the original steps in `previous` when editing or removing. Set `steps` to `null` to remove. Requires site administration and `X-Bucketstream-Admin: 1`. |

Site administration admits eight concurrent write requests across the server, including requests waiting to update the manifest. Excess writes receive HTTP 503 with `Retry-After`. Admitted writes have a 30-second request deadline. The admin header is a request marker. Enforce administrator access at the gateway for `/api/admin/*` when report viewers have different privileges.

### API errors

JSON errors include a stable `code` and an `error` message for display. For example, a full report queue returns HTTP 503 with `{"code":"REPORT_CAPACITY_REACHED","error":"historical query capacity reached"}`. Respect `Retry-After` on 429 and 503 responses. Clients should still handle non-JSON responses from gateways and unrecognized routes.

| Code | HTTP status | Meaning |
| --- | --- | --- |
| `INVALID_QUERY`, `INVALID_RANGE` | 400 | Correct the query parameters or reporting window. |
| `UNKNOWN_SITE` | 404 | The site is missing or the hostname is outside the site. |
| `REFRESH_LIMITED` | 429 | The report refresh limit was reached. |
| `REPORT_CAPACITY_REACHED` | 503 | The server cannot admit another report right now. |
| `STATS_UNAVAILABLE`, `DASHBOARD_UNAVAILABLE`, `BREAKDOWNS_UNAVAILABLE`, `OVERVIEW_UNAVAILABLE`, `REALTIME_UNAVAILABLE` | 503 | The requested report could not be calculated. |
| `DUPLICATE_EVENT_CONFLICT`, `SETTINGS_CONFLICT` | 409 | An event ID was reused for different data or a site update conflicted. |

### Send events

Send `domain`, `name`, and `url` in a JSON body. Use `application/json` or `text/plain`. Bucketstream stores the page path and extracts campaign fields separately. Use `pageview` as the event name for pageview reporting.

Provide an `event_id` UUID and reuse it on retry. The retry window is 15 minutes from acceptance. Pending events keep their IDs until the archive write is durable. A duplicate returns `202` with `"duplicate": true`. Reusing the same ID within a site for a different host, name, or path returns `409`. Bucketstream generates an ID when you omit it.

The collector acknowledges a new event after the local SQLite commit. S3 archival runs in the background. A full queue or unavailable spool returns a retryable `503`. A timeout or `503` can occur after SQLite recorded the event. Retry with the original ID, hostname, name and path to avoid counting the event twice.

The collector allows browser requests from HTTP(S) origins whose hostname is registered for the event's site. The bare hostname and its `www` alias share the same site. The collector echoes the allowed origin, sends `Vary: Origin`, and accepts credential-free `POST` requests and preflights. Keep the incoming `Origin` header intact at your proxy. Server-to-server clients may omit it. Dashboard APIs are same-origin.

Collector rate limiting is off by default. For example, set `BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND=100` to allow a sustained 100 requests/sec per client IP with the default burst of 200. Each IP shares one quota across all tracking domains and collector hostnames served by the process. When enabled, the collector applies it before decoding the body, so malformed requests and retries can consume capacity. Preflights and tracker downloads are outside the quota. Excess requests return HTTP 429 with `Retry-After` in seconds. The limiter resets on process restart. [Collector limit configuration](configuration.md#rust-server)

For a trusted proxy, the limiter uses the configured client IP header. If the header is missing or invalid, the limiter uses the socket peer IP. Requests through an unconfigured proxy also share its socket IP. [Proxy settings](configuration.md#trusted-proxies-and-client-ip)

Set `BUCKETSTREAM_IGNORE_IPS` to exclude resolved client IPs or CIDR ranges. The collector responds with HTTP 204 and skips the event without consuming the IP's quota.

API clients can also supply `referrer`, an unsigned 64-bit JSON integer in `session_id`, a UUID in `visitor_id`, `campaign` fields `source`, `medium`, `name`, `content`, and `term`, and `location` fields `country`, `region`, and `city`. An empty referrer marks a direct visit. The five standard `utm_*` URL parameters fill missing campaign fields.

### Read reports

The site report routes accept an optional `host` filter. The all-sites overview always includes all configured hosts. Historical reports require `from` (inclusive) and `to` (exclusive), as UTC dates or whole-second RFC 3339 timestamps. The default `interval=day` supports up to 366 days. Use `interval=hour` for up to 31 days. Reports use server receipt time and the time series includes empty buckets.

```sh
from="$(date -u +%F)"
to="$(date -u -v+1d +%F 2>/dev/null || date -u -d tomorrow +%F)"
curl -fsS "http://127.0.0.1:8081/api/v1/sites/example.com/stats?from=$from&to=$to&interval=hour&host=example.com"
```

See the [response schemas](reports.schema.json) for `Stats`, `Report` (breakdowns), `Dashboard`, `Overview`, `Realtime` and `Site`. The `approximate_visitors` flag indicates when the stats visitor count is an estimate.

The website dashboard fetches stats and breakdowns together from `/api/v1/sites/{site}/dashboard` so that they share a snapshot. The web app starts with `measure=count` and requests `measure=visitors` when you select tracked visitors. Both modes include the same headline metrics and configured funnels. The dashboard API caches each measure separately and defaults to `visitors` when omitted.

For scoped reads of the breakdowns API, use `section=pages`, `section=visible` (channels, countries, browsers, campaigns and events), or an individual breakdown dimension. Use `measure=count` for totals from hourly summaries, retained daily history and uncovered events. These rows have `visitors: null`. Use `measure=visitors` to also compute visitor rankings across the selected range. The default combined API response includes visitor rankings. Custom events count occurrences, and entry and exit pages count sessions. These three sections always return `visitors: null`. Scoped reads omit funnels unless explicitly requested.

Stats and breakdowns consider cached responses fresh for 30 seconds per dashboard process. For the next 30 seconds, reads return the last result with a `STALE` header while one refresh tries to run in the background. After 60 seconds, readers wait for a fresh result. If a rollup makes the range invalid, the failed refresh clears the cached result immediately. Background refreshes use free query slots and retry on demand after a short cooldown. Matching requests share one computation, including its pending events. Within a site, omitting `host`, specifying its canonical hostname, and specifying its valid `www` alias share the same report cache entry and refresh limit. The cache holds up to 64 reports of up to 1 MiB each. Use `refresh=true` to request a fresh computation once per report per 30 seconds. Repeated refreshes reuse the current result. If no reusable result is available during cooldown, the server returns HTTP 429 with `Retry-After`. The process also limits distinct forced refreshes to 64 per 30 seconds. Check `X-Bucketstream-Report-Cache` for `HIT`, `MISS`, `SHARED`, or `STALE`. For stats, `X-Bucketstream-Archive-Cache` describes the archived event and pageview counts used to build the response. By default DuckDB computes exact visitor and session metrics across the archive and pending events. Breakdowns return ranked rows in `sections`. Entry and exit pages use the first and last pageview per hostname and session in the selected range.

Visitors and visits count distinct stored visitor and session IDs per hostname. With default tracking, the same browser can contribute again on another host or UTC day. Views per visit divides session-linked pageviews (`session_pageviews` in the stats response) by visits. The overview combines these numerators across sites and shows unavailable metrics when any contributing site lacks coverage. A bounce is a session with one pageview and zero custom events. Visit duration uses the time between the first and last event in the selected range. Ratios and duration are null when there are zero visits.

The breakdown response includes `visitor_count_accuracy`. With up to 250,000 pageviews in the selected site, hosts, and time range, it is `exact`. Above that threshold it is `estimated`: DuckDB estimates distinct hostname and visitor-ID pairs per label and caps the result at that label’s pageviews. When retained history lacks visitor identities, the field is `unavailable` and per-label visitors are null. The dashboard shows the accuracy alongside the visitor selector. This switch applies only to breakdown visitors. Stats and pageview counts retain their existing accuracy.

Set `BUCKETSTREAM_APPROXIMATE_VISITORS=true` to estimate unique visitors in stats. The response sets `approximate_visitors` when estimates are used. Hourly HyperLogLog registers merge with the partial hours and pending identities. Ranges containing retained daily counts use the existing retention rules. This setting leaves visit counts and breakdown rankings unchanged.

Daily stats series include `unique_visitors` and `total_visits` for each bucket with sufficient data. Each value counts distinct stored IDs per hostname. The series omits these fields on rolled-up days without complete visitor and session counts.

When a range includes rolled-up data for the selected site and hosts, both historical responses include `"rolled_up": true`. Each rolled-up day in the range must be included in full and the interval must be `day`. Hourly requests and requests that cut through a rolled-up UTC day return HTTP 400. Event and pageview counts remain exact. A single rolled-up day also returns its distinct counts at the top level when available. Ranges spanning multiple days with rolled-up data return null for range-wide distinct counts because the same ID can appear on multiple days. Session ratios and duration are null, and entry and exit page sections are omitted for ranges with rolled-up data.

### Visitor data and attribution

The default tracker uses no cookies or browser storage. The opt-in `data-visitors` attribute stores a persistent random visitor ID in local storage. The tracker strips query strings and fragments from the page URL, sends UTM fields separately, and reduces the referrer to its origin.

Event requests omit the HTTP `Referer` header. For existing installs, add `referrerpolicy="no-referrer"` to the script tag shown above to keep the browser from sending the page URL when it loads the tracker itself.

When the tracker or API supplies a visitor ID without a session ID, Bucketstream groups visits by that visitor ID, site, hostname and UTC day. Different visitor IDs remain separate even when they share a network and browser type.

By default, Bucketstream derives a visitor ID from the hostname, client IP, and user agent using HMAC-SHA-256 and a random key that rotates daily in UTC. The active key persists across same-day restarts in `visitor-key` under the data directory. Keep that file out of long-lived backups to preserve the rotation window. Bucketstream uses raw IP and user agent in memory. It stores the derived IDs, location, and browser, operating system, and device categories. Inferred visits end after 30 minutes of inactivity, when campaign tags change, or at UTC rollover.

The collector uses the socket IP by default. Behind a proxy, set `BUCKETSTREAM_TRUSTED_PROXIES` and choose the client IP header the proxy provides. For Cloudflare, select `cf-connecting-ip` if your ingress preserves the verified header. A trusted request with a missing or malformed client IP has no derived visitor IP. Trusted peers can also supply `X-Bucketstream-Country`, `X-Bucketstream-Region`, and `X-Bucketstream-City`. Strip those headers at the proxy unless you set them intentionally. Set `BUCKETSTREAM_SKIP_LOCATION_HEADERS=true` to derive location only from the GeoIP database. [Trusted proxy setup](configuration.md#trusted-proxies-and-client-ip)

IP-to-country detection uses the bundled DB-IP Country Lite database by default. Location can also come from a trusted proxy or event metadata. Device categories come from device-detector-rs using pinned, locally bundled Matomo rules. Browser and OS names are stored exactly as returned by the parser. Acquisition uses campaign tags, Snowplow’s runtime referrer rules, and an optional operator-supplied source-category CSV. A referral between hostnames in the same site is internal. [GeoIP setup](deployment.md#geoip-database) · [Matomo rules and license](../vendor/device-detector/README.md) · [Snowplow rules and license](../vendor/snowplow-referer-parser/COPYING) · [Country boundaries from Natural Earth v5.1.2](https://github.com/nvkelso/natural-earth-vector/tree/v5.1.2/geojson)

### Source icons and referrer hosts

Source breakdown rows can include `icon_host`, presentation metadata resolved from the
vendored Snowplow provider database plus explicit domain overrides. This lookup also
works for older source labels without changing their attribution or counts. Unknown
DNS sources use their own domain; arbitrary campaign labels use a placeholder.

New events retain `referrer_host` separately from `source` and `campaign_source`.
The tracker continues to send only the referrer origin; paths, query strings and
fragments are not added to stored referrer details. Automatically managed sessions
keep their landing acquisition, including its referrer host, until the existing
session/campaign rules start another session.

The breakdown API includes a `referrers` section and `referrer_coverage` containing
`recorded_pageviews` and `total_pageviews`. Recorded coverage includes events where
capture was supported but no external referrer was present, such as direct visits.
It is not the number of referred pageviews. Referrer counts and coverage survive daily rollups.

For source and referrer rows, the dashboard fetches icons directly from DuckDuckGo
for public hosts in Bucketstream's bundled provider registry. Configured sites
and unrecognized source and referrer hosts use a local globe. The icon provider
sees the requested provider hostname and the dashboard viewer's IP address.
Set `BUCKETSTREAM_FAVICON_URL=off` to disable remote favicon requests, or set a
custom HTTPS template such as `https://www.google.com/s2/favicons?domain={{domain}}`.
In Helm, use `dashboard.faviconUrl: "off"` or set the template there.
Device/channel icons and the Google source logo remain bundled with the dashboard.

Deployment requires no historical data rewrite. Referrer coverage begins as events
and sessions using the updated collector are recorded.

### User-agent device categories

The collector uses `device-detector-rs` 0.1.1 and the pinned Matomo YAML rules in
`vendor/device-detector/`. Rules are loaded once at startup, with no downloads
during ingestion. The container includes the dataset and configures its location.
When running a binary outside the checkout, set `BUCKETSTREAM_DEVICE_RULES_DIR` to
the installed `regexes/` directory. A missing or invalid dataset fails startup.

The parser determines device types; application code only groups its typed
categories into Desktop, Mobile and Tablet. Unsupported and unknown categories
remain unknown. Browser and OS names pass through unchanged, for example Chrome
Mobile, Mobile Safari, Mac, Chrome OS and iPadOS. Dashboard icon aliases select the
appropriate artwork without renaming these labels. Historical normalized labels
remain unchanged and may appear alongside the new names. Bot classification does not
change event acceptance or introduce bot filtering. A bounded cache stores up to
1,024 parsed User-Agent results in process memory to avoid repeated parsing.

This affects newly collected events only. Existing stored dimensions and rollups
are not rewritten; classifications can change when the parser or rules change.

## Tracking limits

Clicks, form submissions, and downloads require explicit tracking calls. Bucketstream counts occurrences of named goals. Arbitrary event properties, property filters, and per-goal unique converter counts are unsupported.
