"""Compare process instructions for exactly the same successful lookups."""

import json
import sys
from pathlib import Path

root = Path(sys.argv[1])
profiles = [p["name"] for p in json.loads((root / "summary.json").read_bytes())]
builds = set()
for name in profiles:
    raw = json.loads((root / (name + "-instructions.json")).read_bytes())
    builds.add(raw["sha"])
    if name != raw["dataset"]:
        raise ValueError("dataset mismatch")
    for kind in ["common", "spread", "doc"]:
        rows = [r["instructions"] for r in raw["trials"] if r["trial"] == kind]
        if not rows or any(
            len(t) != 3 or len({len(c) for c in t}) != 1 or not t[0] or len(t[0]) % 3
            for t in rows
        ):
            raise ValueError("missing samples")
        totals = [sum(sum(r[i]) for r in rows) for i in range(3)]
        if min(totals) <= 0:
            raise ValueError("zero totals")
        print(
            name,
            kind,
            sum(len(t[0]) for t in rows),
            *totals,
            *(round(x / totals[0], 3) for x in totals[1:]),
        )
if len(builds) != 1:
    raise ValueError("mixed builds")
