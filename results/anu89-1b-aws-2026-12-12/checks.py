#!/usr/bin/env python3
"""ANU-89 step 1, the numbers of F-NEW-1 that the review of 7a56fd29 asked to recompute, from the raw files:

    python3 -I results/anu89-1b-aws-2026-12-12/checks.py > results/anu89-1b-aws-2026-12-12/checks.json

1. the slow commits of the last tenth (at or over its p95) against the others: the work in their rows (spans written,
   store commits, trace ids looked up, writes applied, merge rule calls) and the time of each part, per row and per
   1,000 spans; and over the whole load, the harness commit by the number of store commits in its row;
2. the traces segments per harness commit (all rows, and at the ten tenth ends);
3. the commits written during the perf records (perf-1b-1k.notes: from "start at A spans" to "records done at B
   spans", and to "reports done at C spans"), and the last tenth's p95 without them;
4. the peak memory (time -v, KiB; the harness's peak_rss_mb, MiB), the store bytes, the memory of the machine;
5. the growth of the span merge rule, by medians and by means.
Counts and times only, no text.
"""
import json
import os
import re
import statistics

HERE = os.path.dirname(os.path.abspath(__file__))
C = "5a5e3c15adc9"
r = json.load(open(os.path.join(HERE, f"scale-1b-1k-{C}.json")))
names = r["commit_parts"]["names"]
rows = r["commit_parts"]["ms_or_count_per_commit"]
col = {n: i for i, n in enumerate(names)}
H = col["commit as the harness saw it (ms)"]
SP = col["spans written at the commit"]
n = len(rows)
spans = [rows[i][SP] - (rows[i - 1][SP] if i else 0) for i in range(n)]


def p95(v):
    v = sorted(v)
    return round(v[min(len(v) - 1, int(0.95 * len(v)))], 1)


def mean(v):
    return round(statistics.mean(v), 1) if v else None


tenth = lambda k: range(k * n // 10, (k + 1) * n // 10)

# 1. the slow commits of the last tenth
last = list(tenth(9))
cut = p95([rows[i][H] for i in last])
slow = [i for i in last if rows[i][H] >= cut]
rest = [i for i in last if rows[i][H] < cut]
work = {
    "spans written in the row": lambda i: spans[i],
    "store commits": lambda i: rows[i][col["commits (count)"]],
    "trace ids looked up": lambda i: rows[i][col["trace ids looked up in the traces index during apply (count)"]],
    "writes applied": lambda i: rows[i][col["writes applied (count)"]],
    "span merge rule calls": lambda i: rows[i][col["span index merge rule: calls (count)"]],
}
times = [nm for nm in names if "(count" not in nm and nm != "spans written at the commit"]
part1 = {
    "p95_ms": cut,
    "slow_commits": len(slow),
    "other_commits": len(rest),
    "work_mean_per_row": {k: {"slow": mean([f(i) for i in slow]), "others": mean([f(i) for i in rest])} for k, f in work.items()},
    "ms_mean_per_row": {nm: {"slow": mean([rows[i][col[nm]] for i in slow]), "others": mean([rows[i][col[nm]] for i in rest])} for nm in times},
    "ms_per_1000_spans": {nm: {"slow": round(sum(rows[i][col[nm]] for i in slow) / sum(spans[i] for i in slow) * 1000, 2),
                               "others": round(sum(rows[i][col[nm]] for i in rest) / sum(spans[i] for i in rest) * 1000, 2)} for nm in times},
}
# the harness commit by the store commits in its row, by tenth
by_commits = []
for k in range(10):
    t = list(tenth(k))
    groups = {}
    for i in t:
        groups.setdefault(int(rows[i][col["commits (count)"]]), []).append(i)
    by_commits.append({"tenth": k + 1, "groups": {str(c): {"rows": len(v), "spans_mean": mean([spans[i] for i in v]),
                                                          "commit_median_ms": round(statistics.median([rows[i][H] for i in v]), 1), "commit_p95_ms": p95([rows[i][H] for i in v])}
                                                  for c, v in sorted(groups.items())}})
part1["harness_commit_by_store_commits_in_the_row"] = by_commits
part1["store_commits_total"] = int(sum(x[col["commits (count)"]] for x in rows))
part1["rows_with_3_store_commits_total"] = sum(1 for x in rows if x[col["commits (count)"]] == 3)
# spans in a row of 256 MiB of text: the spread by tenth (the span size of the generator swings, gen.rs "size controller")
# the text bytes per span over each 10 M spans (watchdog samples, every 10 s; raw_gb is GiB)
smp = r["samples"]
at = lambda k: next(x for x in smp if x["spans"] >= k)
per10 = []
for k in range(1, 101):
    a, b = (at((k - 1) * 10_000_000) if k > 1 else {"spans": 0, "raw_gb": 0}), at(k * 10_000_000)
    per10.append((b["raw_gb"] - a["raw_gb"]) * 2**30 / (b["spans"] - a["spans"]))
part1["text_bytes_per_span_per_10m_spans"] = {"min": round(min(per10), 1), "max": round(max(per10), 1),
                                              "largest_gap_from_1000_pct": round(max(abs(x - 1000) for x in per10) / 10, 2)}
part1["spans_per_row_min_median_max_by_tenth"] = [[min(spans[i] for i in tenth(k)), int(statistics.median([spans[i] for i in tenth(k)])), max(spans[i] for i in tenth(k))] for k in range(10)]

# 2. traces segments per harness commit
TS = col["traces segments after the last commit (count, not a sum)"]
part2 = {"all_rows_min": min(x[TS] for x in rows), "all_rows_max": max(x[TS] for x in rows),
         "at_the_tenth_ends": [rows[tenth(k)[-1]][TS] for k in range(10)]}

# 3. the commits during the perf records
notes = open(os.path.join(HERE, "perf-1b-1k.notes")).read()
win = []
for at in sorted({int(m) for m in re.findall(r"Z (\d+): start at", notes)}):
    a = int(re.search(rf"Z {at}: start at (\d+) spans", notes).group(1))
    b = int(re.search(rf"Z {at}: records done at (\d+) spans", notes).group(1))
    c = int(re.search(rf"Z {at}: reports done at (\d+) spans", notes).group(1))
    win.append((at, a, b, c))
inside = lambda i, end: any(a <= rows[i][SP] <= (b if end == "records" else c) for _, a, b, c in win)
part3 = {"windows": [{"point": at, "start_spans": a, "records_done_spans": b, "reports_done_spans": c} for at, a, b, c in win]}
for end in ("records", "reports"):
    out = [i for i in range(n) if inside(i, end)]
    part3[f"commits_from_start_to_{end}_done"] = len(out)
    part3[f"last_tenth_p95_ms_without_them_{end}"] = p95([rows[i][H] for i in last if i not in out])
part3["last_tenth_p95_ms_all"] = cut

# 4. memory and bytes
tv = open(os.path.join(HERE, f"time-1b-1k-{C}.txt")).read()
kib = int(re.search(r"Maximum resident set size \(kbytes\): (\d+)", tv).group(1))
mem_kib = int(re.search(r"memKiB=(\d+)", open(os.path.join(HERE, "machine.env")).read()).group(1))
part4 = {"time_max_rss_kib": kib, "time_max_rss_gib": round(kib / 2**20, 2), "time_max_rss_gb": round(kib * 1024 / 1e9, 2),
         "harness_peak_rss_mib": r["peak_rss_mb"], "harness_peak_rss_gib": round(r["peak_rss_mb"] / 1024, 2),
         "store_file_bytes": r["disk_bytes"], "store_gib": round(r["disk_bytes"] / 2**30, 1), "store_gb": round(r["disk_bytes"] / 1e9, 1),
         "machine_mem_kib": mem_kib, "machine_mem_gib": round(mem_kib / 2**20, 1)}

# 5. the span merge rule
MR = col["span index merge rule: all of it"]
part5 = {"median_ms": [round(statistics.median([rows[i][MR] for i in tenth(k)]), 1) for k in (0, 9)],
         "mean_ms": [mean([rows[i][MR] for i in tenth(k)]) for k in (0, 9)]}
part5["median_growth_times"] = round(part5["median_ms"][1] / part5["median_ms"][0], 1)
part5["mean_growth_times"] = round(part5["mean_ms"][1] / part5["mean_ms"][0], 1)

print(json.dumps({"slow_commits": part1, "traces_segments": part2, "perf_windows": part3, "memory_and_bytes": part4, "span_merge_rule": part5}, indent=1))
