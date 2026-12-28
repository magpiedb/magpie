#!/usr/bin/env python3
"""The tables of F205 from the raw counts of this folder: python3 table.py small-before-extra heavy ...
Each file is the output of bench/magpie/examples/reads.rs, warm lines and then the lines of `cold`. `before`: commit
542920d8 with only the counters added; `after`: this change. It stops when two answers to the same read differ."""
import json, sys
from pathlib import Path

HERE = Path(__file__).parent


def rows(name):
    of = {}
    for line in open(HERE / name):
        r = json.loads(line)
        if "read" in r:
            of[r["read"]] = (r.get("answer"), r.get("instructions"), r.get("blocks"))
        elif "requests" in r:
            of["S3: " + r["cold"]] = (None, r["requests"], r["bytes"])
    return of


for arg in sys.argv[1:]:
    data, _, tail = arg.partition("-before-extra")
    files = [f"{data}-{side}{'-before-extra' if '-before-extra' in arg else ''}.{when}.jsonl" for when in ("before", "after") for side in ("off", "on")]
    all_rows = [rows(f) for f in files]
    print(f"\n{arg}\n\n| Read | before, off | before, on | now, off | now, on |\n|---|---|---|---|---|")
    for read in all_rows[0]:
        cells = [r[read] for r in all_rows]
        assert len({c[0] for c in cells}) == 1, f"{arg}, {read}: the answers differ"
        if cells[0][1] is None:
            continue
        s3 = read.startswith("S3: ")
        print(f"| {read} | " + " | ".join(f"{c[1]:.0f} ({c[2] / 1e6:.1f} MB)" if s3 else f"{c[1] / 1e6:.1f} M" + (f" ({c[2]:.0f})" if c[2] else "") for c in cells) + " |")
