#!/usr/bin/env python3
"""ANU-72 gate 5 step 3: every search kind of gate 6 with pieces off and on, UNTIMED (other jobs ran on the machine:
builds, tests, loads). The ratios are a direction only, never a result; the answers are checked (each against the
oracle of gate 6). Reads the outputs of `magpie-bench g6-kinds` (pieces off: `<dir>/k-<profile>-<tag>-0.json`, on:
`...-1.json`) and writes numbers only: no key, no text and no preview of a data set.

Usage: gate5-step3-untimed.py <dir> <tag> <commit> <out.json> <profile>..."""
import collections, json, sys

d, tag, commit, out, profiles = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5:]
rows = []
for prof in profiles:
    r = [json.load(open(f"{d}/k-{prof}-{tag}-{s}.json")) for s in (0, 1)]
    def agg(run):
        m = collections.defaultdict(lambda: [0.0, 0.0, 0, 0, 0, 0])
        for x in run["results"]:
            k = m[x["kind"]]
            k[0] += x["cold_ms"]
            k[1] += sum(x["warm_ms"]) / len(x["warm_ms"])
            k[2] += x["scan_read_delta_all_runs"][0]
            k[3] += 1
            k[4] += not x["ok"]
            k[5] += "error_len" in x["answer"]
        return m
    a, b = agg(r[0]), agg(r[1])
    for kind in a:
        off, on = a[kind][0] + a[kind][1], b[kind][0] + b[kind][1]
        rows.append({"profile": prof, "kind": kind, "calls": a[kind][3], "calls_that_end_in_an_error": b[kind][5], "wrong_answers_off": a[kind][4], "wrong_answers_on": b[kind][4],
                     "off_cold_plus_warm_ms": round(off, 1), "on_cold_plus_warm_ms": round(on, 1), "on_over_off": round(on / off, 2),
                     "off_warm_ms": round(a[kind][1], 1), "on_warm_ms": round(b[kind][1], 1), "on_over_off_warm": round(b[kind][1] / max(a[kind][1], 1e-9), 2), "texts_read_by_the_scan_on": b[kind][2]})
json.dump({"what": "gate 5 step 3: g6-kinds, pieces off and on", "label": "UNTIMED, busy machine: a direction only, not a result", "commit": commit, "warm_repeats": len(r[0]["results"][0]["warm_ms"]),
           "sum": "for each kind: the cold time plus the mean warm time of each call, added over its calls (8 cases, up to 3 forms)", "rows": rows}, open(out, "w"), indent=1)
bad = [(x["profile"], x["kind"], x["on_over_off"]) for x in rows if x["on_over_off"] > 3]
print(len(rows), "rows; wrong answers:", sum(x["wrong_answers_off"] + x["wrong_answers_on"] for x in rows), "; texts read by the scan (on):", sum(x["texts_read_by_the_scan_on"] for x in rows), "; over 3:", bad)
