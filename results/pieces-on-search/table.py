#!/usr/bin/env python3
"""The tables of F213 (and later findings of this folder) from the count files.

table.py <after folder> <store>[@<variant>] ...     e.g. table.py contains small@-one-x heavy@-one-x small@-x
CASES="a;b": only these cases. WIDE=1: one table, a column for each store, on / off before -> now.

A count file is `<folder>/<data set>-p<0|1><variant>.jsonl`: one line a case, written by the ignored test `cost` of
`crates/core/tests/text_cost.rs` (instructions of one warm call, the engine's own counts, a hash of the filter,
never a text). `base/` is the code before the change. p0: pieces off, p1: pieces on. Variants: `-one` the same data
joined to one segment, `-x` after one more load, none: as the bench loads it."""
import json, os, sys

here = os.path.dirname(os.path.abspath(__file__))


def rows(folder, store):
    try:
        return {r["case"]: r for r in map(json.loads, open(f"{here}/{folder}/{store}.jsonl"))}
    except FileNotFoundError:
        return {}


def m(n):
    return f"{n / 1e6:,.1f} M" if n >= 1e6 else f"{n:,}"


after = sys.argv[1]
only = [c for c in os.environ.get("CASES", "").split(";") if c]
if os.environ.get("WIDE"):
    # One table: a row for each case, a column for each store: on / off before -> now.
    sides = []
    for name in sys.argv[2:]:
        ds, variant = name.split("@") if "@" in name else (name, "")
        sides.append([rows(t, f"{ds}-{p}{variant}") for t in ("base", after) for p in ("p0", "p1")])
    seg = lambda r: next(iter(r.values()))["segments"]
    print("| Case | " + " | ".join(f"`{n.replace('@', '')}` ({seg(d[2])} off, {seg(d[3])} on)" for n, d in zip(sys.argv[2:], sides)) + " |")
    print("|---|" + "---:|" * len(sides))
    for c in sides[0][0]:
        if only and c not in only:
            continue
        cells = []
        for b0, b1, a0, a1 in sides:
            if any(c not in d for d in (b0, b1, a0, a1)):
                cells.append("no such data")
                continue
            assert len({d[c]["answer"] for d in (b0, b1, a0, a1)}) == 1, f"the answers of {c} differ"
            i = lambda d: d[c]["instructions"]
            cells.append(f"{i(b1) / i(b0):.2f} -> {i(a1) / i(a0):.2f}")
        print(f"| {c} | " + " | ".join(cells) + " |")
    sys.exit(0)
for name in sys.argv[2:]:
    ds, variant = name.split("@") if "@" in name else (name, "")
    b0, b1, a0, a1 = [rows(t, f"{ds}-{p}{variant}") for t in ("base", after) for p in ("p0", "p1")]
    seg = lambda r: next(iter(r.values()))["segments"]
    print(f"\n`{ds}{variant}` ({seg(a0)} segments off, {seg(a1)} on)\n")
    print("| Case | off before | off now | on before | on now | on/off before | on/off now |\n|---|---:|---:|---:|---:|---:|---:|")
    for c in b0:
        if (only and c not in only) or any(c not in d for d in (b1, a0, a1)):
            continue
        assert len({d[c]["answer"] for d in (b0, b1, a0, a1)}) == 1, f"the answers of {c} in {name} differ"
        i = lambda d: d[c]["instructions"]
        print(f"| {c} | {m(i(b0))} | {m(i(a0))} | {m(i(b1))} | {m(i(a1))} | {i(b1) / i(b0):.2f} | {i(a1) / i(a0):.2f} |")
