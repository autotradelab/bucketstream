#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
chart=charts/bucketstream
values="$chart/values-production.example.yaml"
helm lint "$chart" -f "$values" --strict
default_render="$(helm template bucketstream "$chart" -f "$values")"
ruby -ryaml -e '
  docs = YAML.load_stream(STDIN.read)
  workload = docs.find { |d| d["kind"] == "StatefulSet" }
  spec = workload.fetch("spec")
  abort "default storage should use no PVC" if spec.key?("volumeClaimTemplates") || spec.key?("persistentVolumeClaimRetentionPolicy")
  volumes = spec.dig("template", "spec", "volumes")
  abort "expected 10Gi of temporary data space" unless volumes.find { |v| v["name"] == "data" }.fetch("emptyDir") == {"sizeLimit"=>"10Gi"}
  container = workload.dig("spec", "template", "spec", "containers", 0)
  %w[startupProbe livenessProbe readinessProbe].each do |probe|
    path = probe == "readinessProbe" ? "/readyz" : "/healthz"
    abort "wrong #{probe}" unless container.dig(probe, "httpGet") == {"path"=>path, "port"=>"collector"}
  end
  ingresses = docs.select { |doc| doc["kind"] == "Ingress" }
  abort "expected only a collector ingress" unless ingresses.map { |doc| doc.dig("metadata", "name") } == ["bucketstream-bucketstream-collector"]
  abort "production example must leave the ingress class unset" if ingresses.first.fetch("spec").key?("ingressClassName")
  abort "production example must not install controller-specific middleware" if docs.any? { |doc| doc["kind"] == "Middleware" }
  paths = ingresses.first.dig("spec", "rules", 0, "http", "paths")
  abort "collector ingress must expose only exact event and tracker paths" unless paths.map { |route| route.values_at("path", "pathType") }.sort == [["/api/event", "Exact"], ["/tracker.js", "Exact"]]
  abort "collector ingress must use the collector service" unless paths.all? { |route| route.dig("backend", "service", "name") == "bucketstream-bucketstream-collector" }
' <<<"$default_render"
grep -Fq 'BUCKETSTREAM_DUCKLAKE_CHECKPOINTS: "true"' <<<"$default_render"
ingest_only="$(helm template bucketstream "$chart" -f "$values" --set collector.ingress.serveTracker=false)"
ruby -ryaml -e '
  ingress = YAML.load_stream(STDIN.read).find { |doc| doc["kind"] == "Ingress" }
  paths = ingress.dig("spec", "rules", 0, "http", "paths")
  abort "ingest-only ingress must expose only the exact event path" unless paths.map { |route| route.values_at("path", "pathType") } == [["/api/event", "Exact"]]
' <<<"$ingest_only"
rendered="$(helm template bucketstream "$chart" -f "$values" \
  --set dashboard.ingress.enabled=true \
  --set collector.ingress.className=public-edge \
  --set dashboard.ingress.className=private-edge)"
ruby -ryaml -e '
  ingresses = YAML.load_stream(STDIN.read).select { |doc| doc["kind"] == "Ingress" }
  classes = ingresses.to_h { |doc| [doc.dig("metadata", "name"), doc.dig("spec", "ingressClassName")] }
  expected = {"bucketstream-bucketstream-collector"=>"public-edge", "bucketstream-bucketstream-dashboard"=>"private-edge"}
  abort "collector and dashboard must accept independent ingress classes" unless classes == expected
' <<<"$rendered"
for expected in 'kind: StatefulSet' 'replicas: 1' 'BUCKETSTREAM_DASHBOARD_BIND: "0.0.0.0:8081"' 'targetPort: dashboard' 'targetPort: collector' 'checksum/config:'; do
  grep -Fq "$expected" <<<"$rendered"
done
if grep -Eq 'BUCKETSTREAM_(TRUST_PROXY_HEADERS|TRUSTED_PROXIES):' <<<"$rendered"; then
  echo 'proxy trust must be unset by default' >&2; exit 1
fi
trusted="$(helm template bucketstream "$chart" -f "$values" --set 'trustedProxies[0]=192.0.2.0/24' --set trustProxyHeaders=true)"
grep -Fq 'BUCKETSTREAM_TRUSTED_PROXIES: "192.0.2.0/24"' <<<"$trusted"
if grep -Fq 'BUCKETSTREAM_TRUST_PROXY_HEADERS:' <<<"$trusted"; then
  echo 'explicit trusted proxies must suppress legacy trust' >&2; exit 1
fi
grep -Fq 'BUCKETSTREAM_CLIENT_IP_HEADER: "x-real-ip"' <<<"$rendered"
grep -Fq 'automountServiceAccountToken: false' <<<"$rendered"
grep -Fq 'readOnlyRootFilesystem: true' <<<"$rendered"
grep -Fq 'mountPath: /tmp' <<<"$rendered"
if grep -q 'storageClassName:' <<<"$rendered"; then
  echo 'default storage class should be omitted' >&2; exit 1
fi
retained="$(helm template bucketstream "$chart" -f "$values" \
  --set persistence.ephemeral=false --set persistence.storageClass=fast --set serviceAccount.create=false \
  --set serviceAccount.name=workload-identity \
  --set collector.ingress.enabled=false --set dashboard.ingress.enabled=false)"
if grep -q '^kind: Ingress$' <<<"$retained"; then
  echo 'disabling both ingresses must allow external routing without chart ingress resources' >&2; exit 1
fi
for expected in 'whenDeleted: Retain' 'whenScaled: Retain' 'volumeClaimTemplates:' 'storageClassName: "fast"' 'BUCKETSTREAM_DUCKLAKE_CHECKPOINTS: "true"'; do
  grep -Fq "$expected" <<<"$retained"
done
for override in 's3.urlStyle=invalid' 'image.tag=' 'image.digest=sha256:abc' 's3.endpoint=' 'terminationGracePeriodSeconds=25' 'dashboard.ingress.host=,dashboard.ingress.enabled=true'; do
  if helm template bucketstream "$chart" -f "$values" --set "$override" >/dev/null 2>&1; then
    echo "expected rejection: $override" >&2; exit 1
  fi
done
digest="sha256:$(printf '%064d' 0)"
digest_render="$(helm template bucketstream "$chart" -f "$values" \
  --set image.tag= --set image.digest="$digest" \
  --set serviceAccount.automountServiceAccountToken=true)"
grep -Fq "image: \"ghcr.io/autotradelab/bucketstream@$digest\"" <<<"$digest_render"
grep -Fq 'automountServiceAccountToken: true' <<<"$digest_render"
ephemeral="$(helm template bucketstream "$chart" -f "$values" \
  --set persistence.ephemeral=true --set persistence.size=10G)"
grep -Fq 'BUCKETSTREAM_DUCKLAKE_CHECKPOINTS: "true"' <<<"$ephemeral"
grep -Fq 'sizeLimit: "10G"' <<<"$ephemeral"
if grep -q '^  volumeClaimTemplates:' <<<"$ephemeral"; then
  echo 'ephemeral storage must not use a volume claim template' >&2; exit 1
fi
opt_out="$(helm template bucketstream "$chart" -f "$values" --set persistence.ephemeral=false --set ducklakeCheckpoints=false)"
grep -Fq 'BUCKETSTREAM_DUCKLAKE_CHECKPOINTS: "false"' <<<"$opt_out"
if helm template bucketstream "$chart" -f "$values" --set ducklakeCheckpoints=false >/dev/null 2>&1; then
  echo 'ephemeral storage must require S3 checkpoints' >&2; exit 1
fi
for override in 'ducklakeCheckpoints=false' 'persistence.ephemeral=false' 'extraEnv[0].name=BUCKETSTREAM_DUCKLAKE_CHECKPOINTS,extraEnv[0].value=false'; do
  if helm template bucketstream "$chart" -f "$values" --set-string "$override" >/dev/null 2>&1; then
    echo "expected rejection of unsafe storage override: $override" >&2; exit 1
  fi
done
echo 'Helm rendering and invalid configuration checks passed'

icons_off="$(helm template bucketstream "$chart" -f "$values" --set-string dashboard.faviconUrl=off)"
grep -Fq 'BUCKETSTREAM_FAVICON_URL: "off"' <<<"$icons_off"

access_values=(--set dashboard.access.enabled=true --set dashboard.access.issuer=https://auth.example.com --set dashboard.access.audience=example-audience)
for override in 'dashboard.ingress.enabled=false' 'dashboard.ingress.enabled=true,dashboard.ingress.className=nginx' 'dashboard.ingress.enabled=true,dashboard.ingress.className='; do
  if helm template bucketstream "$chart" -f "$values" "${access_values[@]}" --set "$override" >/dev/null 2>&1; then
    echo "expected dashboard access rejection: $override" >&2; exit 1
  fi
done
vhost_render="$(helm template bucketstream "$chart" --namespace bucketstream -f "$values" --set s3.endpoint=https://storage.example.com --set s3.urlStyle=vhost --set s3.region=test-region --set trustProxyHeaders=true --set clientIpHeader=x-forwarded-for --set dashboard.ingress.enabled=true --set dashboard.ingress.className=traefik-private --set dashboard.access.traefikIngressClass=traefik-private "${access_values[@]}")"
grep -Fq 'BUCKETSTREAM_S3_URL_STYLE: "vhost"' <<<"$vhost_render"
grep -Fq 'AWS_REGION: "test-region"' <<<"$vhost_render"

ruby -ryaml -e '
  docs = YAML.load_stream(STDIN.read)
  config = docs.find { |d| d["kind"] == "ConfigMap" }
  abort "signing region missing from ConfigMap data" unless config.fetch("data")["AWS_REGION"] == "test-region"
  allowed = %w[name namespace labels annotations]
  docs.each do |doc|
    unexpected = doc.fetch("metadata").keys - allowed
    abort "invalid metadata: #{unexpected}" unless unexpected.empty?
  end
' <<<"$vhost_render"

grep -Fq 'bucketstream-bucketstream-bucketstream-access@kubernetescrd' <<<"$vhost_render"

grep -Fq 'BUCKETSTREAM_TRUST_PROXY_HEADERS: "true"' <<<"$vhost_render"
grep -Fq 'BUCKETSTREAM_CLIENT_IP_HEADER: "x-forwarded-for"' <<<"$vhost_render"

# The collector enforces the limit in-process, using the documented extraEnv values.
limited="$(helm template bucketstream "$chart" -f "$values" \
  --set 'extraEnv[0].name=BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND' --set-string 'extraEnv[0].value=7' \
  --set 'extraEnv[1].name=BUCKETSTREAM_INGEST_IP_BURST' --set-string 'extraEnv[1].value=13')"
ruby -ryaml -e '
  [nil, {"BUCKETSTREAM_INGEST_IP_REQUESTS_PER_SECOND"=>"7", "BUCKETSTREAM_INGEST_IP_BURST"=>"13"}].each_with_index do |expected, i|
    docs = YAML.load_stream(File.read(ARGV[i])).compact
    pod = docs.find { |d| d["kind"] == "StatefulSet" }.dig("spec", "template", "spec")
    env = Array(pod.fetch("containers").first["env"]).select { |e| e["name"].start_with?("BUCKETSTREAM_INGEST_IP_") }
    abort "wrong collector rate limit settings" unless env.to_h { |e| [e["name"], e["value"]] } == (expected || {})
  end
' <(echo "$default_render") <(echo "$limited")

# Monitoring is opt-in; enabled resources must select only the private metrics port.
if grep -Eq '^kind: (ServiceMonitor|GrafanaDashboard)$|name: metrics|bucketstream.json:' <<<"$rendered"; then
  echo 'monitoring must be absent by default' >&2; exit 1
fi
for mode in configmap operator; do
  monitoring="$(helm template bucketstream "$chart" -f "$values" --namespace analytics \
    --set metrics.enabled=true --set metrics.port=9191 \
    --set metrics.serviceMonitor.enabled=true --set metrics.serviceMonitor.namespace=monitoring \
    --set metrics.serviceMonitor.labels.release=prometheus \
    --set metrics.grafanaDashboard.enabled=true --set metrics.grafanaDashboard.mode="$mode" \
    --set metrics.grafanaDashboard.namespace=monitoring \
    --set metrics.grafanaDashboard.datasourceUid=custom-prometheus \
    --set metrics.grafanaDashboard.uid=custom-dashboard)"
  ruby -ryaml -rjson -e '
    docs = YAML.load_stream(STDIN.read)
    config = docs.find { |d| d.dig("data", "BUCKETSTREAM_METRICS_BIND") }
    abort "wrong exporter bind" unless config.dig("data", "BUCKETSTREAM_METRICS_BIND") == "0.0.0.0:9191"
    service = docs.find { |d| d["kind"] == "Service" && d.dig("metadata", "name").end_with?("-metrics") }
    abort "metrics must use ClusterIP" unless service.dig("spec", "type") == "ClusterIP"
    abort "wrong service port" unless service.dig("spec", "ports", 0) == {"name"=>"metrics", "port"=>9191, "targetPort"=>"metrics"}
    monitor = docs.find { |d| d["kind"] == "ServiceMonitor" }
    abort "wrong monitor namespace" unless monitor.dig("metadata", "namespace") == "monitoring"
    abort "wrong monitor target namespace" unless monitor.dig("spec", "namespaceSelector", "matchNames") == ["analytics"]
    monitor.dig("spec", "selector", "matchLabels").each do |k,v|
      abort "monitor selector mismatch" unless service.dig("metadata", "labels", k) == v
    end
    abort "wrong scrape endpoint" unless monitor.dig("spec", "endpoints", 0, "port") == "metrics"
    docs.select { |d| d["kind"] == "Ingress" }.each do |ingress|
      abort "metrics exposed by ingress" if ingress.to_s.include?("-metrics")
    end
    cm = docs.find { |d| d.dig("data", "bucketstream.json") }
    cr = docs.find { |d| d["kind"] == "GrafanaDashboard" }
    dashboard = JSON.parse(ARGV[0] == "operator" ? cr.dig("spec", "json") : cm.dig("data", "bucketstream.json"))
    abort "wrong UID" unless dashboard["uid"] == "custom-dashboard"
    variables = dashboard.dig("templating", "list").to_h { |v| [v["name"], v] }
    abort "wrong datasource" unless variables.dig("datasource", "current", "value") == "custom-prometheus"
    abort "wrong dashboard namespace" unless variables.dig("namespace", "current", "value") == "analytics"
    abort "wrong dashboard Service" unless variables.dig("service", "current", "value") == service.dig("metadata", "name")
    abort "unreplaced dashboard token" if dashboard.to_s.include?("__BUCKETSTREAM_")
    abort "missing dashboard coverage" unless dashboard["panels"].count { |p| p["type"] == "timeseries" || p["type"] == "stat" } >= 24
    cr = docs.find { |d| d["kind"] == "GrafanaDashboard" }
    if ARGV[0] == "operator"
      abort "missing GrafanaDashboard" unless cr
      abort "sidecar must not also import operator dashboard" if cm
      abort "wrong Grafana selector" unless cr.dig("spec", "instanceSelector", "matchLabels", "dashboards") == "grafana"
    else
      abort "unexpected GrafanaDashboard" if cr
      abort "missing sidecar label" unless cm.dig("metadata", "labels", "grafana_dashboard") == "1"
    end
  ' "$mode" <<<"$monitoring"
done
for override in 'metrics.serviceMonitor.enabled=true' 'metrics.grafanaDashboard.enabled=true' \
  'metrics.enabled=true,metrics.port=8080' 'metrics.enabled=true,metrics.port=8081' \
  'metrics.enabled=true,metrics.port=1023' 'metrics.enabled=true,metrics.port=65536' \
  'metrics.enabled=true,metrics.port=9090.5' \
  'metrics.enabled=true,metrics.grafanaDashboard.enabled=true,metrics.grafanaDashboard.mode=invalid'; do
  if helm template bucketstream "$chart" -f "$values" --set "$override" >/dev/null 2>&1; then
    echo "expected monitoring rejection: $override" >&2; exit 1
  fi
done
helm template bucketstream "$chart" -f "$values" --set metrics.enabled=true >/dev/null
printf '%s\n' 'Monitoring defaults, ConfigMap/operator dashboards, selectors, and invalid configurations passed'
