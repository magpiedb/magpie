#!/usr/bin/env python3
"""F-4c: count on / off for each kind, before (gate 4) and after (gate 4c), from search-<before|after>-<set>.json, and
the direct work of the EXERCISE of one query (candidates tested, to holds, refused by the word check, segments started
by the word): the harness counts around every call it makes for a query (5 first calls, one for each page of 20 it
walks, 9 timed calls; 3 for the kind of gate 5), so these are totals over those calls, divided by the queries of the
kind; the column "calls" gives the mean public calls of one exercise. NOT the work of one count call (review of
c3e9281, finding 3). Usage: [WAYS="before after"] table.py <set> ...   (in this folder; part 2: WAYS="part1 d302")"""
import json, os, sys

here = os.path.dirname(os.path.abspath(__file__))


def KINDS(report, row):
    """The name of the kind of a query row."""
    return report["kinds"][row["kind"]]["kind"]


def CALLS(row):
    """The public calls of the exercise of one query (tests/real_search.rs `run`): 5 first calls, its pages, and
    3 timed runs of 3 calls (1 run for the kind of gate 5, number 8)."""
    return 5 + row["pages"] + (3 if row["kind"] == 8 else 9)

for s in sys.argv[1:]:
    b, a = (json.load(open(os.path.join(here, f"search-{w}-{s}.json"))) for w in os.environ.get("WAYS", "before after").split())
    print(f"\n## {s}: {a['spans']} spans, {a['segments']} segments")
    print("| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for kb, ka in zip(b["kinds"], a["kinds"]):
        assert kb["kind"] == ka["kind"]
        q = ka["queries"]
        if q == 0:
            continue
        f = lambda x: f"{x:.2f}"
        per = lambda k, key: k.get(key, 0) / max(k["queries"], 1) / 2  # count + newest 50 are the two runs that count
        calls = sum(CALLS(x) for x in a["queries"] if KINDS(a, x) == ka["kind"]) / q
        print(f"| {ka['kind']} | {q} | {f(kb['count on/off'])} | **{f(ka['count on/off'])}** | {f(kb['newest 50 on/off'])} | {f(ka['newest 50 on/off'])} | {f(kb['count on 4 threads on/off'])} | {f(ka['count on 4 threads on/off'])} | {kb['answers not the same']}, {ka['answers not the same']} | {calls:.1f} | "
              f"{kb['candidates tested by the direct path'] / q:.1f} | {ka['candidates tested by the direct path'] / q:.1f} | "
              f"{sum(x['fast'][22] for x in b['queries'] if KINDS(b, x) == kb['kind']) / q:.1f} | {ka['candidates with a pointer tested by holds'] / q:.1f} | "
              f"{ka['candidates with a pointer refused by the word check (gate 4c, D301)'] / q:.1f} | {ka['segments started by the rarest word (gate 4c, D300)'] / q:.1f} |")
