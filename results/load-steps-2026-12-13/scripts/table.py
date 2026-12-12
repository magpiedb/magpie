#!/usr/bin/env python3
"""The tables of the finding from `runs.jsonl`: python3 scripts/table.py runs.jsonl"""
import json, statistics, sys

runs = [json.loads(x) for x in open(sys.argv[1])]
for part in ("steps", "fix", "live"):
    for data in ("real-wildchat", "small"):
        builds = list(dict.fromkeys(b for b in "base p1 p2 p3 p4 p5 p6 new newside groups side".split() if any(r["part"] == part and r["data"] == data and r["build"] == b for r in runs)))
        if builds:
            print(f"== {part}, {data}")
        for b in builds:
            r = [x for x in runs if (x["part"], x["data"], x["build"]) == (part, data, b)]
            t = sorted(x["seconds"] for x in r)
            more = f"  commit p50 {statistics.median(x['commit_ms_p50'] for x in r):.1f} ms, p95 {statistics.median(x['commit_ms_p95'] for x in r):.1f} ms" if part == "live" else ""
            print(f"{b:8} n={len(t)} median {statistics.median(t):6.2f} s  ({t[0]:.2f} to {t[-1]:.2f})  segments {r[0]['segments']}  peak {max((x['peak_rss_bytes'] or 0) for x in r) / 1048576:.0f} MiB{more}")
