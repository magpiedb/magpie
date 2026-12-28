#!/usr/bin/env python3
"""The tables of F206 from the raw counts of this folder: python3 table.py small heavy real-lmcache small-before-extra ...
Each file is the output of bench/magpie/examples/reads.rs, warm lines and then the lines of `cold`. `before`: 0.4.0
(970796d5) with only the counters added; `after`: b09f2f24 (F205); `main`: 2e87311e (F205 and F220). The same stores for
all three, loaded by b09f2f24. It stops when two answers to the same read differ, or when a file lacks a read."""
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
    data, extra = arg.removesuffix("-before-extra"), "-before-extra" if arg.endswith("-before-extra") else ""
    runs = [(when, side) for when in ("before", "after", "main") for side in ("off", "on")]
    all_rows = [rows(f"{data}-{side}{extra}.{when}.jsonl") for when, side in runs]
    assert len({tuple(r) for r in all_rows}) == 1, f"{arg}: not the same reads"
    print(f"\n{arg}: {len(all_rows[0])} reads\n\n| Read | " + " | ".join(f"{when}, {side}" for when, side in runs) + " |\n" + "|---" * 7 + "|")
    for read in all_rows[0]:
        cells = [r[read] for r in all_rows]
        assert len({c[0] for c in cells}) == 1, f"{arg}, {read}: the answers differ"
        if cells[0][1] is None:
            continue
        s3 = read.startswith("S3: ")
        print(f"| {read} | " + " | ".join(f"{c[1]:.0f} ({c[2] / 1e6:.1f} MB)" if s3 else f"{c[1] / 1e6:.1f} M" + (f" ({c[2]:.0f})" if c[2] else "") for c in cells) + " |")
