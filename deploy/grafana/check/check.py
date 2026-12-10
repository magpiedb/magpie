# Imports the dashboard into Grafana, runs the variable queries and every panel query through Grafana, and checks that
# every metric name of a query exists in Prometheus and that every query gives data (README.md).
#   python3 deploy/grafana/check/check.py deploy/grafana/magpie-server.json
import json, os, re, sys, time, urllib.request, urllib.parse
# As Grafana escapes a value of a multi-value variable for a Prometheus regex: each special character gets two backslashes.
def gesc(v): return re.sub(r"([\\^$*+?.()|{}\[\]])", r"\\\\\1", v)
G = os.environ.get("GRAFANA", "http://127.0.0.1:13000")
P = os.environ.get("PROMETHEUS", "http://127.0.0.1:19090")
# Prometheus as Grafana reaches it (the container network).
P_FROM_GRAFANA = os.environ.get("PROMETHEUS_FROM_GRAFANA", "http://mg-prom:9090")
DASH = sys.argv[1]
def call(url, body=None, method=None):
    r = urllib.request.Request(url, data=None if body is None else json.dumps(body).encode(),
                               headers={"content-type": "application/json"}, method=method)
    with urllib.request.urlopen(r, timeout=30) as a: return json.load(a)
print("grafana", call(G + "/api/health"))
print("prometheus", call(P + "/api/v1/status/buildinfo")["data"]["version"])
uid = "prom"
if not any(d["uid"] == uid for d in call(G + "/api/datasources")):
    call(G + "/api/datasources", {"name": "Prometheus", "type": "prometheus", "uid": "prom", "url": P_FROM_GRAFANA, "access": "proxy",
                                  "jsonData": {"timeInterval": "5s"}})
d = json.load(open(DASH))
imp = call(G + "/api/dashboards/import", {"dashboard": d, "overwrite": True, "inputs": [], "folderUid": ""})
print("import:", {k: imp.get(k) for k in ("imported", "importedUrl", "uid", "slug")})
got = call(G + "/api/dashboards/uid/magpie-server")["dashboard"]
panels = [p for p in got["panels"] if p["type"] != "row"]
print("stored panels:", len(panels), "schemaVersion", got.get("schemaVersion"))
# The variables, as Grafana runs them (label values with a match).
def label_values(label, match):
    q = urllib.parse.urlencode({"match[]": match, "start": int(time.time()) - 3600, "end": int(time.time())})
    return call(G + f"/api/datasources/uid/{uid}/resources/api/v1/label/{label}/values?{q}")["data"]
jobs = label_values("job", "magpie_build_info")
print("variable job:", jobs)
jobre = "(" + "|".join(gesc(j) for j in jobs) + ")"
insts = label_values("instance", f'magpie_build_info{{job=~"{jobre}"}}')
print("variable instance:", insts)
instre = "(" + "|".join(gesc(i) for i in insts) + ")"
assert jobs and insts
names = set(call(P + "/api/v1/label/__name__/values")["data"])
now = int(time.time() * 1000)
bad = 0
for p in panels:
    for t in p["targets"]:
        expr = t["expr"].replace("$job", jobre).replace("$instance", instre)
        metrics = set(re.findall(r'([a-zA-Z_:][a-zA-Z0-9_:]*)\{', expr)) - {"by"}
        missing = sorted(m for m in metrics if m not in names)
        r = call(G + "/api/ds/query", {"from": str(now - 600_000), "to": str(now), "queries": [
            {"refId": "A", "datasource": {"type": "prometheus", "uid": uid}, "expr": expr, "range": True, "intervalMs": 5000, "maxDataPoints": 120}]})
        res = r["results"]["A"]
        vals = []
        for f in res.get("frames", []):
            for col in f.get("data", {}).get("values", [])[1:]:
                vals += [v for v in col if isinstance(v, (int, float))]
        ok = res.get("status") == 200 and not missing and len(vals) > 0
        bad += not ok
        print(("OK  " if ok else "FAIL"), f'{p["title"]} [{t["refId"]}]', f"series={len(res.get('frames', []))} points={len(vals)}",
              f"last={vals[-1]:.4g}" if vals else "", f"missing={missing}" if missing else "", res.get("error", ""))
print("panels", len(panels), "targets", sum(len(p["targets"]) for p in panels), "failed", bad)
sys.exit(1 if bad else 0)
