#!/usr/bin/env python3
"""The table of the timed loads of change 3b-2 (results/anu72-step3/timed-3b2.sh), or no table.

    python3 results/anu72-step3/report-3b2.py <run folder>

FAIL CLOSED: the table (load seconds and peak memory, pieces off and on, the median of the ratios on/off over the
rounds) is printed only when EVERY load of plan.txt has, in run.log, one START and one END with rc=0, an
ingest.json whose `pieces` is the mode of the load, the same span count as every other load of its data set, and,
for round 3, an answers.json with every answer ok (Q1..Q8; for the made-up sets also Q12..Q23). Else the report
names each problem, prints no ratio and exits 1."""
import json, re, statistics, sys

BASE = ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8"]
EXTRA = ["Q12", "Q13", "Q14", "Q15", "Q16a", "Q16b", "Q17", "Q18", "Q19", "Q20", "Q21a", "Q21b", "Q22", "Q23"]
SETS = ["small", "heavy", "real-lmcache"]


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
    if not plan:
        problems.append("plan.txt lists no load")
    results, spans = {}, {}
    for r, mode, profile in plan:
        name = f"r{r} {mode} {profile}"
        starts = len(re.findall(rf"^\S+ START {re.escape(name)} ", log, re.M))
        ends = re.findall(rf"^\S+ END rc=(\d+) {re.escape(name)}$", log, re.M)
        if starts != 1 or ends != ["0"]:
            problems.append(f"{name}: {starts} START and END rc={ends or 'none'} (wanted 1 START and one END rc=0)")
            continue
        try:
            d = json.load(open(f"{out}/round{r}/{mode}/{profile}/ingest.json"))
            secs, peak, n = float(d["ingest_seconds"]), d["peak_rss_bytes"] / 2**20, int(d["spans"])
        except (OSError, ValueError, KeyError, TypeError) as e:
            problems.append(f"{name}: the ingest file cannot be read ({e!r})")
            continue
        if bool(d.get("pieces")) != (mode == "on"):
            problems.append(f"{name}: the ingest file says pieces={d.get('pieces')!r}")
            continue
        spans.setdefault(profile, set()).add(n)
        if r == "3":
            try:
                a = json.load(open(f"{out}/round{r}/{mode}/{profile}/answers.json"))
                queries = a["queries"]
            except (OSError, ValueError, KeyError, TypeError) as e:
                problems.append(f"{name}: no answers ({e!r})")
                continue
            want = BASE + ([] if profile.startswith("real-") else EXTRA)
            missing = [q for q in want if q not in queries]
            bad = [k for k, v in queries.items() if not (isinstance(v, dict) and v.get("ok") is True)]
            if missing or bad or not all(ok is True for ok in oks(a)):
                problems.append(f"{name}: answers not all ok (missing {missing}, not ok {bad})")
                continue
        results[(r, mode, profile)] = (secs, peak)
    for profile, counts in spans.items():
        if len(counts) != 1:
            problems.append(f"{profile}: the loads stored different span counts {sorted(counts)}")
    if problems:
        print(f"NO TABLE: {len(problems)} problems in the {len(plan)} planned loads. No ratio is printed.")
        for p in problems:
            print("  " + p)
        return 1
    print(f"all {len(plan)} planned loads ended with 0, each data set stored the same spans in every load, and every answer of round 3 is ok\n")
    print("| Data set | Spans | Rounds | Off, s | On, s | On / off, s | Off peak, MiB | On peak, MiB | On / off, peak |")
    print("|---|---|---|---|---|---|---|---|---|")
    span = lambda xs, f: f"{min(xs):{f}} to {max(xs):{f}}"
    ratio = lambda xs: f"{statistics.median(xs):.3f} ({min(xs):.3f} to {max(xs):.3f})"
    for profile in SETS:
        rounds = sorted({r for r, _, p in plan if p == profile}, key=int)
        if not rounds:
            continue
        off = [results[(r, "off", profile)] for r in rounds]
        on = [results[(r, "on", profile)] for r in rounds]
        print(f"| `{profile}` | {next(iter(spans[profile])):,} | {len(rounds)} | {span([o[0] for o in off], '.2f')} | {span([n[0] for n in on], '.2f')} | "
              f"{ratio([n[0] / o[0] for o, n in zip(off, on)])} | {span([o[1] for o in off], ',.0f')} | {span([n[1] for n in on], ',.0f')} | "
              f"{ratio([n[1] / o[1] for o, n in zip(off, on)])} |")
    print("\nStop rule (design, change 3b-2): a load more than 20% slower (on/off > 1.20) or peak memory more than 25% up (> 1.25).")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
