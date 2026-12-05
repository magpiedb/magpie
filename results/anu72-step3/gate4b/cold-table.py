#!/usr/bin/env python3
"""ANU-72 gate 4b, F77: the cold cases, from `cold-<set>-run<k>.json` (`tests/real_search.rs` `cold`, 3 runs on fresh
copies of the stores; the 12 filters of a short phrase next to a trace id). Median of the runs, us of a query; on / off.
Rough clocks of a busy machine: a direction only.
"""
import json, os, statistics

import sys
# The folder of the cold-<set>-run<k>.json files (this one when not given).
HERE = sys.argv[1] if len(sys.argv) > 1 else os.path.dirname(os.path.abspath(__file__))
ROWS = [
    ("warm", "warm us"),
    ("first pass after a commit and a read-only refresh", "first pass after a read-only refresh us"),
    ("four calls at once (wall time / all counts)", "four calls at once, us a query (wall time / all counts)"),
    ("first pass after a merge (`purge_deleted`)", "first pass after a merge us"),
    ("then warm, after the merge", "then warm us, after the merge"),
    ("first pass after a close and a read-only open", "first pass after a close and an open us"),
]
SETS = ["small", "real-swe-smith"]
runs = {s: [json.load(open(os.path.join(HERE, f"cold-{s}-run{k}.json"))) for k in (1, 2, 3)] for s in SETS}
for s in SETS:
    assert all(r["answers the same"] for r in runs[s]), s
print("| us of a query, median of 3 runs (on / off) | " + " | ".join(f"`{s}` on | off | on / off" for s in SETS) + " |")
print("|---" * (1 + 3 * len(SETS)) + "|")
for name, key in ROWS:
    cells = []
    for s in SETS:
        on = statistics.median(r["COLD_ON"][key] for r in runs[s])
        off = statistics.median(r["COLD_OFF"][key] for r in runs[s])
        cells += [f"{on:.1f}", f"{off:.1f}", f"{on / off:.2f}"]
    print(f"| {name} | " + " | ".join(cells) + " |")
for s in SETS:
    seg = {tuple(r["COLD_ON"]["span segments before and after the merge, and of them new"]) for r in runs[s]}
    print(f"\n`{s}`: span segments before the merge, after it, and new: {', '.join(map(str, *seg)) if len(seg) == 1 else sorted(seg)}; answers the same in all {len(runs[s])} runs")
