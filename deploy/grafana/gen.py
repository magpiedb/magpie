# Writes the dashboard: python3 deploy/grafana/gen.py deploy/grafana/magpie-server.json
# Edit this file, not the JSON; then run deploy/grafana/check (README.md) again.
import json, sys

SEL = 'job=~"$job", instance=~"$instance"'
DS = {"type": "prometheus", "uid": "${datasource}"}
QUERY_ROUTES = 'route=~"/v1/.*|/mcp", route!~"/v1/(traces|scores|metrics|logs|traces/delete|purge)"'
WRITE_ROUTES = 'route=~"/v1/traces|/v1/scores"'

panels = []
_id = [0]


def nid():
    _id[0] += 1
    return _id[0]


def row(title, y):
    panels.append({"type": "row", "title": title, "id": nid(), "collapsed": False, "gridPos": {"h": 1, "w": 24, "x": 0, "y": y}, "panels": []})


def target(expr, legend, ref):
    return {"datasource": DS, "expr": expr, "legendFormat": legend, "range": True, "refId": ref, "editorMode": "code"}


def panel(kind, title, desc, x, y, w, h, targets, unit="short", extra_defaults=None, options=None, overrides=None):
    defaults = {"unit": unit}
    if kind == "timeseries":
        defaults["custom"] = {"drawStyle": "line", "lineWidth": 1, "fillOpacity": 10, "showPoints": "never", "spanNulls": False}
        defaults["color"] = {"mode": "palette-classic"}
    if extra_defaults:
        defaults.update(extra_defaults)
    p = {
        "type": kind,
        "title": title,
        "description": desc,
        "id": nid(),
        "datasource": DS,
        "gridPos": {"h": h, "w": w, "x": x, "y": y},
        "targets": [target(e, l, chr(ord("A") + i)) for i, (e, l) in enumerate(targets)],
        "fieldConfig": {"defaults": defaults, "overrides": overrides or []},
        "options": options or {},
    }
    if kind == "timeseries" and not options:
        p["options"] = {"legend": {"displayMode": "list", "placement": "bottom", "showLegend": True}, "tooltip": {"mode": "multi", "sort": "desc"}}
    panels.append(p)


def stat_opts(text="auto"):
    return {"reduceOptions": {"calcs": ["lastNotNull"], "fields": "", "values": False}, "textMode": text, "colorMode": "value", "graphMode": "none", "justifyMode": "auto", "orientation": "auto"}


def thresholds(*steps):
    return {"mode": "absolute", "steps": [{"color": c, "value": v} for v, c in steps]}


y = 0
row("Overview", y); y += 1
panel("stat", "Up", "Prometheus could scrape the server (the series `up` of the scrape).", 0, y, 3, 4,
      [(f'up{{{SEL}}}', "{{instance}}")],
      extra_defaults={"mappings": [{"type": "value", "options": {"0": {"text": "DOWN", "color": "red"}, "1": {"text": "UP", "color": "green"}}}], "thresholds": thresholds((None, "red"), (1, "green"))},
      options=stat_opts("value"))
panel("stat", "Version", "The build of the server (magpie_build_info).", 3, y, 4, 4,
      [(f'magpie_build_info{{{SEL}}}', "{{version}}")], options=stat_opts("name"))
panel("stat", "Uptime", "Time since the server started.", 7, y, 3, 4,
      [(f'time() - process_start_time_seconds{{{SEL}}}', "{{instance}}")], unit="s", options=stat_opts("value"))
panel("stat", "Takes writes", "What GET /healthz says. REFUSES: the volume is under the reserve of free space (--min-free-mb), or a store cannot write; queries still answer. See the panel Health.", 10, y, 4, 4,
      [(f'magpie_health{{state="ok", {SEL}}}', "{{instance}}")],
      extra_defaults={"mappings": [{"type": "value", "options": {"0": {"text": "REFUSES", "color": "red"}, "1": {"text": "YES", "color": "green"}}}], "thresholds": thresholds((None, "red"), (1, "green"))},
      options=stat_opts("value"))
panel("stat", "Spans stored", "Spans that queries see, in the one store (no value with tenants).", 14, y, 3, 4,
      [(f'sum(magpie_store_spans{{{SEL}}})', "spans")], options=stat_opts("value"))
panel("stat", "Store on disk", "Bytes of all files of the store, the write log too (one store).", 17, y, 3, 4,
      [(f'sum(magpie_store_disk_bytes{{{SEL}}})', "bytes")], unit="bytes", options=stat_opts("value"))
panel("stat", "Volume free", "Free part of the volume of the data folder. Under the reserve (--min-free-mb, by default 5% of the volume) new spans are refused.", 20, y, 4, 4,
      [(f'min(magpie_volume_free_bytes{{{SEL}}} / magpie_volume_size_bytes{{{SEL}}})', "free")], unit="percentunit",
      extra_defaults={"thresholds": thresholds((None, "red"), (0.1, "orange"), (0.2, "green"))}, options=stat_opts("value"))
y += 4

row("Writes", y); y += 1
panel("timeseries", "OTLP exports per second, by answer", "OTLP/HTTP (POST /v1/traces) by HTTP status, and OTLP/gRPC (TraceService) by gRPC code.", 0, y, 12, 8,
      [(f'sum by (code) (rate(magpie_http_requests_total{{route="/v1/traces", {SEL}}}[$__rate_interval]))', "HTTP {{code}}"),
       (f'sum by (code) (rate(magpie_grpc_requests_total{{service="traces", {SEL}}}[$__rate_interval]))', "gRPC {{code}}")], unit="reqps")
panel("timeseries", "Spans stored per second", "The change of the spans that queries see, in the one store (no value with tenants). Deletes and --retention make it lower; a span sent again replaces itself.", 12, y, 12, 8,
      [(f'sum(deriv(magpie_store_spans{{{SEL}}}[5m]))', "spans/s")], unit="short")
y += 8
panel("timeseries", "Refused writes per second, by reason", "429 / UNAVAILABLE with BUSY: 16 writes run and 64 wait. 503 / UNAVAILABLE: a nearly full disk, a store that cannot write, the limit of threads or of open tenant stores. 413 / RESOURCE_EXHAUSTED: too large (the SDK does not send it again). 401, 403 / UNAUTHENTICATED, PERMISSION_DENIED: the key. 400 / INVALID_ARGUMENT: a bad request. DISK_FULL: refused by the reserve of free space.", 0, y, 12, 8,
      [(f'sum by (code) (rate(magpie_http_requests_total{{{WRITE_ROUTES}, code=~"4..|5..", {SEL}}}[$__rate_interval]))', "HTTP {{code}}"),
       (f'sum by (code) (rate(magpie_grpc_requests_total{{service="traces", code!="OK", {SEL}}}[$__rate_interval]))', "gRPC {{code}}"),
       (f'sum(rate(magpie_store_refused_writes_total{{{SEL}}}[$__rate_interval]))', "DISK_FULL (reserve)")], unit="reqps")
panel("timeseries", "Export time p99", "Time of an OTLP export to the head of its answer: the write is in the write log then.", 12, y, 12, 8,
      [(f'histogram_quantile(0.99, sum by (le) (rate(magpie_http_request_duration_seconds_bucket{{route="/v1/traces", class="2xx", {SEL}}}[$__rate_interval])))', "HTTP p99"),
       (f'histogram_quantile(0.99, sum by (le) (rate(magpie_grpc_request_duration_seconds_bucket{{service="traces", {SEL}}}[$__rate_interval])))', "gRPC p99")], unit="s")
y += 8
panel("timeseries", "Writes that run and wait", "A write (an export, scores) takes a place before its body is read. When 64 wait, the next one gets 429 BUSY.", 0, y, 8, 8,
      [(f'sum(magpie_ingest_writes_running{{{SEL}}})', "running"), (f'sum(magpie_ingest_writes_waiting{{{SEL}}})', "waiting"),
       (f'max(magpie_ingest_writes_running_limit{{{SEL}}})', "running limit"), (f'max(magpie_ingest_writes_waiting_limit{{{SEL}}})', "waiting limit (then 429)")])
panel("timeseries", "Decode memory of writes", "Memory that the decodes of the writes in flight hold, and its limit (--ingest-memory-mb). A request that alone needs more gets 413.", 8, y, 8, 8,
      [(f'sum(magpie_ingest_memory_bytes{{{SEL}}})', "in use"), (f'max(magpie_ingest_memory_limit_bytes{{{SEL}}})', "limit")], unit="bytes")
panel("state-timeline", "Health", "What GET /healthz says, over time: ok, nearly_full (under the reserve of free space) or cannot_write.", 16, y, 8, 8,
      [(f'max by (state) (magpie_health{{{SEL}}})', "{{state}}")],
      extra_defaults={"mappings": [{"type": "value", "options": {"0": {"text": "no", "color": "transparent"}, "1": {"text": "now", "color": "blue"}}}], "color": {"mode": "thresholds"}, "thresholds": thresholds((None, "transparent"))},
      options={"showValue": "never", "mergeValues": True, "rowHeight": 0.8, "legend": {"showLegend": False, "displayMode": "list", "placement": "bottom"}},
      overrides=[{"matcher": {"id": "byName", "options": "nearly_full"}, "properties": [{"id": "mappings", "value": [{"type": "value", "options": {"0": {"text": "no", "color": "transparent"}, "1": {"text": "now", "color": "orange"}}}]}]},
                 {"matcher": {"id": "byName", "options": "cannot_write"}, "properties": [{"id": "mappings", "value": [{"type": "value", "options": {"0": {"text": "no", "color": "transparent"}, "1": {"text": "now", "color": "red"}}}]}]},
                 {"matcher": {"id": "byName", "options": "ok"}, "properties": [{"id": "mappings", "value": [{"type": "value", "options": {"0": {"text": "no", "color": "transparent"}, "1": {"text": "now", "color": "green"}}}]}]}])
y += 8

row("Queries", y); y += 1
panel("timeseries", "Queries per second, by route", "Requests of the query API and MCP (every /v1 route that does not write).", 0, y, 12, 8,
      [(f'sum by (route) (rate(magpie_http_requests_total{{{QUERY_ROUTES}, {SEL}}}[$__rate_interval]))', "{{route}}")], unit="reqps")
panel("timeseries", "Query time p50 / p95 / p99", "Time of the answered queries (2xx) to the head of the answer, all routes together.", 12, y, 12, 8,
      [(f'histogram_quantile({q}, sum by (le) (rate(magpie_http_request_duration_seconds_bucket{{{QUERY_ROUTES}, class="2xx", {SEL}}}[$__rate_interval])))', f"p{int(q*100)}") for q in (0.5, 0.95, 0.99)], unit="s")
y += 8
panel("timeseries", "Query time p95, by route", "The slow 1 in 20 of the answered queries of each route.", 0, y, 12, 8,
      [(f'histogram_quantile(0.95, sum by (le, route) (rate(magpie_http_request_duration_seconds_bucket{{{QUERY_ROUTES}, class="2xx", {SEL}}}[$__rate_interval])))', "{{route}}")], unit="s")
panel("timeseries", "Failed queries per second", "Query requests answered 4xx or 5xx, by route and status. 404: no such trace, span or session (or a tenant with no store).", 12, y, 12, 8,
      [(f'sum by (route, code) (rate(magpie_http_requests_total{{{QUERY_ROUTES}, code=~"4..|5..", {SEL}}}[$__rate_interval]))', "{{route}} {{code}}")], unit="reqps")
y += 8

row("Store and disk", y); y += 1
panel("timeseries", "Spans and traces stored", "What queries see, in the one store (no value with tenants).", 0, y, 8, 8,
      [(f'sum(magpie_store_spans{{{SEL}}})', "spans"), (f'sum(magpie_store_traces{{{SEL}}})', "traces")])
panel("timeseries", "Store and volume", "Bytes of the store (one store), and the free bytes and size of the volume of the data folder, per server (servers may share a volume, so they are not added).", 8, y, 8, 8,
      [(f'sum(magpie_store_disk_bytes{{{SEL}}})', "store"), (f'max by (instance) (magpie_volume_free_bytes{{{SEL}}})', "volume free {{instance}}"), (f'max by (instance) (magpie_volume_size_bytes{{{SEL}}})', "volume size {{instance}}")], unit="bytes")
panel("timeseries", "Segments", "Segments of the span index of the one store. Merges join them in the background.", 16, y, 8, 8,
      [(f'sum(magpie_store_segments{{{SEL}}})', "segments")])
y += 8

row("Tenants and threads", y); y += 1
panel("timeseries", "Tenant stores open", "With tenants: the stores open now and the most that may be open (--max-open-tenants). At the limit the one used longest ago closes; when all are in use, 503.", 0, y, 8, 8,
      [(f'sum(magpie_tenant_stores_open{{{SEL}}})', "open"), (f'max(magpie_tenant_stores_open_limit{{{SEL}}})', "limit")])
panel("timeseries", "Threads and their limit", "Threads that count against the tightest limit of the system, and the line past which no store opens (the limit less the reserve). Near that line, a request for one more tenant store closes the one used longest ago or gets 503 THREADS.", 8, y, 10, 8,
      [(f'max(magpie_thread_limit_used{{{SEL}}})', "used"), (f'max(magpie_thread_limit{{{SEL}}} - magpie_thread_limit_reserve{{{SEL}}})', "no store opens past this"),
       (f'max(magpie_thread_limit{{{SEL}}})', "limit"), (f'max(magpie_threads{{{SEL}}})', "threads of the server")])
panel("gauge", "Thread limit used", "Threads used as a part of the limit less the reserve.", 18, y, 6, 8,
      [(f'max(magpie_thread_limit_used{{{SEL}}} / (magpie_thread_limit{{{SEL}}} - magpie_thread_limit_reserve{{{SEL}}}))', "used")], unit="percentunit",
      extra_defaults={"min": 0, "max": 1, "thresholds": thresholds((None, "green"), (0.75, "orange"), (0.9, "red"))},
      options={"reduceOptions": {"calcs": ["lastNotNull"], "fields": "", "values": False}, "showThresholdLabels": False, "showThresholdMarkers": True})
y += 8

dash = {
    "title": "Magpie server",
    "uid": "magpie-server",
    "description": "magpie-server: is it up, writes in and refused, query times, the store and its disk, tenant stores and threads. Needs magpie-server 0.2.0 or newer (GET /metrics).",
    "tags": ["magpie", "opentelemetry", "traces"],
    "editable": True,
    "graphTooltip": 1,
    "time": {"from": "now-1h", "to": "now"},
    "refresh": "30s",
    "schemaVersion": 41,
    "version": 1,
    "fiscalYearStartMonth": 0,
    "liveNow": False,
    "timezone": "browser",
    "links": [],
    "annotations": {"list": [{"builtIn": 1, "datasource": {"type": "grafana", "uid": "-- Grafana --"}, "enable": True, "hide": True, "iconColor": "rgba(0, 211, 255, 1)", "name": "Annotations & Alerts", "type": "dashboard"}]},
    "templating": {"list": [
        {"name": "datasource", "label": "Prometheus", "type": "datasource", "query": "prometheus", "current": {}, "hide": 0, "refresh": 1, "regex": "", "options": []},
        {"name": "job", "label": "Job", "type": "query", "datasource": DS, "query": {"query": "label_values(magpie_build_info, job)", "refId": "job"}, "definition": "label_values(magpie_build_info, job)",
         "includeAll": True, "multi": True, "current": {}, "refresh": 2, "sort": 1, "hide": 0, "regex": "", "options": []},
        {"name": "instance", "label": "Instance", "type": "query", "datasource": DS, "query": {"query": 'label_values(magpie_build_info{job=~"$job"}, instance)', "refId": "instance"}, "definition": 'label_values(magpie_build_info{job=~"$job"}, instance)',
         "includeAll": True, "multi": True, "current": {}, "refresh": 2, "sort": 1, "hide": 0, "regex": "", "options": []},
    ]},
    "panels": panels,
}
json.dump(dash, open(sys.argv[1], "w"), indent=2)
open(sys.argv[1], "a").write("\n")
print(len([p for p in panels if p["type"] != "row"]), "panels")
