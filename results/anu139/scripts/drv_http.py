"""drv_http.py <base url> <tenant or -> <in.jsonl> <out.jsonl>: the same calls over the HTTP API of magpie-server."""
import json, sys, time, http.client, urllib.parse
base, tenant, inp, outp = sys.argv[1:5]
u = urllib.parse.urlparse(base)
con = http.client.HTTPConnection(u.hostname, u.port, timeout=120)
H = {"content-type": "application/json", **({"x-magpie-tenant": tenant} if tenant != "-" else {})}

def req(m, p, b=None):
    con.request(m, p, None if b is None else json.dumps(b, ensure_ascii=False).encode(), H)
    r = con.getresponse(); t = r.read().decode()
    return r.status, t

def spans(): return json.loads(req("GET", "/v1/storage")[1])["spans"]
R = {"search": ("/v1/search", "spans"), "searchPage": ("/v1/search", None), "findTraces": ("/v1/traces/find", None), "aggregate": ("/v1/aggregate", "rows"), "aggregateScores": ("/v1/scores/aggregate", "rows"),
     "findSessions": ("/v1/sessions/find", None), "deleteTraces": ("/v1/traces/delete", None), "diffTraces": ("/v1/traces/diff", None), "stats": ("/v1/traces/stats", None), "count": ("/v1/count", "count")}

def ask(call, arg):
    q = urllib.parse.quote
    if call == "otlp": s, t = req("POST", "/v1/traces", arg)
    elif call == "writeScores": s, t = req("POST", "/v1/scores", {"scores": arg})
    elif call == "purgeDeleted": s, t = req("POST", "/v1/purge", {})
    elif call == "commit": time.sleep(.62); return {"ok": None}  # the timer of the server: 0.5 s after the first write
    elif call in R:
        p, k = R[call]; s, t = req("POST", p, {"filter": arg} if call == "count" else arg)
        if s == 200: return {"ok": json.loads(t)[k] if k else json.loads(t)}
    elif call == "getTrace": s, t = req("GET", f"/v1/traces/{q(arg)}")
    elif call == "getScores": s, t = req("GET", f"/v1/traces/{q(arg)}/scores")
    elif call == "getSessionScores": s, t = req("GET", f"/v1/sessions/{q(arg)}/scores")
    elif call == "getSession": s, t = req("GET", f"/v1/sessions/{q(arg)}")
    elif call == "getSpan": s, t = req("GET", f"/v1/traces/{q(arg['traceId'])}/spans/{q(arg['spanId'])}")
    elif call == "traceSpans": s, t = req("GET", f"/v1/traces/{q(arg['traceId'])}/spans?" + urllib.parse.urlencode({k: v for k, v in arg.items() if k != "traceId" and v is not None}))
    elif call in ("export", "exportScores"):
        s, t = req("POST", "/v1/export" if call == "export" else "/v1/export/scores", arg)
        l = [x for x in t.split("\n") if x]
        return {"ok": l if call == "export" else sorted(l)} if s == 200 else {"err": s, "body": t}
    elif call in ("spanCount", "traceCount"): s, t = req("GET", "/v1/storage"); t = json.dumps(json.loads(t)["spans" if call == "spanCount" else "traces"])
    else: raise SystemExit(f"no call {call}")
    return {"ok": json.loads(t)} if s == 200 else {"err": s, "body": t}

bad = 0; wrote = False
with open(outp, "w", encoding="utf-8") as out:
    for line in open(inp, encoding="utf-8"):
        c = json.loads(line); call, arg = c["call"], c.get("arg")
        if c.get("walk"):
            pages, cur = [], None
            for _ in range(200):
                r = ask(call, {**arg, **({"cursor": cur} if cur else {})})
                pages.append(r); cur = r.get("ok", {}).get("nextCursor")
                if not cur: break
            r = {"ok": pages}
        else: r = ask(call, arg)
        if "err" in r and call in ("otlp", "writeScores", "deleteTraces", "purgeDeleted"): bad += 1; print(call, r, file=sys.stderr)
        if call == "otlp" and r.get("ok", {}).get("partialSuccess"): bad += 1; print(r, file=sys.stderr)
        wrote = call in ("otlp", "writeScores", "deleteTraces", "purgeDeleted")
        out.write(json.dumps(r, ensure_ascii=False) + "\n")
if wrote: time.sleep(3)   # the last call was a write: its commit comes by the timer of the server
sys.exit(1 if bad else 0)
