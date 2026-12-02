#!/usr/bin/env python3
"""ANU-72 gate 4 (F70): the tables of results/anu72-step3/search-gate4-<set>.json (search-gate4.sh, real_search.rs).
Rough clocks of a busy machine: a direction, not a timed result. Prints markdown.
Usage: search-gate4-table.py"""
import json, os

HERE = os.path.dirname(os.path.abspath(__file__))
SETS = ["real-lmcache-new", "real-wildchat", "real-swe-smith", "small", "real-lmcache", "heavy", "real-swe-smith-full-history"]
runs = {s: json.load(open(os.path.join(HERE, f"search-gate4-{s}.json"))) for s in SETS if os.path.exists(os.path.join(HERE, f"search-gate4-{s}.json"))}
kinds = [k["kind"] for k in next(iter(runs.values()))["kinds"]]
print("| Kind | " + " | ".join(f"`{s}`" for s in runs) + " |")
print("|---" * (len(runs) + 1) + "|")
for i, kind in enumerate(kinds):
    cells = []
    for s, d in runs.items():
        k = d["kinds"][i]
        cells.append(f"{k['count on/off']:.2f} / {k['newest 50 on/off']:.2f}")
    print(f"| {kind} | " + " | ".join(cells) + " |")
print()
print("| Data set | spans | segments | queries | answers not the same | segments answered by the fast search | fell back to the scan | answered by the scan (gate 5) | D tested / answers | reader state after the first query, bytes | at the end, bytes |")
print("|---|---|---|---|---|---|---|---|---|---|---|")
for s, d in runs.items():
    ks = d["kinds"]
    fast = sum(k["segments answered by the fast search"] for k in ks)
    fb = sum(k["segments that fell back to the scan"] for k in ks)
    g5 = sum(k["segments answered by the scan (gate 5)"] for k in ks)
    dt = sum(k["spans tested by D"] for k in ks)
    da = sum(k["of them answers"] for k in ks)
    print(f"| `{s}` | {d['spans']:,} | {d['segments']} | {sum(k['queries'] for k in ks)} | {sum(k['answers not the same'] for k in ks)} | {fast:,} | {fb} | {g5:,} | {dt:,} / {da:,} | {d['reader state bytes after the first query']:,} | {d['reader state bytes at the end']:,} |")
