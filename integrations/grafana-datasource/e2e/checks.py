#!/usr/bin/env python3
"""The end-to-end checks: every query type through Grafana (/api/ds/query) against the Magpie API and the sent traces.

    python3 e2e/checks.py   (e2e/run.sh starts everything and sets the variables below)

GRAFANA        Grafana, http://127.0.0.1:<port> (admin/admin)
MAGPIE         magpie-server with keys, as this machine reaches it
MAGPIE_TENANTS magpie-server with tenants (trusted-header), as this machine reaches it
READ_KEY_FILE  a file with the read key of MAGPIE
SUMMARY        the JSON that e2e/traffic.py printed for MAGPIE
SUMMARY_ACME   the same for the tenant acme of MAGPIE_TENANTS

Each check prints OK or FAIL with the two numbers it compared. Exit code 1 when one failed.
"""
import base64
import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request

G = os.environ["GRAFANA"].rstrip("/")
M = os.environ["MAGPIE"].rstrip("/")
MT = os.environ["MAGPIE_TENANTS"].rstrip("/")
KEY = open(os.environ["READ_KEY_FILE"]).read().strip()
S = json.load(open(os.environ["SUMMARY"]))
SA = json.load(open(os.environ["SUMMARY_ACME"]))
DS = {"type": "magpiedb-magpie-datasource", "uid": "magpie"}
FROM, TO = S["from"] - 60_000, S["to"] + 60_000
AUTH = "Basic " + base64.b64encode(b"admin:admin").decode()

failed = 0
passed = 0


def check(name, ok, detail=""):
    global failed, passed
    if ok:
        passed += 1
    else:
        failed += 1
    print(("OK   " if ok else "FAIL ") + name + (": " + detail if detail else ""), flush=True)


def http(url, body=None, headers=None, method=None):
    """(status, JSON answer) of a request; an HTTP error gives its status and body too."""
    h = {"content-type": "application/json", "accept": "application/json"}
    h.update(headers or {})
    req = urllib.request.Request(url, data=None if body is None else json.dumps(body).encode(), headers=h, method=method)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw)
        except ValueError:
            return e.code, raw.decode(errors="replace")


def grafana(path, body=None, method=None):
    return http(G + path, body, {"authorization": AUTH}, method)


def magpie(path, body=None, base=None, tenant=None):
    h = {} if tenant else {"authorization": "Bearer " + KEY}
    if tenant:
        h["x-magpie-tenant"] = tenant
    st, ans = http((base or M) + path, body, h, "POST" if body is not None else "GET")
    if st != 200:
        raise RuntimeError(f"magpie {path}: {st} {ans}")
    return ans


def ds_query(query, interval_ms=60_000, frm=FROM, to=TO, uid="magpie"):
    """The frames of one query through Grafana, or raise with Grafana's error."""
    q = {"refId": "A", "datasource": {"type": DS["type"], "uid": uid}, "intervalMs": interval_ms, "maxDataPoints": 2000}
    q.update(query)
    st, ans = grafana("/api/ds/query", {"from": str(frm), "to": str(to), "queries": [q]})
    res = (ans or {}).get("results", {}).get("A", {}) if isinstance(ans, dict) else {}
    if st != 200 or res.get("error"):
        raise RuntimeError(f"/api/ds/query {query}: {st} {res.get('error') or ans}")
    return res.get("frames", [])


def cols(frame):
    """{field name: values} of a data-plane frame."""
    names = [f["name"] for f in frame["schema"]["fields"]]
    vals = frame.get("data", {}).get("values", [[] for _ in names])
    return dict(zip(names, vals))


def field_cfg(frame, name):
    for f in frame["schema"]["fields"]:
        if f["name"] == name:
            return f.get("config", {})
    return {}


def series(frames):
    """[(labels, values)] of time series frames (the field after the time field)."""
    out = []
    for fr in frames:
        fields = fr["schema"]["fields"]
        vals = fr.get("data", {}).get("values", [])
        for i, f in enumerate(fields):
            if f.get("type") == "number":
                out.append((f.get("labels") or {}, vals[i] if i < len(vals) else []))
    return out


def near(a, b, tol=1e-9):
    return a is not None and b is not None and abs(a - b) <= tol * max(1.0, abs(a), abs(b))


def run(name, fn):
    try:
        fn()
    except Exception as e:  # a check that cannot run is a failed check
        check(name, False, f"{type(e).__name__}: {e}")


# ---------------------------------------------------------------- health ("Save & test")
def health():
    st, a = grafana("/api/datasources/uid/magpie/health")
    msg = a.get("message", "") if isinstance(a, dict) else str(a)
    check("health with the right key", st == 200 and a.get("status") == "OK" and f"{S['traces']} traces, {S['spans']} spans" in msg,
          f"{st} {msg!r}")
    st, a = grafana("/api/datasources/uid/magpie-wrong-key/health")
    msg = a.get("message", "") if isinstance(a, dict) else str(a)
    check("health with a wrong key says the key is refused", st == 400 and "refused the API key (401)" in msg, f"{st} {msg!r}")
    st, a = grafana("/api/datasources/uid/magpie-no-key/health")
    msg = a.get("message", "") if isinstance(a, dict) else str(a)
    check("health with no key says a key is needed", st == 400 and "asks for an API key" in msg, f"{st} {msg!r}")
    st, a = grafana("/api/datasources/uid/magpie-not-magpie/health")
    msg = a.get("message", "") if isinstance(a, dict) else str(a)
    check("health on a server that is not Magpie says so", st == 400 and "not magpie-server" in msg, f"{st} {msg!r}")
    st, a = grafana("/api/datasources/uid/magpie-acme/health")
    msg = a.get("message", "") if isinstance(a, dict) else str(a)
    check("health of a tenant (trusted-header)", st == 200 and "(tenant acme)" in msg and f"{SA['traces']} traces" in msg, f"{st} {msg!r}")


# ---------------------------------------------------------------- search
def search():
    for name, flt in [("model-alpha", {"model": "model-alpha"}), ("text kettle", {"text": {"words": "kettle"}}), ("errors", {"hasError": True})]:
        q = {"queryType": "search", "limit": 1000}
        if "model" in flt:
            q["model"] = flt["model"]
        elif "text" in flt:
            q["text"] = "kettle"
        else:
            q["errorsOnly"] = True
        frames = ds_query(q)
        c = cols(frames[0])
        got = sorted(zip(c["traceId"], c["spanId"]))
        api = magpie("/v1/search", {"filter": dict(flt, **{"from": FROM, "to": TO + 1}), "limit": 1000})
        want = sorted((s["traceId"], s["spanId"]) for s in api["spans"])
        check(f"search {name}: the same spans as POST /v1/search", got == want and len(got) > 0, f"grafana {len(got)} rows, api {len(want)} spans")
        if name == "model-alpha":
            check("search model-alpha: the span count that was sent", len(got) == S["byModel"]["model-alpha"]["spans"],
                  f"{len(got)} vs sent {S['byModel']['model-alpha']['spans']}")
            cost = sum(v or 0 for v in c["cost"])
            check("search model-alpha: the cost that was sent", near(cost, S["byModel"]["model-alpha"]["costNanos"] / 1e9),
                  f"{cost:.9f} vs sent {S['byModel']['model-alpha']['costNanos'] / 1e9:.9f}")
            meta = frames[0]["schema"].get("meta", {})
            check("search: a logs frame (Explore shows logs)", meta.get("preferredVisualisationType") == "logs", json.dumps(meta)[:120])
            links = field_cfg(frames[0], "traceId").get("links", [])
            ok = bool(links) and links[0].get("internal", {}).get("query", {}).get("queryType") == "trace"
            check("search: each row links to its trace", ok, json.dumps(links)[:160])
        if name == "errors":
            check("search errors: the failed spans that were sent", len(got) == S["failedSpans"], f"{len(got)} vs sent {S['failedSpans']}")


# ---------------------------------------------------------------- traces
def traces():
    frames = ds_query({"queryType": "traces", "limit": 1000})
    c = cols(frames[0])
    api = magpie("/v1/traces/find", {"filter": {"from": FROM, "to": TO + 1}, "limit": 1000})
    api_ids = sorted(t["traceId"] for t in api["traces"])
    check("traces: the same traces as POST /v1/traces/find", sorted(c["traceId"]) == api_ids and len(api_ids) == S["traces"],
          f"grafana {len(c['traceId'])}, api {len(api_ids)}, sent {S['traces']}")
    cost = sum(v or 0 for v in c["cost"])
    api_cost = sum(int(t.get("costNanos") or 0) for t in api["traces"]) / 1e9
    check("traces: the cost sum (USD)", near(cost, S["costNanos"] / 1e9) and near(cost, api_cost),
          f"grafana {cost:.9f}, api {api_cost:.9f}, sent {S['costNanos'] / 1e9:.9f}")
    toks = (sum(v or 0 for v in c["inputTokens"]), sum(v or 0 for v in c["outputTokens"]))
    check("traces: the token sums", toks == (S["inputTokens"], S["outputTokens"]), f"{toks} vs sent {(S['inputTokens'], S['outputTokens'])}")
    errs = sum(1 for v in c["status"] if v == "error")
    check("traces: the failed traces", errs == S["failedTraces"], f"{errs} vs sent {S['failedTraces']}")
    by_svc = {}
    for v in c["service"]:
        by_svc[v] = by_svc.get(v, 0) + 1
    want_svc = {k: v["traces"] for k, v in S["byService"].items()}
    check("traces: the service of each trace", by_svc == want_svc, f"{by_svc} vs sent {want_svc}")
    with_models = sum(1 for v in c["models"] if v)
    check("traces: the model of each trace", with_models == S["traces"], f"{with_models} of {S['traces']} rows have a model")
    spans = sum(v or 0 for v in c["spans"])
    check("traces: the span counts", spans == S["spans"], f"{spans} vs sent {S['spans']}")
    links = field_cfg(frames[0], "traceId").get("links", [])
    check("traces: the trace id links to the trace view", bool(links) and links[0].get("internal", {}).get("query", {}).get("queryType") == "trace",
          json.dumps(links)[:160])

    frames = ds_query({"queryType": "traces", "sort": "slowest", "limit": 5})
    c = cols(frames[0])
    check("traces sorted slowest: the slowest trace first", c["traceId"][:1] == [S["slowestTraceId"]],
          f"{c['traceId'][:1]} vs sent {S['slowestTraceId']}")

    frames = ds_query({"queryType": "traces", "errorsOnly": True, "service": "checkout-api", "limit": 1000})
    c = cols(frames[0])
    api = magpie("/v1/traces/find", {"filter": {"from": FROM, "to": TO + 1, "service": "checkout-api", "anySpan": [{"hasError": True}]}, "limit": 1000})
    check("traces failed in checkout-api: as the API", sorted(c["traceId"]) == sorted(t["traceId"] for t in api["traces"]),
          f"grafana {len(c['traceId'])}, api {len(api['traces'])}")


# ---------------------------------------------------------------- trace by id
def trace():
    for tid in (S["traceIds"][0], S["slowestTraceId"]):
        frames = ds_query({"queryType": "trace", "traceId": tid})
        fr = frames[0]
        c = cols(fr)
        api_spans = magpie(f"/v1/traces/{tid}")["spans"]
        meta = fr["schema"].get("meta", {})
        check(f"trace {tid[:8]}: the span count of GET /v1/traces/:id", len(c["spanID"]) == len(api_spans) and len(api_spans) > 0,
              f"grafana {len(c['spanID'])}, api {len(api_spans)}")
        check(f"trace {tid[:8]}: a trace frame (the waterfall)", meta.get("preferredVisualisationType") == "trace", json.dumps(meta)[:100])
        need = {"traceID", "spanID", "parentSpanID", "operationName", "serviceName", "serviceTags", "startTime", "duration", "logs", "tags",
                "statusCode"}
        check(f"trace {tid[:8]}: the fields of the trace view", need <= set(c), f"missing {sorted(need - set(c))}")
        roots = [p for p in c["parentSpanID"] if not p]
        check(f"trace {tid[:8]}: one root span", len(roots) == 1, f"{len(roots)} roots")
        cost = 0.0
        for tags in c["tags"]:
            for t in (json.loads(tags) if isinstance(tags, str) else tags):
                if t["key"] == "cost.usd":
                    cost += float(t["value"])
        api_cost = sum(s.get("cost") or 0 for s in api_spans)
        check(f"trace {tid[:8]}: the cost tags add up to the API's", near(cost, api_cost, 1e-6) and api_cost > 0, f"{cost:.9f} vs {api_cost:.9f}")
    st, ans = grafana("/api/ds/query", {"from": str(FROM), "to": str(TO), "queries": [
        {"refId": "A", "datasource": DS, "queryType": "trace", "traceId": "0" * 32}]})
    err = ans.get("results", {}).get("A", {}).get("error", "") if isinstance(ans, dict) else ""
    check("trace: an unknown id says so", "no trace with this id" in err, f"{st} {err!r}")


# ---------------------------------------------------------------- metrics
def metrics():
    fr = ds_query({"queryType": "metrics", "metric": "cost", "splitBy": "model"}, interval_ms=3_600_000)
    got = {lab.get("model"): sum(v or 0 for v in vals) for lab, vals in series(fr)}
    want = {m: v["costNanos"] / 1e9 for m, v in S["byModel"].items()}
    ok = set(want) <= set(got) and all(near(got[m], want[m]) for m in want) and all(near(got[m], 0) for m in set(got) - set(want))
    check("metrics cost split by model: the sum of each series", ok,
          ", ".join(f"{m} {got.get(m, 0):.6f}/{want.get(m, 0):.6f}" for m in sorted(set(got) | set(want), key=str)))
    api = magpie("/v1/aggregate", {"filter": {"from": FROM, "to": TO + 1}, "groupBy": {"field": "model"}, "metrics": ["costNanos"]})
    api_cost = {r["key"]: int(r["sums"][0]) / 1e9 for r in api["rows"] if r["key"] is not None}
    check("metrics cost split by model: as POST /v1/aggregate", all(near(got.get(m, 0), v) for m, v in api_cost.items()) and api_cost,
          json.dumps({k: round(v, 9) for k, v in api_cost.items()}))
    n_buckets = len(series(fr)[0][1]) if series(fr) else 0
    want_buckets = (TO + 1 - (FROM - FROM % 3_600_000) + 3_600_000 - 1) // 3_600_000
    check("metrics: one point per hour bucket of the range (1h interval)", n_buckets == want_buckets, f"{n_buckets} vs {want_buckets}")

    fr = ds_query({"queryType": "metrics", "metric": "count"})
    total = sum(sum(v or 0 for v in vals) for _, vals in series(fr))
    check("metrics count: all spans", total == S["spans"], f"{total} vs sent {S['spans']}")
    fr = ds_query({"queryType": "metrics", "metric": "errors"})
    total = sum(sum(v or 0 for v in vals) for _, vals in series(fr))
    check("metrics errors: the failed spans", total == S["failedSpans"], f"{total} vs sent {S['failedSpans']}")
    fr = ds_query({"queryType": "metrics", "metric": "inputTokens", "service": "search-api"})
    total = sum(sum(v or 0 for v in vals) for _, vals in series(fr))
    api = magpie("/v1/aggregate", {"filter": {"from": FROM, "to": TO + 1, "service": "search-api"}, "metrics": ["inputTokens"]})
    api_total = sum(int(r["sums"][0]) for r in api["rows"])
    check("metrics input tokens of search-api: as the API", total == api_total and total > 0, f"{total} vs {api_total}")
    fr = ds_query({"queryType": "metrics", "metric": "duration", "percentile": 95, "rootOnly": True}, interval_ms=3_600_000 * 6)
    pts = [v for _, vals in series(fr) for v in vals if v is not None]
    api = magpie("/v1/aggregate", {"filter": {"from": FROM - FROM % 21_600_000, "to": TO + 1, "rootOnly": True},
                                   "groupBy": {"time": {"bucketMs": 21_600_000}}, "percentiles": [{"p": 95, "of": "durationMs"}]})
    api_pts = [r["percentiles"][0] for r in api["rows"] if r["percentiles"][0] is not None]
    check("metrics p95 duration of root spans: as the API", sorted(pts) == sorted(api_pts) and pts, f"{pts} vs {api_pts}")


# ---------------------------------------------------------------- stats
def stats():
    fr = ds_query({"queryType": "stats"})
    c = cols(fr[0])
    one = {k: v[0] for k, v in c.items()}
    api = magpie("/v1/traces/stats", {"query": {"filter": {"from": FROM, "to": TO + 1}}})
    check("stats: traces", one["traces"] == S["traces"] == (api.get("count") or api.get("scanned")), f"{one['traces']} vs sent {S['traces']}")
    check("stats: failed traces", one["failed"] == S["failedTraces"] == api["failed"], f"{one['failed']} vs sent {S['failedTraces']}")
    check("stats: cost", near(one["cost"], S["costNanos"] / 1e9), f"{one['cost']} vs sent {S['costNanos'] / 1e9}")
    check("stats: tokens", (one["inputTokens"], one["outputTokens"]) == (S["inputTokens"], S["outputTokens"]),
          f"{(one['inputTokens'], one['outputTokens'])}")
    check("stats: duration p95 as the API", one["durationP95"] == api.get("durationP95Ms"), f"{one['durationP95']} vs {api.get('durationP95Ms')}")
    bars = cols(fr[1])
    check("stats: the bars over time add up to the traces", sum(bars["traces"]) == S["traces"], f"{sum(bars['traces'])}")


# ---------------------------------------------------------------- template variable values
def values():
    fr = ds_query({"queryType": "values", "field": "model"})
    got = sorted(cols(fr[0])["value"])
    check("variable values of model", got == sorted(S["byModel"]), f"{got}")
    fr = ds_query({"queryType": "values", "attribute": "user.plan"})
    got = sorted(cols(fr[0])["value"])
    check("variable values of the attribute user.plan", got == ["free", "pro"], f"{got}")


# ---------------------------------------------------------------- code mode
def code():
    body = {"filter": {"model": "model-beta"}, "metrics": ["costNanos"]}
    fr = ds_query({"queryType": "metrics", "editorMode": "code", "rawBody": json.dumps(body)}, interval_ms=3_600_000)
    # Code mode gives one series for the count and one per sum, named as the metric.
    cost = 0
    for f in fr:
        for i, fld in enumerate(f["schema"]["fields"]):
            if fld["name"] == "costNanos":
                cost += sum(v or 0 for v in f["data"]["values"][i])
    want = S["byModel"]["model-beta"]["costNanos"]
    check("code mode metrics: the raw body of /v1/aggregate (cost of model-beta, nanos)", cost == want, f"{cost} vs sent {want}")


# ---------------------------------------------------------------- tenants
def tenant():
    fr = ds_query({"queryType": "traces", "limit": 1000}, uid="magpie-acme", frm=SA["from"] - 60_000, to=SA["to"] + 60_000)
    ids = sorted(cols(fr[0])["traceId"])
    api = magpie("/v1/traces/find", {"filter": {"from": SA["from"] - 60_000, "to": SA["to"] + 60_001}, "limit": 1000}, base=MT, tenant="acme")
    check("tenant acme: its traces only", ids == sorted(t["traceId"] for t in api["traces"]) == sorted(SA["traceIds"]),
          f"grafana {len(ids)}, api {len(api['traces'])}, sent {SA['traces']}")


# ---------------------------------------------------------------- alerting
def alerting():
    rel = {"from": 6 * 3600 + 600, "to": 0}
    data = [
        {"refId": "A", "relativeTimeRange": rel, "datasourceUid": "magpie",
         "model": {"refId": "A", "datasource": DS, "queryType": "metrics", "metric": "errors", "intervalMs": 60000, "maxDataPoints": 500}},
        {"refId": "B", "datasourceUid": "__expr__", "model": {"refId": "B", "type": "reduce", "expression": "A", "reducer": "sum",
                                                             "datasource": {"type": "__expr__", "uid": "__expr__"}}},
        {"refId": "C", "datasourceUid": "__expr__", "model": {"refId": "C", "type": "threshold", "expression": "B",
                                                             "conditions": [{"evaluator": {"type": "gt", "params": [0]}}],
                                                             "datasource": {"type": "__expr__", "uid": "__expr__"}}},
    ]
    st, ans = grafana("/api/v1/eval", {"data": data, "condition": "C"})
    try:
        b = ans["results"]["B"]["frames"][0]["data"]["values"][0][0]
        c = ans["results"]["C"]["frames"][0]["data"]["values"][0][0]
    except (KeyError, IndexError, TypeError):
        b = c = None
    check("alert rule preview (POST /api/v1/eval): failed spans of the last 6 h", st == 200 and b == S["failedSpans"] and c == 1,
          f"{st} sum {b} (sent {S['failedSpans']}), condition {c}")

    # The rule that the alert rule editor makes by default: the last 10 minutes, Reduce last. The newest sent trace has
    # a failed tool call a few minutes old: by the time of the check it is in the window or not.
    def failed_spans_in_last_10_min(at):
        return sum(1 for t in S["list"] for x in t["failedSpanStarts"] if at - 600_000 <= x <= at)

    want_before = failed_spans_in_last_10_min(int(time.time() * 1000))
    ui = [dict(data[0], relativeTimeRange={"from": 600, "to": 0}),
          {"refId": "B", "datasourceUid": "__expr__", "model": {"refId": "B", "type": "reduce", "expression": "A", "reducer": "last",
                                                               "datasource": {"type": "__expr__", "uid": "__expr__"}}},
          data[2]]
    st, ans = grafana("/api/v1/eval", {"data": ui, "condition": "C"})
    try:
        b = ans["results"]["B"]["frames"][0]["data"]["values"][0][0]
    except (KeyError, IndexError, TypeError):
        b = None
    want_after = failed_spans_in_last_10_min(int(time.time() * 1000))
    try:
        c = ans["results"]["C"]["frames"][0]["data"]["values"][0][0]
    except (KeyError, IndexError, TypeError):
        c = None
    check("alert rule preview, the editor's default (last 10 min, reduce last): the failed spans of the last 10 minutes, the condition met when some",
          st == 200 and b in (want_before, want_after) and c == (1 if b else 0),
          f"{st} last {b} (sent in the window: {want_before} before the request, {want_after} after), condition {c} {str(ans)[:300] if st != 200 else ''}")

    # The rule that the alert rule editor makes by default, as its editor stores the query: metric failed spans, the
    # last 10 minutes, Reduce Last, Threshold above 0 (Grafana runs it with a 1 s interval). On the tenant "alerts"
    # with a failed span 2 minutes old it must fire: the last value of the series is the failed spans of the range.
    now = int(time.time() * 1000)

    def failed_last_10_min():
        t = int(time.time() * 1000)
        st, api = http(MT + "/v1/aggregate", {"filter": {"from": t - 600_000, "to": t + 1}, "groupBy": "all", "metrics": ["errorCount"]},
                       {"x-magpie-tenant": "alerts"}, "POST")
        if st == 404 and "no data" in str(api):
            return 0  # the tenant has no span yet
        if st != 200:
            raise RuntimeError(f"magpie /v1/aggregate: {st} {api}")
        return sum(int(r["sums"][0]) for r in (api or {}).get("rows", []))

    # The tenant can hold the failed span of an earlier run (the other Grafana version): count first, then wait until
    # the server has committed the new one (it makes new spans searchable at its next commit).
    before = failed_last_10_min()
    sent = subprocess.run([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "traffic.py"), "--url", MT,
                           "--tenant", "alerts", "--traces", "1", "--seed", f"alerts-{now}", "--now-ms", str(now + 3 * 3600 * 1000 - 120_000)],
                          capture_output=True, text=True)
    want, deadline = before, time.time() + 30
    while sent.returncode == 0 and want < before + 1 and time.time() < deadline:
        time.sleep(1)
        want = failed_last_10_min()
    ads = {"type": "magpiedb-magpie-datasource", "uid": "magpie-alerts"}
    rule = [{"refId": "A", "relativeTimeRange": {"from": 600, "to": 0}, "datasourceUid": "magpie-alerts",
             "model": {"refId": "A", "datasource": ads, "queryType": "metrics", "editorMode": "builder", "metric": "errors"}},
            {"refId": "B", "datasourceUid": "__expr__", "model": {"refId": "B", "type": "reduce", "expression": "A", "reducer": "last",
                                                                 "datasource": {"type": "__expr__", "uid": "__expr__"}}},
            data[2]]
    st, ans = grafana("/api/v1/eval", {"data": rule, "condition": "C"})
    try:
        points = len(ans["results"]["A"]["frames"][0]["data"]["values"][0])
        b = ans["results"]["B"]["frames"][0]["data"]["values"][0][0]
        c = ans["results"]["C"]["frames"][0]["data"]["values"][0][0]
    except (KeyError, IndexError, TypeError):
        points = b = c = None
    check("the default alert rule (last 10 min, Reduce Last, above 0) fires on a failed span 2 minutes old",
          sent.returncode == 0 and st == 200 and want == before + 1 and b == want and c == 1,
          f"{st} last {b} (failed spans of the last 10 min by the API: {before} before, {want} after the send), condition {c}, {points} points "
          f"{sent.stderr[-200:] if sent.returncode else ''}{str(ans)[:300] if st != 200 else ''}")

    # An alert split by model (one alert per model): Reduce Last of each series is the cost of that model in the range.
    split = [{"refId": "A", "relativeTimeRange": rel, "datasourceUid": "magpie",
              "model": {"refId": "A", "datasource": DS, "queryType": "metrics", "editorMode": "builder", "metric": "cost", "splitBy": "model"}},
             rule[1], data[2]]
    st, ans = grafana("/api/v1/eval", {"data": split, "condition": "C"})
    got = {}
    try:
        for f in ans["results"]["B"]["frames"]:
            fld = next(x for x in f["schema"]["fields"] if x.get("labels"))
            got[fld["labels"].get("model")] = f["data"]["values"][f["schema"]["fields"].index(fld)][0]
    except (KeyError, IndexError, TypeError, StopIteration):
        pass
    want_cost = {m: v["costNanos"] / 1e9 for m, v in S["byModel"].items()}
    check("alert split by model: Reduce Last of each series is the cost of the model in the range",
          st == 200 and set(got) == set(want_cost) and all(near(got[m], want_cost[m]) for m in want_cost),
          f"{st} {json.dumps({k: round(v, 9) for k, v in got.items() if isinstance(v, (int, float))})} {str(ans)[:300] if st != 200 else ''}")

    # The query as Grafana's rule editor can send it: only its refId (the editor shows metrics, failed spans).
    bare = [{"refId": "A", "relativeTimeRange": rel, "datasourceUid": "magpie", "queryType": "", "model": {"refId": "A"}}, data[1], data[2]]
    st, ans = grafana("/api/v1/eval", {"data": bare, "condition": "C"})
    try:
        b = ans["results"]["B"]["frames"][0]["data"]["values"][0][0]
    except (KeyError, IndexError, TypeError):
        b = None
    check("alert rule preview of an empty query (only the refId): failed spans of the last 6 h", st == 200 and b == S["failedSpans"],
          f"{st} sum {b} (sent {S['failedSpans']}) {str(ans)[:300] if st != 200 else ''}")

    st, folder = grafana("/api/folders", {"uid": "magpie-e2e", "title": "Magpie e2e"})
    rule = {"uid": "magpie-e2e-errors", "title": "Agent errors", "folderUID": "magpie-e2e", "ruleGroup": "magpie", "condition": "C",
            "data": data, "noDataState": "OK", "execErrState": "Error", "for": "0s", "labels": {"team": "agents"},
            "annotations": {"summary": "Failed spans in the last 6 hours"}}
    st, ans = grafana("/api/v1/provisioning/alert-rules", rule)
    check("alert rule saved (provisioning API)", st in (200, 201), f"{st} {str(ans)[:200]}")
    st, ans = grafana("/api/v1/provisioning/folder/magpie-e2e/rule-groups/magpie", None)
    if st == 200 and isinstance(ans, dict):
        ans["interval"] = 10
        grafana("/api/v1/provisioning/folder/magpie-e2e/rule-groups/magpie", ans, method="PUT")
    deadline = time.time() + 90
    state = health_ = err = None
    while time.time() < deadline:
        st, ans = grafana("/api/prometheus/grafana/api/v1/rules")
        for g in (ans or {}).get("data", {}).get("groups", []) if isinstance(ans, dict) else []:
            for r in g.get("rules", []):
                if r.get("name") == "Agent errors":
                    state, health_, err = r.get("state"), r.get("health"), r.get("lastError")
        if health_ == "ok" and state in ("firing", "alerting"):
            break
        time.sleep(3)
    check("alert rule evaluated by Grafana's scheduler: health ok, firing", health_ == "ok" and state in ("firing", "alerting"),
          f"health {health_}, state {state}, error {err!r}")


# ---------------------------------------------------------------- the dashboards
DASHBOARDS = {"magpie-overview": "Magpie — Overview", "magpie-cost": "Magpie — Cost", "magpie-oncall": "Magpie — On-call"}


def rank(vals, p):
    """The nearest-rank percentile of the Magpie API (exact): the value at rank ceil(p/100 * n)."""
    vals = sorted(vals)
    if not vals:
        return None
    return vals[max(1, -(-int(p * len(vals)) // 100)) - 1]


def runs(frm, to, trs=None):
    """The sent traces that start in [frm, to] (Grafana's "to" is inclusive: the plugin asks for to + 1 ms)."""
    return [t for t in (trs or S["list"]) if frm <= t["start"] <= to]


def expect_stats(trs, frm, to):
    n, failed = len(trs), sum(t["failed"] for t in trs)
    cost = sum(t["costNanos"] for t in trs) / 1e9
    tokens = sum(t["inputTokens"] + t["outputTokens"] for t in trs)
    return {"Traces": n, "Failed traces": failed, "Error rate": failed / n if n else None,
            "Duration p95": rank([t["end"] - t["start"] for t in trs], 95), "Duration p50": rank([t["end"] - t["start"] for t in trs], 50),
            "Tokens": tokens, "Cost": cost, "Cost per trace": cost / n if n else None,
            "Cost per 1k tokens": cost / tokens * 1000 if tokens else None, "Traces per minute": n / ((to + 1 - frm) / 60000)}


def by_display(frame):
    """{display name: values} of a frame."""
    names = [(f.get("config") or {}).get("displayNameFromDS") or f["name"] for f in frame["schema"]["fields"]]
    vals = frame.get("data", {}).get("values", [[] for _ in names])
    return dict(zip(names, vals))


def same(a, b):
    if a is None or b is None:
        return a is None and b is None
    return near(float(a), float(b), 1e-6)


def panel_query(t):
    """A panel query as the browser sends it with the default variables: $model on All (*) is no filter; the boxes are
    empty."""
    q = {k: v for k, v in t.items() if k not in ("datasource", "refId")}
    for k in list(q):
        if q[k] == "$model":
            del q[k]
        elif q[k] in ("$service", "$environment", "$search"):
            q[k] = ""
    return q


# The fields of bars that a tile sums and draws as its line, and the number each adds up to (TestDashboardTiles).
LINES = {"Traces per bar": "Traces", "Failed traces per bar": "Failed traces", "Tokens per bar": "Tokens", "Cost per bar": "Cost"}


def panel_name(panel):
    """The title of a panel; a number tile has none (D511): its name is the display name its last override gives."""
    names = [pr["value"] for o in panel.get("fieldConfig", {}).get("overrides", []) for pr in o["properties"] if pr["id"] == "displayName"]
    return panel["title"] or (names[-1] if names else "")


def judge(panel, ref, frames, frm, to):
    """(ok, detail) of the frames of one panel query against the sent traces; None when the panel has no rule here."""
    title, kind = panel_name(panel), panel["type"]
    trs = runs(frm, to)
    want = expect_stats(trs, frm, to)
    first = by_display(frames[0]) if frames else {}
    one = lambda name: (first.get(name) or [None])[0]
    if kind == "stat":
        names = ["Traces", "Failed traces", "Error rate", "Duration p95", "Tokens", "Cost", "Cost per trace", "Cost per 1k tokens", "Traces per minute"]
        got = {n: one(n) for n in names}
        ok = all(same(got[n], want[n]) for n in names)
        if title.startswith("Unit cost"):
            # No traces a day before the sent ones in this store: the earlier range cost nothing, so no change.
            ok = ok and same(one("Cost of the earlier range"), 0) and one("Cost change") is None
        # A tile with a line shows the sum of a field of bars (D506): each such field adds up to the sent
        # number, and the server of this checkout gives them per bar (more than one value: a line).
        bars = {}
        for fr in frames[1:]:
            bars.update(by_display(fr))
        sums = {line: sum(v or 0 for v in bars.get(line, [])) for line in LINES}
        ok = ok and all(len(bars.get(line, [])) > 1 and same(sums[line], want[total]) for line, total in LINES.items())
        # A tile with a line asks for at most its Max data points of bars (statsBars): the server gives no more.
        n = len(bars.get("Traces per bar", []))
        if panel.get("options", {}).get("graphMode", "none") != "none":
            ok = ok and 1 < n <= panel["maxDataPoints"]
        return ok, f"{len(trs)} runs: got {got}, bars {sums} of {n} (max data points {panel.get('maxDataPoints')}), want {want}"
    if kind == "timeseries" and title in ("Error rate", "Error rate, with the alert line"):
        bars = by_display(frames[1]) if len(frames) > 1 else {}
        c, f, r = bars.get("Traces per bar", []), bars.get("Failed traces per bar", []), bars.get("Error rate per bar", [])
        ok = sum(c) == len(trs) and sum(f) == want["Failed traces"] and all(same(x, (b / a) if a else None) for a, b, x in zip(c, f, r))
        return ok, f"{len(c)} bars, runs {sum(c)} failed {sum(f)} (sent {len(trs)}/{want['Failed traces']}), rates {[x for x in r if x]}"
    if kind == "timeseries" and title == "p95 run time":
        p = 95 if ref == "A" else 50
        bucket = 300_000
        exp = {}
        for t in trs:
            exp.setdefault(t["start"] // bucket * bucket, []).append(t["end"] - t["start"])
        tc = cols(frames[0])
        times, vals = tc.get("time", []), [v for k, v in tc.items() if k != "time"][0]
        got = {int(a): v for a, v in zip(times, vals) if v is not None}
        want_p = {k: rank(v, p) for k, v in exp.items()}
        return got == want_p, f"p{p} per 5 min bucket: got {len(got)} buckets, want {len(want_p)}; first got {sorted(got.items())[:3]} want {sorted(want_p.items())[:3]}"
    if title in ("Cost by model", "Cost per hour, by model"):
        got = {labels.get("model"): round(sum(v or 0 for v in vals), 9) for labels, vals in series(frames)}
        exp = {m: round(v["costNanos"] / 1e9, 9) for m, v in S["byModel"].items()}
        return got == exp, f"sums {got}, sent {exp}"
    if title == "Tokens per hour":
        got = sum(sum(v or 0 for v in vals) for _, vals in series(frames))
        exp = sum(t["inputTokens" if ref == "A" else "outputTokens"] for t in trs)
        return got == exp, f"{got} vs sent {exp}"
    if title in ("Failed runs", "Failed runs, newest first"):
        c = cols(frames[0])
        exp = sorted([t for t in trs if t["failed"]], key=lambda t: -t["start"])[:20]
        rows = list(zip(c.get("traceId", []), c.get("name", []), c.get("service", []), c.get("failedStep", []), c.get("error", [])))
        want_rows = [(t["traceId"], t["name"], t["service"], t["failedStep"], t["error"]) for t in exp]
        return rows == want_rows, f"{len(rows)} rows; first {rows[:1]} want {want_rows[:1]}"
    if title == "Slowest runs":
        c = cols(frames[0])
        p95 = want["Duration p95"]
        exp = sorted([t["end"] - t["start"] for t in trs if t["end"] - t["start"] >= p95], reverse=True)[:20]
        got = [int(d) for d in c.get("duration", [])]
        return got == exp, f"durations {got}, want {exp} (p95 {p95})"
    if title == "Most expensive runs":
        c = cols(frames[0])
        cost_of = {t["traceId"]: t["costNanos"] / 1e9 for t in trs}
        got = list(zip(c.get("traceId", []), c.get("cost", [])))
        exp = sorted(cost_of.values(), reverse=True)[:10]
        ok = [round(x, 9) for _, x in got] == [round(x, 9) for x in exp] and all(near(x, cost_of.get(i, -1)) for i, x in got)
        return ok, f"costs {[x for _, x in got]}, want {exp}"
    if title == "Cost by agent":
        c = cols(frames[0])
        total = sum(t["costNanos"] for t in trs)
        got = [(n, int(r), int(i), int(o), round(x, 9), round(pr, 9), round(sh, 9)) for n, r, i, o, x, pr, sh in
               zip(c["name"], c["traces"], c["inputTokens"], c["outputTokens"], c["cost"], c["costPerTrace"], c["shareOfCost"])]
        exp = sorted([(n, a["traces"], a["inputTokens"], a["outputTokens"], round(a["costNanos"] / 1e9, 9),
                       round(a["costNanos"] / 1e9 / a["traces"], 9), round(a["costNanos"] / total, 9)) for n, a in S["byAgent"].items()],
                     key=lambda r: (-r[4], r[0]))
        return got == exp, f"rows {got}, want {exp}"
    if title == "Failures by step":
        c = cols(frames[0])
        got = dict(zip(c.get("name", []), [int(v) for v in c.get("failed spans", [])]))
        exp = {n: v["failed"] for n, v in S["steps"].items() if v["failed"]}
        order = [int(v) for v in c.get("failed spans", [])]
        return got == exp and order == sorted(order, reverse=True), f"{got}, sent {exp}"
    if title == "Slowest steps (p95)":
        c = cols(frames[0])
        got = list(zip(c.get("name", []), [int(v) for v in c.get("spans", [])], c.get("p95 duration", [])))
        exp = sorted([(n, v["spans"], rank(v["durations"], 95)) for n, v in S["steps"].items()], key=lambda r: (-r[2], r[0]))[:10]
        return sorted(got, key=lambda r: (-r[2], r[0])) == exp and [r[2] for r in got] == sorted([r[2] for r in got], reverse=True), f"{got}, want {exp}"
    return None


def dashboards():
    st, ans = grafana("/api/plugins/magpiedb-magpie-datasource/dashboards")
    titles = [d.get("title") for d in ans] if isinstance(ans, list) else []
    check("the plugin includes the three dashboards (data source, Dashboards tab)", all(t in titles for t in DASHBOARDS.values()), f"{st} {titles}")
    variables = []
    for uid, name in DASHBOARDS.items():
        st, ans = grafana(f"/api/dashboards/uid/{uid}")
        check(f"dashboard {name} provisioned", st == 200 and ans["dashboard"]["title"] == name, f"{st}")
        if st != 200:
            continue
        d = ans["dashboard"]
        variables.append([(v["name"], v["type"]) for v in d["templating"]["list"]])
        for p in d["panels"]:
            for t in p.get("targets", []):
                frm, to = FROM, TO
                if p.get("timeFrom") == "15m":
                    to = int(time.time() * 1000)
                    frm = to - 15 * 60_000
                interval = 3_600_000 if p.get("interval") == "1h" else 300_000
                label = f"dashboard {name}: {panel_name(p)} [{t['refId']}]"
                try:
                    # Grafana sends the panel's Max data points (a number tile with a line sets 25: its bars).
                    fr = ds_query({**panel_query(t), "maxDataPoints": p.get("maxDataPoints", 2000)}, interval_ms=interval, frm=frm, to=to)
                    verdict = judge(p, t["refId"], fr, frm, to)
                    if verdict is None:
                        check(label + " has no rule in checks.py", False)
                    else:
                        check(label, verdict[0], verdict[1][:600])
                except Exception as e:
                    check(label, False, str(e)[:300])
    want = [("ds", "datasource"), ("service", "textbox"), ("model", "query"), ("environment", "textbox"), ("search", "textbox")]
    check("the three dashboards have the same variables: data source, service, model, environment, search",
          len(variables) == 3 and all(v == want for v in variables), f"{variables}")
    compare()


def compare():
    """Cost of the dashboard Magpie — Cost, "same range yesterday": the stats query with compareTo 1d, on a tenant that
    has traces a day before too. Both batches are fixed per run (their time comes from SUMMARY), so a second Grafana
    version sends the same spans again (an upsert)."""
    x = S["to"] - 2 * 3600_000
    out = {}
    for name, n, at in (("today", 6, x), ("yesterday", 4, x - 86_400_000)):
        sent = subprocess.run([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "traffic.py"), "--url", MT,
                               "--tenant", "alerts", "--traces", str(n), "--seed", f"compare-{name}", "--now-ms", str(at)],
                              capture_output=True, text=True)
        out[name] = json.loads(sent.stdout) if sent.returncode == 0 else None
    if not out["today"] or not out["yesterday"]:
        check("cost against the same range yesterday (compareTo 1d)", False, f"traffic failed: {out}")
        return
    frm, to = out["today"]["from"] - 60_000, out["today"]["to"] + 60_000
    now_c, was = out["today"]["costNanos"] / 1e9, out["yesterday"]["costNanos"] / 1e9
    got = None
    for _ in range(30):  # the server makes new spans searchable at its next commit
        fr = ds_query({"queryType": "stats", "editorMode": "builder", "compareTo": "1d"}, frm=frm, to=to, uid="magpie-alerts")
        c = by_display(fr[0])
        got = (c["Cost"][0], c["Cost of the earlier range"][0], c["Cost change"][0])
        if same(got[0], now_c) and same(got[1], was):
            break
        time.sleep(1)
    check("cost against the same range yesterday (compareTo 1d): cost, cost a day before, change", got is not None and same(got[0], now_c)
          and same(got[1], was) and same(got[2], (now_c - was) / was), f"got {got}, sent {now_c} and {was}: change {(now_c - was) / was}")


def main():
    st, h = http(G + "/api/health")
    print("grafana", h.get("version") if isinstance(h, dict) else h, flush=True)
    for name, fn in [("health", health), ("search", search), ("traces", traces), ("trace", trace), ("metrics", metrics), ("stats", stats),
                     ("values", values), ("code", code), ("tenant", tenant), ("alerting", alerting), ("dashboards", dashboards)]:
        run(name, fn)
    print(f"checks passed {passed} failed {failed}", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
