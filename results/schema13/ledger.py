"""F80 (schema 13): the ledger of the query checks of each run -> query-checks.json. From the result files of `magpie-bench query`
(and `query-extra`) in the run folder (default /tmp/s13/run, `*-result.json`, from results/schema13/run.sh). For each query: its id,
ok, status and the numbers after `count=` in its note; the note itself only as a sha256 and a length (a note can hold
no needle today, but a ledger keeps no text). Times are left out: they are from a busy machine.
Run: python3 results/schema13/ledger.py [run folder]"""
import glob
import hashlib
import json
import os
import re
import sys

run = sys.argv[1] if len(sys.argv) > 1 else "/tmp/s13/run"
here = os.path.dirname(os.path.abspath(__file__))
rows = []
for path in sorted(glob.glob(os.path.join(run, "*-result.json"))):
    name = os.path.basename(path)[: -len("-result.json")]
    d = json.load(open(path))
    queries = []
    for qid in sorted(d["queries"], key=lambda q: (int(re.match(r"Q(\d+)", q).group(1)), q)):
        q = d["queries"][qid]
        note = q.get("note", "")
        queries.append({
            "query": qid, "ok": q.get("ok"), "status": q.get("status"),
            "counts": [int(c) for c in re.findall(r"count=(\d+)", note)],
            "note_sha256": hashlib.sha256(note.encode()).hexdigest(), "note_bytes": len(note.encode()),
        })
    rows.append({
        "run": name, "profile": d.get("profile"), "variant": d.get("variant"), "pieces": d.get("pieces"),
        "spans": d.get("spans"), "runs_per_query": d.get("runs_per_query"), "runs_per_query_extra": d.get("runs_per_query_extra"),
        "checks": len(queries), "all_ok": all(q["ok"] is True and q["status"] == "ok" for q in queries), "queries": queries,
    })
out = {
    "what": "F80: the query checks of each run of results/schema13/run.sh (results/schema13/ledger.py). Query id, ok, status, the counts of its note; the note as sha256 and length only. No text, no times. Run names: <build base or s13>-<set>-<pieces off/on>; each query once (MAGPIE_BENCH_RUNS=1).",
    "runs": len(rows), "checks": sum(r["checks"] for r in rows), "all_ok": all(r["all_ok"] for r in rows), "by_run": rows,
}
json.dump(out, open(os.path.join(here, "query-checks.json"), "w"), indent=1)
for r in rows:
    print(r["run"], r["checks"], r["all_ok"], r["pieces"], r["runs_per_query"])
print("runs", out["runs"], "checks", out["checks"], "all ok", out["all_ok"])
