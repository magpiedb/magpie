#!/usr/bin/env python3
"""How long the whole test suite of magpiedb takes on the laptop: the sum of the `finished in` lines of each kept log.

    python3 suite-times.py <folder with logs> > suite-times.txt

A log counts when it has the line of tests/model.rs and at least 60 `test result` lines (the suite had 60 to 95 test
binaries in December 2026); a copy of a log (the same times) counts once, with its oldest date. The time is test time,
with no compile time. Other jobs ran next to most of these runs, and a log can hold more than one run."""
import re, statistics, sys
from datetime import date
from pathlib import Path

rows = {}
for f in Path(sys.argv[1]).rglob("*"):
    if not f.is_file() or f.suffix not in (".log", ".txt", ".out") or f.stat().st_size > 50_000_000:
        continue
    t = f.read_text(errors="replace")
    done = [float(s) for s in re.findall(r"^test result: .*finished in ([\d.]+)s", t, re.M)]
    if len(done) >= 60 and "tests/model.rs" in t:
        day = date.fromtimestamp(f.stat().st_mtime)
        rows[tuple(done)] = min(day, rows.get(tuple(done), day))
rows = sorted((day, sum(done) / 60, len(done)) for done, day in rows.items())
m = [r[1] for r in rows]
print(f"{len(rows)} logs, {sum(m) / 60:.1f} h of test time, median {statistics.median(m):.1f} min, smallest {min(m):.1f}, largest {max(m):.1f}")
print("date, minutes, test binaries")
for d, x, n in rows:
    print(d, f"{x:6.1f} {n:4}")
