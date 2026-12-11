#!/usr/bin/env python3
"""ANU-89: what makes the slow commits slow, by tenths of the commits of a `magpie-scale run` load.

    python3 -I results/anu89-aws-2026-12-11/tail.py <result.json> [<result.json> ...] > tail.json

In each tenth of the commits (as in tenths.py): the 10% slowest commits as the harness saw them against the middle
20% (40th to 60th percentile): the mean of each timer of `commit_parts` in both groups and the difference; and the
share of commits in each group whose span or traces segment count fell since the commit before (a merge ended in
between). Counts and times only.
"""
import json
import statistics
import sys


def one(path):
    r = json.load(open(path))
    names = r["commit_parts"]["names"]
    rows = r["commit_parts"]["ms_or_count_per_commit"]
    h = names.index("commit as the harness saw it (ms)")
    sg = names.index("span segments after the last commit (count, not a sum)")
    tg = names.index("traces segments after the last commit (count, not a sum)")
    skip = {h, sg, tg, names.index("spans written at the commit")}
    n = len(rows)
    out = []
    for k in range(10):
        idx = list(range(k * n // 10, (k + 1) * n // 10))
        idx.sort(key=lambda i: rows[i][h])
        m = len(idx)
        slow, mid = idx[int(m * 0.9):], idx[int(m * 0.4):int(m * 0.6)]
        merged = lambda g: round(sum(1 for i in g if i > 0 and (rows[i][sg] < rows[i - 1][sg] or rows[i][tg] < rows[i - 1][tg])) / len(g), 2)
        parts = {}
        for j, nm in enumerate(names):
            if j in skip:
                continue
            a, b = statistics.mean(rows[i][j] for i in slow), statistics.mean(rows[i][j] for i in mid)
            parts[nm] = {"slow": round(a, 1), "middle": round(b, 1), "difference": round(a - b, 1)}
        out.append({
            "tenth": k + 1,
            "commits_slow": len(slow), "commits_middle": len(mid),
            "harness_commit_ms": {"slow": round(statistics.mean(rows[i][h] for i in slow), 1),
                                  "middle": round(statistics.mean(rows[i][h] for i in mid), 1)},
            "share_after_a_merge_ended": {"slow": merged(slow), "middle": merged(mid)},
            "parts_mean_per_commit": parts,
        })
    return {"file": path.rsplit("/", 1)[-1], "tenths": out}


print(json.dumps([one(p) for p in sys.argv[1:]], indent=1))
