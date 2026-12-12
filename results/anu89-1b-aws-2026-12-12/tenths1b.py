#!/usr/bin/env python3
"""ANU-89 step 1: a `magpie-scale run` load by tenths, and the two win lines.

    python3 -I results/anu89-1b-aws-2026-12-12/tenths1b.py <result.json> [<result.json> ...] > tenths1b.json

For each tenth:
- the load rate: spans/s between the first watchdog sample (every 10 s) at or past each tenth of the spans, the
  rule of `spans_per_s_by_stage` of bench/ec2/scale-summary.mjs (F106 used it);
- the commit as the harness saw it (`commits.all_ms`, one per harness commit of 256 MB raw): median, p95 (nearest
  rank), mean, by tenths of the commits, as `commits_by_tenths` of scale-summary.mjs and tenths.py of F125;
- when the file has `commit_parts` (`magpiedb::testing::COMMIT_TIMES`): the median of each timer per commit, the span
  segments at its end, and the sums of the four counts of the trace-number lookups (ANU-89 step 3).
The win lines (ANU-89, 2026-12-12): rate of the last tenth >= 90% of the first; commit p95 of the last tenth within 15%
of the first. Counts and times only, no text.
"""
import json
import statistics
import sys

LOOKUPS = {
    "ids_looked_up": "trace ids looked up in the traces index during apply (count)",
    "ids_found": "of them, ids found: the trace has a summary (count)",
    "dictionary_lookups": "dictionary lookups of those ids, one per id and traces segment (count)",
    "dictionary_hits": "of them, lookups whose segment has the id in its dictionary (count)",
}


def med(v):
    return round(statistics.median(v), 1) if v else None


def p95(v):  # nearest rank: the value at 95% of the sorted list
    return round(sorted(v)[min(len(v) - 1, int(0.95 * len(v)))], 1) if v else None


def lookups(rows, col):
    if not all(n in col for n in LOOKUPS.values()):
        return None
    s = {k: sum(x[col[n]] for x in rows) for k, n in LOOKUPS.items()}
    s["ids_not_found"] = s["ids_looked_up"] - s["ids_found"]
    s["dictionary_misses"] = s["dictionary_lookups"] - s["dictionary_hits"]
    s["share_of_dictionary_lookups_that_miss"] = round(s["dictionary_misses"] / s["dictionary_lookups"], 4) if s["dictionary_lookups"] else None
    return s


def one(path):
    r = json.load(open(path))
    spans = r["truth"]["spans"]
    samples = r.get("samples", [])

    def at(n):
        return {"spans": 0, "t_s": 0} if n == 0 else next((x for x in samples if x["spans"] >= n), None)

    cuts = [i * spans / 10 for i in range(11)]
    rates = []
    for i in range(10):
        a, b = at(cuts[i]), at(cuts[i + 1])
        rates.append(int((b["spans"] - a["spans"]) / (b["t_s"] - a["t_s"])) if a and b and b["t_s"] > a["t_s"] else None)

    all_ms = r["commits"]["all_ms"]
    n = len(all_ms)
    cp = r.get("commit_parts")
    col = {nm: i for i, nm in enumerate(cp["names"])} if cp else {}
    rows = cp["ms_or_count_per_commit"] if cp else []
    if cp and len(rows) != n:
        raise SystemExit(f"{path}: {len(rows)} rows of commit_parts, {n} commits")
    skip = ("commit as the harness saw it (ms)", "spans written at the commit")
    tenths = []
    for k in range(10):
        lo, hi = k * n // 10, (k + 1) * n // 10
        ms = all_ms[lo:hi]
        t = {"tenth": k + 1, "load_spans_per_s": rates[k], "commits": len(ms), "commit_median_ms": med(ms), "commit_p95_ms": p95(ms),
             "commit_mean_ms": round(sum(ms) / len(ms), 1) if ms else None}
        if cp:
            part = rows[lo:hi]
            t["spans_at_end"] = part[-1][col["spans written at the commit"]]
            t["span_segments_at_end"] = part[-1][col["span segments after the last commit (count, not a sum)"]]
            t["traces_segments_at_end"] = part[-1][col["traces segments after the last commit (count, not a sum)"]]
            t["lookups"] = lookups(part, col)
            t["median_per_commit"] = {nm: med([x[i] for x in part]) for nm, i in col.items() if nm not in skip and "not a sum" not in nm}
        tenths.append(t)

    first, last = tenths[0], tenths[-1]
    rate_ratio = round(last["load_spans_per_s"] / first["load_spans_per_s"], 3) if first["load_spans_per_s"] and last["load_spans_per_s"] else None
    p95_ratio = round(last["commit_p95_ms"] / first["commit_p95_ms"], 3) if first["commit_p95_ms"] and last["commit_p95_ms"] else None
    return {
        "file": path.rsplit("/", 1)[-1],
        "ok": r.get("ok"),
        "spans": spans,
        "traces": r["truth"]["traces"],
        "commits": n,
        "ingest_seconds": round(r["ingest_seconds"], 1),
        "ingest_spans_per_sec": int(r["ingest_spans_per_sec"]),
        "segments_at_end": r.get("segments"),
        "queries_ok": all(q.get("ok") for q in r.get("queries", {}).values()),
        "query_count": len(r.get("queries", {})),
        "counts_ok": (r.get("counts") or {}).get("ok"),
        "win_lines": {
            "rate_last_over_first": rate_ratio,
            "rate_win": None if rate_ratio is None else rate_ratio >= 0.90,
            "commit_p95_last_over_first": p95_ratio,
            "commit_p95_win": None if p95_ratio is None else p95_ratio <= 1.15,
        },
        "lookups_total": lookups(rows, col) if cp else None,
        "tenths": tenths,
    }


print(json.dumps([one(p) for p in sys.argv[1:]], indent=1))
