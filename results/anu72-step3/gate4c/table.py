#!/usr/bin/env python3
"""F-4c: count on / off for each kind, before (gate 4) and after (gate 4c), from search-<before|after>-<set>.json, and
the direct work of one query (candidates tested, to holds, refused by the word check, segments started by the word).
Usage: table.py <set> ...   (in this folder)"""
import json, os, sys

here = os.path.dirname(os.path.abspath(__file__))


def KINDS(report, row):
    """The name of the kind of a query row."""
    return report["kinds"][row["kind"]]["kind"]

for s in sys.argv[1:]:
    b, a = (json.load(open(os.path.join(here, f"search-{w}-{s}.json"))) for w in ("before", "after"))
    print(f"\n## {s}: {a['spans']} spans, {a['segments']} segments")
    print("| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | candidates a query before | after | to holds before | after | refused by the check | segments from the word |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for kb, ka in zip(b["kinds"], a["kinds"]):
        assert kb["kind"] == ka["kind"]
        q = ka["queries"]
        if q == 0:
            continue
        f = lambda x: f"{x:.2f}"
        per = lambda k, key: k.get(key, 0) / max(k["queries"], 1) / 2  # count + newest 50 are the two runs that count
        print(f"| {ka['kind']} | {q} | {f(kb['count on/off'])} | **{f(ka['count on/off'])}** | {f(kb['newest 50 on/off'])} | {f(ka['newest 50 on/off'])} | {f(kb['count on 4 threads on/off'])} | {f(ka['count on 4 threads on/off'])} | {kb['answers not the same']}, {ka['answers not the same']} | "
              f"{kb['candidates tested by the direct path'] / q:.1f} | {ka['candidates tested by the direct path'] / q:.1f} | "
              f"{sum(x['fast'][22] for x in b['queries'] if KINDS(b, x) == kb['kind']) / q:.1f} | {ka['candidates with a pointer tested by holds'] / q:.1f} | "
              f"{ka['candidates with a pointer refused by the word check (gate 4c, D301)'] / q:.1f} | {ka['segments started by the rarest word (gate 4c, D300)'] / q:.1f} |")
