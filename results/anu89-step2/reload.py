#!/usr/bin/env python3
"""ANU-89 step 2: the time of the reader reload on the 1 B load of F137, from its raw file:

    python3 -I results/anu89-step2/reload.py > results/anu89-step2/reload.json

For the span index and the traces index, per tenth of the load: the reload per harness commit, per store commit (a
harness commit holds 2 or 3 store commits, and each reloads both readers once), and per store commit and segment (the
segments as the last store commit of the row left them). Then a straight line through all rows: ms per store commit =
a + b * segments. For the span index also the same cost per 20 segments from 400 to 520 (the step that F140 names).
Counts and times only, no text.
"""
import json
import os
import statistics

HERE = os.path.dirname(os.path.abspath(__file__))
r = json.load(open(os.path.join(HERE, "..", "anu89-1b-aws-2026-12-12", "scale-1b-1k-5a5e3c15adc9.json")))
names = r["commit_parts"]["names"]
rows = r["commit_parts"]["ms_or_count_per_commit"]
col = {n: i for i, n in enumerate(names)}
COMMITS = col["commits (count)"]
H = col["commit as the harness saw it (ms)"]
n = len(rows)
out = {"rows": n}
for what, ms_name, seg_name in [
    ("span index", "span index: reader reload", "span segments after the last commit (count, not a sum)"),
    ("traces index", "traces index: reader reload", "traces segments after the last commit (count, not a sum)"),
]:
    M, S = col[ms_name], col[seg_name]
    tenths = []
    for t in range(10):
        part = rows[t * n // 10:(t + 1) * n // 10]
        commits = sum(x[COMMITS] for x in part)
        ms = sum(x[M] for x in part)
        tenths.append({
            "tenth": t + 1,
            "segments_median": statistics.median(x[S] for x in part),
            "reload_ms_per_harness_commit_mean": round(ms / len(part), 1),
            "reload_ms_per_store_commit_mean": round(ms / commits, 2),
            "reload_us_per_store_commit_and_segment": round(1000 * ms / sum(x[COMMITS] * x[S] for x in part), 1),
            "share_of_the_harness_commit_pct": round(100 * ms / sum(x[H] for x in part), 1),
        })
    xs = [x[S] for x in rows if x[COMMITS]]
    ys = [x[M] / x[COMMITS] for x in rows if x[COMMITS]]
    b, a = statistics.linear_regression(xs, ys)
    out[what] = {"tenths": tenths, "line": {"ms_at_0_segments": round(a, 2), "us_per_segment": round(1000 * b, 1),
                                            "correlation": round(statistics.correlation(xs, ys), 3)}}
    if what == "span index":
        steps = []
        for lo in range(400, 520, 20):
            part = [x for x in rows if lo <= x[S] < lo + 20 and x[COMMITS]]
            steps.append({"segments_from": lo, "segments_below": lo + 20, "rows": len(part),
                          "reload_us_per_store_commit_and_segment":
                              round(1000 * sum(x[M] for x in part) / sum(x[COMMITS] * x[S] for x in part), 1)})
        out[what]["step"] = steps
print(json.dumps(out, indent=1))
