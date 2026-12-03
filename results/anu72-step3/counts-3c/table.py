#!/usr/bin/env python3
"""ANU-72 gate 3c: the table of the counts of docs/DESIGN-PIECES.md 4.3, before (3b-2) and after (gate 3c), from the
files of counts-3c.sh in this folder. Counts and bytes only. Writes table.json and prints the rows.
The denominators of `small` (data/small/spans.ndjson, counted by a script in F75): 873,324,343 bytes of input and
output text, 90,524 trace hours (trace, started_at div 3,600,000)."""
import json, os

HERE = os.path.dirname(os.path.abspath(__file__))
TEXT, HOURS = 873_324_343, 90_524


def load(name):
    p = os.path.join(HERE, name)
    return json.load(open(p)) if os.path.exists(p) else None


def row(run, tag, w, upserts, hours=None, text=None, extra=None):
    p, r = w["pieces"], w["rebuilds"]
    g = lambda d, k: d.get(k, 0)
    rebuilt_docs = g(r, "documents written by a rebuild: the copy of a committed document") + g(r, "documents written by a rebuild: a pending span, read back by its reference")
    out = {
        "run": run, "code": tag, "upserts": upserts,
        "texts kept": g(p, "texts kept: an upsert sent the text of its one old version again, in its hour of a trace that shares (3.6, gate 3c)"),
        "bytes of the texts kept": g(p, "bytes of the texts kept"),
        "hard cases, row 1": g(p, "hard cases, row 1 (an old version with its piece part known)"),
        "hard cases, row 2": g(p, "hard cases, row 2 (an old version in the index: a pointer term in its own runs)"),
        "trace hours rebuilt (PLAIN after)": g(r, "trace hours rebuilt"),
        "documents written by a rebuild": rebuilt_docs,
        "documents written by a rebuild, per upsert": round(rebuilt_docs / upserts, 4) if upserts else None,
        "largest pending span a rebuild read back (bytes of JSON)": g(r, "the largest pending span that a rebuild read back, in bytes of JSON"),
        "text bytes a rebuild wrote whole": g(r, "bytes put together"),
        "texts written whole because the hour is PLAIN": g(p, "texts written whole because the hour is PLAIN"),
        "their bytes": g(p, "bytes of the texts written whole because the hour is PLAIN"),
        "texts written whole because the trace does not share": g(p, "texts written whole because the trace does not share"),
        "bytes of those": g(p, "bytes of the texts written whole because the trace does not share"),
        "same hash, trial failed": g(p, "texts of an upsert with the hash of the old text, not kept: the trial failed (3.6, point 3)"),
        "same hash, two or more copies": g(p, "texts of an upsert with the hash of an old text, not kept: two or more copies of the span id"),
    }
    if hours:
        out["trace hours"] = hours
        out["share of the trace hours rebuilt"] = round(out["trace hours rebuilt (PLAIN after)"] / hours, 4)
    if text:
        out["share of the text bytes rebuilt whole"] = round(out["text bytes a rebuild wrote whole"] / text, 4)
    out.update(extra or {})
    return out


rows = []
for tag in ["before", "after"]:
    d = load(f"live-small-{tag}.json")
    if d:
        rows.append(row("live, small", tag, d["writer_counts"], d["upserts"], HOURS, TEXT, {"disk_bytes": d["disk_bytes"], "spans": d["spans"]}))
    d = load(f"live-restart-small-{tag}.json")
    if d:
        # a store counts from its open: the counts before the reopen and after it, added
        a, b = d["writer_counts_before_the_reopen"], d["writer_counts"]
        w = {k: {n: a[k].get(n, 0) + b[k].get(n, 0) for n in set(a[k]) | set(b[k]) if n != "the largest pending span that a rebuild read back, in bytes of JSON"} for k in ("pieces", "rebuilds")}
        w["rebuilds"]["the largest pending span that a rebuild read back, in bytes of JSON"] = max(a["rebuilds"].get("the largest pending span that a rebuild read back, in bytes of JSON", 0), b["rebuilds"].get("the largest pending span that a rebuild read back, in bytes of JSON", 0))
        rows.append(row("live, small, a reopen after half of the upserts", tag, w, d["upserts"], HOURS, TEXT, {"disk_bytes": d["disk_bytes"], "spans": d["spans"], "reopened_at_upserts": d["reopened_at_upserts"]}))
    d = load(f"reimport-small-{tag}.json")
    if d:
        for k, p in enumerate(d["passes"]):
            rows.append(row(f"reimport, small, pass {k + 1}{' (a second import: after a reopen)' if k else ''}", tag, p["writer_counts"], d["spans"], HOURS, TEXT, {"disk_bytes": p["disk_bytes"]}))
    for run in ["updates", "soak"]:
        d = load(f"stress-{run}-{tag}.json")
        if d:
            ups = d.get("upserts", 0)
            rows.append(row(f"magpie-stress {run}", tag, d["writer_counts"], ups, d.get("traces_written"), None, {"pass": d.get("pass"), "spans": d.get("spans_stored", d.get("final_spans"))}))
off = load("live-small-off.json")
same = load("same-export-live-small.json")
answers = load("live-small-after-answers.json")
out = {"rows": rows, "live_small_pieces_off_disk_bytes": off and off["disk_bytes"], "same_export_live_small": same, "answers_live_small_after": answers}
json.dump(out, open(os.path.join(HERE, "table.json"), "w"), indent=1)
for r in rows:
    print(json.dumps(r))
print("export:", json.dumps(same)[:400] if same else None)
print("answers:", json.dumps(answers)[:400] if answers else None)
