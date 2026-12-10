#!/usr/bin/env python3
"""Checks crates/server/prices/default.json (README.md next to it): every price has a source and a checked day, and
lists the prices not read again for --days days. --compare <file>: the differences with another table. No network."""
import argparse
import datetime
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent


def entries(table):
    for model, v in table["perMillionTokens"].items():
        for e in v if isinstance(v, list) else [v]:
            yield model, e


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--file", default=str(HERE / "default.json"))
    ap.add_argument("--days", type=int, default=30)
    ap.add_argument("--compare")
    a = ap.parse_args()
    table = json.loads(pathlib.Path(a.file).read_text())
    today = datetime.date.today()
    bad, old = [], {}
    for model, e in entries(table):
        if not e.get("source", "").startswith("https://") or "checked" not in e:
            bad.append(model)
            continue
        age = (today - datetime.date.fromisoformat(e["checked"])).days
        if age > a.days:
            old.setdefault(e["source"], []).append(f"{model} ({age} days)")
    for m in bad:
        print(f"NO SOURCE OR NO CHECKED DAY: {m}")
    for src, models in sorted(old.items()):
        print(f"read again: {src}\n  " + ", ".join(models))
    if a.compare:
        other = json.loads(pathlib.Path(a.compare).read_text())["perMillionTokens"]
        mine = table["perMillionTokens"]
        for m in sorted(set(mine) | set(other)):
            x, y = mine.get(m), other.get(m)
            strip = lambda v: None if v is None else [{k: w for k, w in e.items() if k not in ("source", "checked")} for e in (v if isinstance(v, list) else [v])]
            if strip(x) != strip(y):
                print(f"differs: {m}\n  here:  {json.dumps(strip(x))}\n  there: {json.dumps(strip(y))}")
    n = sum(1 for _ in entries(table))
    print(f"{n} prices of {len(table['perMillionTokens'])} models; {len(bad)} with no source; {sum(map(len, old.values()))} older than {a.days} days")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
