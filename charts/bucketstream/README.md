# Install Bucketstream with Helm

The chart deploys a single-replica StatefulSet, temporary pod storage, separate
ClusterIP services for collector and dashboard, and optional separate ingresses.
The default 10 GiB `emptyDir` needs no storage class. The container serves
both the Rust API and compiled dashboard.
No proxy sidecar is required: listeners bind to 0.0.0.0:8080 and 0.0.0.0:8081.

## Prepare

1. Use an approved image release from `ghcr.io/autotradelab/bucketstream`. Set
   `image.tag` to the published version (for example `1.2.3`) or the full
   published commit SHA. Both tags select the native amd64 or arm64 image.
   [Release procedure](../../docs/deployment.md#approve-a-container-release)
   To deploy an immutable image reference, set `image.digest` to the published
   manifest's `sha256:…` digest. This takes precedence over `image.tag`.
   Alternatively build and push to your own registry:

   ```sh
   docker buildx build --platform linux/amd64,linux/arm64 \
     -t YOUR_REGISTRY/bucketstream:YOUR_TAG --push .
   ```

2. Create a private S3 bucket (or use your existing S3-compatible service).
   The chart requires an existing bucket. Scope GetObject and PutObject to the
   archive prefix. Grant DeleteObject on the archive for compaction and
   retention and checkpoint cleanup. By default the writer keeps the last
   three catalog publications. Set `BUCKETSTREAM_CHECKPOINT_KEEP` through
   `extraEnv` to change the count. [Check backup requirements before upgrading](../../docs/ducklake-catalog-checkpoints.md#remove-obsolete-catalog-chunks).
   Grant ListBucket on the bucket and GetObject on the site manifest key. Add
   PutObject on the manifest key for auto-setup or site administration.
   For Hetzner set `s3.region: fsn1`, `s3.urlStyle: vhost`, and endpoint
   `https://fsn1.your-objectstorage.com`. The same URL style is used by the Rust
   manifest client and DuckDB archive client. Keep the manifest bucket unversioned:
   Hetzner does not support conditional PUT on versioned buckets. The endpoint
   must support conditional writes for manifest creation/administration. Keep TLS
   enabled for remote storage. Use a dedicated archive prefix per installation.

3. Supply credentials through workload identity (`serviceAccount.annotations`
   or an existing `serviceAccount.name` with `create: false`) or a pre-existing
   Kubernetes Secret named by `s3.existingSecret`. Secret keys must be
   `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` (optionally `AWS_SESSION_TOKEN`).
   Use your secret manager; do not put credentials in Helm values. Private images
   also need an existing registry secret in `imagePullSecrets`.
   The Pod skips automounting the default Kubernetes API token. If your identity
   integration requires that specific token, set
   `serviceAccount.automountServiceAccountToken: true`.

4. Copy `values-production.example.yaml` to your deployment repo and replace the
   image tag, bucket, and hostnames. Set `collector.ingress.className` and
   `dashboard.ingress.className` independently for the ingresses you enable.
   Leave a class empty to use the cluster's default IngressClass.
   Provision DNS and TLS secrets using your cluster's normal certificate process.
   Protect the entire dashboard
   hostname with your own authentication and authorization, such as OAuth2 Proxy
   or Cloudflare Access, before enabling its
   ingress. Restrict direct access to the dashboard Service and Pod port to the
   gateway and trusted operators. Bucketstream has no application-level dashboard authentication.
   Leave event collection accessible to site visitors. Disable shared caching on
   report APIs. Site administration defaults to disabled. Enable it only if
   everyone who can reach the admin API is authorized to administer sites.

   For the optional Traefik JWT middleware, enable both `dashboard.ingress.enabled`
   and `dashboard.access.enabled`. Set `dashboard.ingress.className` to your
   Traefik IngressClass. If it has a custom name, set
   `dashboard.access.traefikIngressClass` to the same name. The Traefik controller
   must have the JWT plugin installed. Verify that anonymous report and admin
   requests are denied before exposing the dashboard.

## Install

For an existing PVC-backed installation, follow [Storage upgrades](#storage-upgrades)
before running the install command.

From the repository root:

```sh
helm upgrade --install bucketstream ./charts/bucketstream \
  --namespace bucketstream --create-namespace \
  -f values-production.yaml --wait --timeout 10m
```

This release's services are `bucketstream-bucketstream-collector:80` (target 8080)
and `bucketstream-bucketstream-dashboard:80` (target 8081). You can route to them
with your own Gateway API routes, Ingress, or reverse proxy. When bringing your
own routing, set both `collector.ingress.enabled` and `dashboard.ingress.enabled`
to `false`. The chart's default values expose neither service outside the cluster.

When enabled, the collector ingress matches only the exact paths `/api/event`
and `/tracker.js`. Set `collector.ingress.serveTracker: false` if you host the
script on your website or CDN and set its `data-endpoint` to the collector's
public `/api/event` URL. Apply the same path restrictions to any custom ingress
or gateway. Health probes stay on the internal collector listener.

`sites: [example.com, app.example.com]` creates a site for each hostname when the S3 manifest is missing. Each canonical hostname becomes its site ID. Existing manifests retain their stored IDs. After first startup, set `autoSetup: false`; add sites using
the protected dashboard with `siteAdmin: true`, or manage the manifest separately
and restart the pod to reload it. List application subdomains separately. The bare hostname also covers its `www` alias.
To start with no websites, use `sites: []` and enable `siteAdmin` so an authorized
operator can add the first site from the dashboard.

For a reverse proxy or ingress, list the proxy addresses that connect directly to Bucketstream and any trusted upstream hops. For Cloudflare, select `cf-connecting-ip` and ensure your ingress preserves it from Cloudflare only.

```yaml
trustedProxies: ["192.0.2.10", "10.10.0.0/24"]
clientIpHeader: x-forwarded-for
```

Replace the example addresses with your own proxy IPs or CIDRs. Bucketstream skips trusted proxies from right to left when reading `X-Forwarded-For`. [Trusted proxy settings](../../docs/configuration.md#trusted-proxies-and-client-ip)

## Custom datasets

To replace any default dataset, populate a PVC in the release namespace and set
`datasetsClaim`. Bucketstream mounts it read-only at `/mnt/datasets`. Include only
the overrides you need. Files must be readable by UID 10001.

```yaml
datasetsClaim: analytics-datasets
extraEnv:
  - name: BUCKETSTREAM_REFERRER_RULES
    value: /mnt/datasets/referers.yml
  - name: BUCKETSTREAM_DEVICE_RULES_DIR
    value: /mnt/datasets/regexes
  - name: BUCKETSTREAM_GEO_DATABASE_PATH
    value: /mnt/datasets/country.mmdb
  - name: BUCKETSTREAM_GA4_SOURCE_CATEGORIES
    value: /mnt/datasets/categories.csv
```

Restart the pod after changing files on the claim. See
[dataset formats and defaults](../../docs/configuration.md#custom-datasets).

## Collector rate limiting

Collector rate limiting is off by default. To enable it, configure trusted proxy headers for your ingress and set `BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND` through `extraEnv`. The quota is shared across sites for each client IP. Tune bursts with `BUCKETSTREAM_INGEST_IP_BURST`. [Collector API behavior](../../docs/tracking.md#send-events)

## Verify and integrate the website

```sh
kubectl -n bucketstream rollout status statefulset/bucketstream-bucketstream
curl -fsS https://collect.example.com/api/event \
  -H 'Content-Type: application/json' \
  -d '{"domain":"example.com","name":"deployment_check","url":"https://example.com/"}'
```

From outside the cluster, verify that the collector hostname rejects
`/healthz`, `/readyz`, `/metrics`, and dashboard API requests. Use the
StatefulSet rollout status to check pod readiness.

Open the protected dashboard and verify the event, then verify historical totals
after an archive tick. During the pilot, delete the pod normally and confirm
counts recover from S3. Also exercise recovery after an S3
outage before relying on the installation. Monitor pod restarts, disk use, archive
errors, and collection 503 responses. Adjust resource limits based on actual load.

Startup and liveness probes use `/healthz`. A full restored spool triggers
an immediate archive drain while `/readyz` keeps new traffic away. Readiness
also fails after a local write error until the writer recovers.
The collector acknowledges SQLite commits immediately. A replacement pod
restores the latest S3 checkpoint. Events since that checkpoint can be lost
if the pod disappears. The default flush interval is 30 seconds, and a
backlog or an outage can extend the loss window. The daily visitor key and active sessions stay local.
A returning visitor can count twice that day after a pod replacement,
and funnels can split across inferred visits.

Add this once to the website's shared HTML layout:

```html
<script defer src="https://collect.example.com/tracker.js"
        data-domain="example.com"></script>
```

Allow the collector in the website's CSP `script-src` and `connect-src`. The
tracker records initial pageviews and client-side path changes. After the tracker
loads, call `window.bucketstream.track("signup")` for custom events. Validate one
navigation and one custom event in the dashboard before rolling out site-wide.
Do not embed the protected report API in public frontend code; an in-app analytics
view needs your application's backend authorization and site scoping.

## Operations

Set `retentionDays: 90` to opt in to daily rollups and raw event cleanup after 90 complete UTC days. Set `historyRetentionDays: 180` to additionally discard history older than 180 complete UTC days. Both values default to `0`, which disables the corresponding policy. See [Roll up older events](../../docs/deployment.md#roll-up-older-events) for report coverage and snapshot cleanup.

Keep exactly one replica. Do not run a second release against the same archive
even with separate local storage. Updates drain the old pod before starting the replacement, with
a short collection gap. The default 35-second termination grace exceeds the
20-second archive shutdown budget plus the five-second HTTP shutdown window.

## Storage upgrades

**Archive format change.** For a pre-hourly archive, drain the previous writer using its original version. Preserve its data directory and S3 objects. Use a fresh data directory and a new S3 archive prefix for this release. There is no automatic conversion. The following storage instructions apply only to deployments already using the new schema.

Follow the [upgrade procedure](../../docs/ducklake-catalog-checkpoints.md#upgrade-an-existing-deployment)
before detaching a PVC. Existing PVC-backed installations must explicitly
keep their claim on the first upgrade. Retain the release name, namespace,
claim size and storage class. For example, with the original 10 GiB default
claim use the following values.

```yaml
persistence:
  ephemeral: false
  size: 10Gi
ducklakeCheckpoints: true
```

The chart retains PVCs on uninstall. A StatefulSet's volume claim templates
cannot be switched in place. To move to temporary storage after verifying
the checkpoint and empty spool, keep traffic paused, stop the old writer
and confirm its pod has terminated. Recreate the StatefulSet through Helm
with `persistence.ephemeral: true`. Keep the old claim offline while checking
the restored counts. Do not force-delete a pod or reuse a stale PVC.

The legacy setting `ducklakeCheckpoints: false` requires
`persistence.ephemeral: false`. It disables catalog
publication. Preserve the SQLite spool and catalog together in that mode.
Exclude the rotating `visitor-key` from long-lived backups.

To render without deploying:

```sh
helm lint ./charts/bucketstream -f values-production.yaml
helm template bucketstream ./charts/bucketstream -f values-production.yaml
```

## Canonical www hostnames

Each website owns one hostname. Register `example.com` once for both `example.com` and `www.example.com`. Register other subdomains, such as `app.example.com`, as separate sites. Reports include historical rows stored under the www alias.

## Prometheus and Grafana

Everything is disabled by default. Enable only the pieces used by your cluster:

```yaml
metrics:
  enabled: true
  port: 9090
  serviceMonitor:
    enabled: true
    labels:
      release: kube-prometheus-stack # Match your Prometheus serviceMonitorSelector
    interval: 30s
    scrapeTimeout: 10s
  grafanaDashboard:
    enabled: true
    mode: configmap
    datasourceUid: prometheus # UID of an existing Grafana Prometheus datasource
    labels:
      grafana_dashboard: "1" # Match your Grafana dashboard sidecar selector
    folder: Bucketstream
```

Enabling metrics adds a separate listener and ClusterIP Service named
`<release>-bucketstream-metrics`. Neither Ingress exposes it. No authentication is
provided on this listener; use your cluster's network policy to limit access as
needed. `metrics.service.annotations` supports custom scraping/discovery systems.
To disable everything, set `metrics.enabled`, `metrics.serviceMonitor.enabled`,
and `metrics.grafanaDashboard.enabled` to `false`. The chart rejects enabled
monitoring resources when the exporter is disabled.

The optional **ServiceMonitor** requires Prometheus Operator and its CRDs to be
installed beforehand; this chart does not install monitoring operators.
`serviceMonitor.namespace` can place it in your monitoring namespace while its
namespace selector still targets the application's namespace. Ensure Prometheus
selects both that namespace and the ServiceMonitor labels. `relabelings` and
`metricRelabelings` are configurable. Keep `scrapeTimeout` at or below `interval`.
Without an operator, configure Prometheus to scrape the metrics Service's named
`metrics` port at `/metrics`. For the supplied dashboard, retain/add target labels
`namespace`, `service`, and `pod` (ServiceMonitor supplies these automatically).

**ConfigMap mode** creates `<release>-bucketstream-operations` containing
`bucketstream.json`. Grafana must already have a dashboard sidecar watching the
configured labels and namespace. `grafanaDashboard.namespace` changes where the
ConfigMap is created. For folder placement, configure the sidecar's folder
annotation as `grafana_folder` (for the Grafana Helm chart,
`sidecar.dashboards.folderAnnotation: grafana_folder` and
`sidecar.dashboards.provider.foldersFromFilesStructure: true`). Additional
ConfigMap annotations can be supplied via `grafanaDashboard.annotations`.

**Operator mode** creates a `GrafanaDashboard` resource containing the dashboard
JSON directly:

```yaml
metrics:
  enabled: true
  grafanaDashboard:
    enabled: true
    mode: operator
    datasourceUid: prometheus
    instanceSelector:
      matchLabels:
        dashboards: grafana # Match labels on your Grafana resource
    allowCrossNamespaceImport: false
    resyncPeriod: 5m
```

Install Grafana Operator and its `grafana.integreatly.org/v1beta1` CRDs first.
`namespace`, `folder`, `instanceSelector`, and `allowCrossNamespaceImport` control
placement and Grafana selection. Dashboard changes update the resource directly;
`resyncPeriod` also controls periodic reconciliation. No dashboard ConfigMap is
created in operator mode, avoiding duplicate sidecar imports.
See the [operator dashboard examples](https://grafana.github.io/grafana-operator/docs/examples/dashboard/).

The dashboard has datasource, namespace, Service, and pod selectors. Its initial
namespace/Service are filled from the release; `datasourceUid` sets the initial
datasource. `uid` defaults to `bucketstream-operations`: use different UIDs for
separate dashboards in the same Grafana, or provision one dashboard and switch
between releases using its selectors.

Panels cover HTTP status codes and latency, ingestion outcomes, queue/spool
capacity, backlog age, archive throughput/errors/maintenance, manifest S3 calls,
report concurrency/cache, and Kubernetes CPU/memory/PVC use. Resource panels need
kubelet/cAdvisor and kube-state-metrics; they can be empty on a minimal Prometheus
installation. S3 manifest metrics exclude DuckDB/DuckLake archive wire requests:
archive panels show application storage pressure. See the
[metric definitions and limitations](../../docs/deployment.md#operational-metrics).

Check locally without exposing an Ingress:

```sh
kubectl -n bucketstream port-forward svc/bucketstream-bucketstream-metrics 9090:9090
curl -fsS http://127.0.0.1:9090/metrics
```

### Dashboard branding

Set either field in the installation values and run Helm upgrade. The name and
square logo appear in the dashboard breadcrumb and browser tab. The site
switcher continues to show each tracked hostname and its favicon.

```yaml
dashboard:
  branding:
    name: Example Analytics
    logo: https://your-brand.example/assets/mark.svg
```

Outside Helm, mount a JSON file with the same `name` and `logo` keys at
`/opt/bucketstream/dashboard/branding.json` in the container (or in the
configured dashboard directory). A logo can also be a path served by the
dashboard origin. Omitted fields use the Bucketstream name or mark.

### Splitting a multi-host site

The existing S3 manifest takes precedence over Helm bootstrap values. Capture
per-host stats and breakdowns, stop the writer, and back up the manifest,
SQLite spool, DuckLake catalog, and archive together. Rehearse on an isolated
copy before touching production.

Keep the old ID for one hostname and assign distinct IDs to the others.
Keep a `www` alias with its corresponding hostname. For each moved hostname,
update its site ID for both bare and `www` rows in SQLite `pending`,
`accepted_ids`, and `live_counts`, and in each DuckLake archive table with
both `site` and `host`. Use a transaction in each store and preserve sequence
numbers and watermarks. Review any group-level goals and funnels.

Install the split manifest after both stores are ready. Verify each site's
reports and combined totals against the captured baseline before reopening
ingestion.
