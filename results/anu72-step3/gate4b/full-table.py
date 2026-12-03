#!/usr/bin/env python3
"""ANU-72 gate 4b, F77: the tables of the full measure from `results/anu72-step3/search-gate4b-full-<set>.json`
(`tests/real_search.rs` `search`, one file for each data set). Rough clocks: a direction only.

Usage: full-table.py [<prefix>, search-gate4b-full when not given: the files results/anu72-step3/<prefix>-<set>.json]  ->  markdown on stdout: one line for each data set, then one row for each kind with the
count on / off of each set ([segments of the direct path, of them stopped for no fuel] where the direct path ran).
The ratios of a data set's line leave out `contains` of several words (gate 5: out of 4b by name, D193).
"""
import json, math, os

HERE = os.path.dirname(os.path.abspath(__file__))
SETS = ["small", "heavy", "real-wildchat", "real-swe-smith", "real-swe-smith-full-history", "real-lmcache", "real-lmcache-new"]
import sys
PREFIX = sys.argv[1] if len(sys.argv) > 1 else "search-gate4b-full"
# A data set with no file (not measured) is left out of the tables, and named.
missing = [s for s in SETS if not os.path.exists(os.path.join(HERE, "..", f"{PREFIX}-{s}.json"))]
SETS = [s for s in SETS if s not in missing]
reports = {s: json.load(open(os.path.join(HERE, "..", f"{PREFIX}-{s}.json"))) for s in SETS}
if missing:
    print(f"Not measured: {', '.join(missing)}.\n")


def gmean(xs):
    xs = [x for x in xs if x > 0 and math.isfinite(x)]
    return math.exp(sum(map(math.log, xs)) / len(xs)) if xs else float("nan")


print("| Data set | spans | segments | queries | answers not the same | kinds over 1.5 (count) | count on / off, all kinds but gate 5 (geometric mean) | newest 50 | count on 4 threads |")
print("|---|---|---|---|---|---|---|---|---|")
for s in SETS:
    r = reports[s]
    every = [k for k in r["kinds"] if k["queries"]]
    ks = [k for k in every if "gate 5" not in k["kind"]]  # the ratios leave out gate 5: out of 4b by name (D193)
    print(f"| `{s}` | {r['spans']:,} | {r['segments']} | {sum(k['queries'] for k in every)} | {sum(k['answers not the same'] for k in every)} "
          f"| {sum(k['count on/off'] > 1.5 for k in ks)} of {len(ks)} | {gmean([k['count on/off'] for k in ks]):.2f} "
          f"| {gmean([k['newest 50 on/off'] for k in ks]):.2f} | {gmean([k['count on 4 threads on/off'] for k in ks]):.2f} |")
print()
print("| Kind (count on / off [direct segments, stopped for no fuel]) | " + " | ".join(f"`{s}`" for s in SETS) + " |")
print("|---" * (len(SETS) + 1) + "|")
names = [k["kind"] for k in reports[SETS[0]]["kinds"]]
for i, name in enumerate(names):
    cells = []
    for s in SETS:
        k = reports[s]["kinds"][i]
        assert k["kind"] == name
        if not k["queries"]:
            cells.append("none")
            continue
        c = f"{k['count on/off']:.2f}"
        d, nf = k["segments answered by the direct path (gate 4b)"], k["direct path stopped: no fuel"]
        if d or nf:
            c += f" [{d}, {nf}]"
        if k["answers not the same"]:
            c += f" **{k['answers not the same']} DIFFER**"
        cells.append(c)
    print(f"| {name} | " + " | ".join(cells) + " |")
