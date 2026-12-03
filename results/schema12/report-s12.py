#!/usr/bin/env python3
"""The table of results/schema12/timed-s12.sh, or no table (fail closed).

    python3 results/schema12/report-s12.py <run folder>

Printed only when every load of plan.txt has one START and one END rc=0 in run.log, exactly one result file, and
every answer ok (Q1..Q8; Q12..Q23 with the extra part for the made-up sets). For each data set and variant against
the default zstd9-b1048576 of the same round: the store bytes, load seconds (with the `-one` merge added), peak
memory, and the median over Q1..Q8 of each query's warm median, as ratios to the default (median over rounds)."""
import glob, json, re, statistics, sys

BASE = ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8"]
EXTRA = ["Q12", "Q13", "Q14", "Q15", "Q16a", "Q16b", "Q17", "Q18", "Q19", "Q20", "Q21a", "Q21b", "Q22", "Q23"]
CONTROL = "zstd9-b1048576"


def oks(v):
    if isinstance(v, dict):
        yield from ([v["ok"]] if "ok" in v else [])
        for x in v.values():
            yield from oks(x)
    elif isinstance(v, list):
        for x in v:
            yield from oks(x)


def main(out):
    problems = []
    try:
        plan = [line.split() for line in open(f"{out}/plan.txt") if line.strip()]
        log = open(f"{out}/run.log").read()
    except OSError as e:
        print(f"NO TABLE: {e}")
        return 1
    res = {}
    for r, v, p in plan:
        name = f"r{r} {v} {p}"
        starts = len(re.findall(rf"^\S+ START {re.escape(name)} ", log, re.M))
        ends = re.findall(rf"^\S+ END rc=(\d+) {re.escape(name)}$", log, re.M)
        if starts != 1 or ends != ["0"]:
            problems.append(f"{name}: {starts} START and END rc={ends or 'none'}")
            continue
        files = glob.glob(f"{out}/round{r}/{v}/{p}/magpie-*.json")
        if len(files) != 1:
            problems.append(f"{name}: {len(files)} result files")
            continue
        try:
            d = json.load(open(files[0]))
            q = d["queries"]
            merge = (d.get("one_segment") or {}).get("merge_seconds", 0.0) or 0.0
            load = float(d["ingest_seconds"]) + float(merge)
            peak = d["peak_rss_bytes"] / 2**20
            disk = int(d["disk_bytes"])
            qmed = statistics.median(statistics.median(q[k]["warm_ms"]) for k in BASE)
        except (OSError, ValueError, KeyError, TypeError, statistics.StatisticsError) as e:
            problems.append(f"{name}: the result file cannot be read ({e!r})")
            continue
        want = BASE + ([] if p.startswith("real-") else EXTRA)
        missing = [k for k in want if k not in q]
        bad = [k for k, x in q.items() if not (isinstance(x, dict) and x.get("ok") is True)]
        if missing or bad or not all(ok is True for ok in oks(d)):
            problems.append(f"{name}: answers not all ok (missing {missing}, not ok {bad})")
            continue
        res[(r, v, p)] = (disk, load, peak, qmed, float(merge))
    if problems:
        print(f"NO TABLE: {len(problems)} problems. No ratio is printed.")
        for x in problems:
            print("  " + x)
        return 1
    print(f"all {len(plan)} planned loads ended with 0 and every answer is ok\n")
    print("| Data set | Variant | Store bytes | Store / default | Load / default | Peak / default | Q1-Q8 median / default | -one merge, s |")
    print("|---|---|---|---|---|---|---|---|")
    rounds = sorted({r for r, _, _ in plan}, key=int)
    variants = list(dict.fromkeys(v for _, v, _ in plan))
    for p in dict.fromkeys(p for _, _, p in plan):
        for v in variants:
            rows = [res[(r, v, p)] for r in rounds]
            ctl = [res[(r, CONTROL, p)] for r in rounds]
            ratio = lambda i: statistics.median(a[i] / c[i] for a, c in zip(rows, ctl))
            span = lambda i: f"{min(a[i] / c[i] for a, c in zip(rows, ctl)):.3f} to {max(a[i] / c[i] for a, c in zip(rows, ctl)):.3f}"
            print(f"| `{p}` | {v} | {statistics.median(a[0] for a in rows):,.0f} | {ratio(0):.4f} | {ratio(1):.3f} ({span(1)}) | "
                  f"{ratio(2):.3f} | {ratio(3):.3f} ({span(3)}) | {statistics.median(a[4] for a in rows):.1f} |")
    print("\nGates (proposed, F71): load <= 1.10, query median <= 1.10, peak <= 1.15, and the store smaller. A sub-ms query ratio moves 5-15% between rounds (bench/AGENTS.md): read the span too.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
