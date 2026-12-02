#!/usr/bin/env python3
"""The table of the timed run of ANU-80 (results/anu80/timed.sh), or no table.

    python3 results/anu80/report.py <run folder>

FAIL CLOSED: the table (load seconds and peak memory, old and new, the median of the ratios new/old over the
rounds) is printed only when EVERY load of `plan.txt` has, in `run.log`, a START and an END with rc=0, exactly one
result file in its folder, and every answer of that file ok, with each of the 22 queries there. Else the report
names each problem, prints no ratio, and exits 1."""
import glob, json, re, statistics, sys

QUERIES = ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8", "Q12", "Q13", "Q14", "Q15", "Q16a", "Q16b", "Q17", "Q18", "Q19", "Q20", "Q21a", "Q21b", "Q22", "Q23"]


def oks(v):
    """Every value under a key `ok` in a result file."""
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
    if not plan:
        problems.append("plan.txt lists no load")
    results = {}
    for r, who, profile, case in plan:
        name = f"r{r} {who} {profile} {case}"
        starts = len(re.findall(rf"^\S+ START {re.escape(name)} ", log, re.M))
        ends = re.findall(rf"^\S+ END rc=(\d+) {re.escape(name)}$", log, re.M)
        if starts != 1 or ends != ["0"]:
            problems.append(f"{name}: {starts} START and END rc={ends or 'none'} in run.log (wanted 1 START and one END rc=0)")
            continue
        files = glob.glob(f"{out}/round{r}/{who}/{profile}-{case}/magpie-*.json")
        if len(files) != 1:
            problems.append(f"{name}: {len(files)} result files (wanted 1)")
            continue
        try:
            d = json.load(open(files[0]))
            queries = d["queries"]
            secs, peak = float(d["ingest_seconds"]), d["peak_rss_bytes"] / 2**20
        except (OSError, ValueError, KeyError, TypeError) as e:
            problems.append(f"{name}: the result file cannot be read ({e!r})")
            continue
        missing = [q for q in QUERIES if q not in queries]
        bad = [k for k, v in queries.items() if not (isinstance(v, dict) and v.get("ok") is True)]
        if missing or bad or not all(ok is True for ok in oks(d)) or "extra" not in d:
            problems.append(f"{name}: answers not all ok (missing {missing}, not ok {bad}, extra part {'extra' in d})")
            continue
        results[(r, who, profile, case)] = (secs, peak)
    if problems:
        print(f"NO TABLE: {len(problems)} of the {len(plan)} planned loads are not good. No ratio is printed.")
        for p in problems:
            print("  " + p)
        return 1
    print(f"all {len(plan)} planned loads ended with 0 and every answer is ok\n")
    print("| Data set | Case | Rounds | Old, s | New, s | New / old, s | Old peak, MiB | New peak, MiB | New / old, peak |")
    print("|---|---|---|---|---|---|---|---|---|")
    span = lambda xs, f: f"{min(xs):{f}} to {max(xs):{f}}"
    ratio = lambda xs: f"{statistics.median(xs):.3f} ({min(xs):.3f} to {max(xs):.3f})"
    for profile in ["small", "heavy"]:
        for case in ["off-os", "cut"]:
            rounds = sorted({r for r, _, p, c in plan if (p, c) == (profile, case)}, key=int)
            if not rounds:
                continue
            old = [results[(r, "old", profile, case)] for r in rounds]
            new = [results[(r, "new", profile, case)] for r in rounds]
            print(f"| `{profile}` | {case} | {len(rounds)} | {span([o[0] for o in old], '.2f')} | {span([n[0] for n in new], '.2f')} | "
                  f"{ratio([n[0] / o[0] for o, n in zip(old, new)])} | {span([o[1] for o in old], ',.0f')} | {span([n[1] for n in new], ',.0f')} | "
                  f"{ratio([n[1] / o[1] for o, n in zip(old, new)])} |")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
