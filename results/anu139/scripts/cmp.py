"""cmp.py <queries.jsonl> <answers of 0.1.0> <answers of the new code> [--http]: every answer must be equal.
--http: first takes out the fields that the new server ADDS to an answer (ANU-100: *AtIso, *CostUsd, costUsd) and counts them. Exit 1 on a difference."""
import json, os, sys, collections
q, a, b = ([json.loads(l) for l in open(f, encoding="utf-8")] for f in sys.argv[1:4])
http = "--http" in sys.argv
added = collections.Counter()

def strip(v):
    if isinstance(v, dict):
        r = {}
        for k, x in v.items():
            if k == "magpie.mapping" and "--more" in sys.argv: added[k] += 1   # the number of the mapping rules (3 in 0.1.0, 4 now), in spans written by each
            elif k.endswith("AtIso") or k.endswith("CostUsd") or k == "costUsd": added[k] += 1
            else: r[k] = strip(x)
        return r
    return [strip(x) for x in v] if isinstance(v, list) else v

def same(x, y):  # 1 and 1.0 are not the same here
    if type(x) is not type(y): return False
    if isinstance(x, dict): return x.keys() == y.keys() and all(same(x[k], y[k]) for k in x)
    if isinstance(x, list): return len(x) == len(y) and all(map(same, x, y))
    return x == y

assert len(q) == len(a) == len(b), (len(q), len(a), len(b))
n, rows, diff, order, kinds = collections.Counter(), 0, [], [], collections.Counter()
for i, (c, x, y) in enumerate(zip(q, a, b)):
    if http:
        y = strip(y)
        if "--more" in sys.argv: x = strip(x)
        if c["call"] in ("export", "exportScores"): x, y = ({**v, "ok": [json.dumps(strip(json.loads(l)), sort_keys=True) for l in v["ok"]]} if "ok" in v else v for v in (x, y))
    n[c["call"]] += 1
    ok = x.get("ok")
    if isinstance(ok, list): rows += len(ok)
    elif isinstance(ok, dict): rows += max((len(v) for v in ok.values() if isinstance(v, list)), default=1)
    if "err" in x: kinds["refused"] += 1
    if ok in ([], 0, None) or (isinstance(ok, dict) and ok.get("count") == 0): kinds["empty"] += 1
    if same(x, y): continue
    if http and x.get("err") == 400 and y.get("err") == 400 and json.loads(y["body"])["error"].startswith(json.loads(x["body"])["error"] + ". For example: {"): kinds["errorTextGotAnExample"] += 1; continue   # D403
    if http and x.get("err") == 400 and "ok" in y and "expected one of `words`, `phrase`, `contains`, `prefix`" in x["body"]: kinds["plainTextTakenNow"] += 1; continue   # D404: "text": "refund"
    if isinstance(ok, list) and isinstance(y.get("ok"), list) and sorted(map(json.dumps, ok)) == sorted(map(json.dumps, y["ok"])): order.append(i)
    else: diff.append(i)
if os.environ.get("BRIEF"): added.clear(); n.clear()
print(json.dumps({"questions": len(q), "equal": len(q) - len(diff) - len(order) - kinds["errorTextGotAnExample"] - kinds["plainTextTakenNow"], "onlyOrder": len(order), "different": len(diff), "rows": rows, **kinds, "byCall": dict(n), **({"addedFields": dict(added)} if added else {})}))
for i in (order + diff)[:int(os.environ.get("SHOW", "6"))]:
    print("--", i, json.dumps(q[i], ensure_ascii=False)[:400]); print("   old", json.dumps(a[i], ensure_ascii=False)[:600]); print("   new", json.dumps(b[i], ensure_ascii=False)[:600])
sys.exit(1 if diff or order else 0)
