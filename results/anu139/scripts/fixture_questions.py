"""fixture_questions.py <queries.jsonl> <answers of 0.1.0 to them> <out>: a short list of every kind of question, most of them with rows."""
import json, random, sys, collections
r = random.Random(3)
q = [json.loads(l) for l in open(sys.argv[1], encoding="utf-8")]
a = [json.loads(l) for l in open(sys.argv[2], encoding="utf-8")]
by = collections.defaultdict(lambda: ([], []))
for x, y in zip(q, a):
    ok = y.get("ok"); none = ok in (0, [], None) or (isinstance(ok, dict) and ok.get("count") == 0) or "err" in y
    by[x["call"]][none].append(x)
keep = {"count": 130, "search": 50, "findTraces": 60, "aggregate": 55, "aggregateScores": 22, "findSessions": 6, "getSession": 4, "getSessionScores": 3, "getTrace": 5, "getScores": 6, "traceSpans": 6, "getSpan": 6, "spanCount": 1, "traceCount": 1, "exportScores": 1}
out = []
for k, n in keep.items():
    full, empty = ([x for x in l if not x.get("walk")] for l in by[k])
    pick = r.sample(full, min(len(full), n - n // 8)); pick += r.sample(empty, min(len(empty), n // 8))
    for x in pick:
        a = x["arg"]
        if isinstance(a, dict) and (a.get("limit") or 0) > 8: a["limit"] = r.choice([3, 8])
        if k == "aggregate" and "limit" not in a: a["limit"] = 9
        if k == "findTraces" and a.get("previewChars", 0) > 201: a["previewChars"] = 201
    out += pick
for k in ("searchPage", "findTraces", "findSessions"):
    for x in sum(by[k], []):
        if x.get("walk"): x["arg"]["limit"] = 2 if k == "findSessions" else 9; out.append(x)
out.append({"call": "export", "arg": {}})
open(sys.argv[3], "w", encoding="utf-8").write("".join(json.dumps(x, ensure_ascii=False, separators=(",", ":")) + "\n" for x in out))
print(len(out), dict(collections.Counter(x["call"] for x in out)))
