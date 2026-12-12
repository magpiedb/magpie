"""tenants.py <data folder>: data/acme, data/beta, data/gamma (made by gen.py with RUNS=300) become three different tenants: own trace ids, own words."""
import json, sys
for k, t in zip("abc", ("acme", "beta", "gamma")):
    d = f"{sys.argv[1]}/{t}/"; rows = [json.loads(l) for l in open(d + "otlp.jsonl")]; own = lambda i: k * 2 + i[2:]
    for r in rows:
        if r["call"] == "otlp":
            for rs in r["arg"]["resourceSpans"]:
                for s in rs["scopeSpans"][0]["spans"]:
                    s["traceId"] = own(s["traceId"])
                    for a in s["attributes"]:
                        if a["key"] == "gen_ai.output.messages": a["value"]["stringValue"] = a["value"]["stringValue"].replace("refund policy applies", f"refund policy applies to {t}")
        elif r["call"] == "writeScores":
            for s in r["arg"]:
                if s.get("traceId"): s["traceId"] = own(s["traceId"])
        elif r["call"] == "deleteTraces" and "traceIds" in r["arg"]: r["arg"]["traceIds"] = [own(x) for x in r["arg"]["traceIds"]]
    f = lambda v: {a: own(b) if a == "traceId" else f(b) for a, b in v.items()} if isinstance(v, dict) else [f(x) for x in v] if isinstance(v, list) else v
    q = [json.loads(l) for l in open(d + "queries.jsonl")]
    for x in q: x["arg"] = own(x["arg"]) if x["call"] in ("getTrace", "getScores") else f(x["arg"])
    q += [{"call": "count", "arg": {"text": {"phrase": f"applies to {x}"}}} for x in ("acme", "beta", "gamma")]
    for n, l in (("otlp", rows), ("queries", q)): open(d + n + ".jsonl", "w").write("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in l))
