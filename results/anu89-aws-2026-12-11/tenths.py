#!/usr/bin/env python3
"""ANU-89: where the commits of a `magpie-scale run` load spent their time, by tenths of the commits.

    python3 -I results/anu89-aws-2026-12-11/tenths.py <result.json> [<result.json> ...] > tenths.json

Reads `commits.all_ms`, `commit_parts` (one row per commit: the timers of `magpiedb::testing::COMMIT_TIMES` as their
change since the commit before, ms or counts) and `samples` (the watchdog, every 10 s). For each tenth of the commits:
the median, p95, mean and sum of the commit as the harness saw it, the median of each timer, the span segments at its end,
and the load rate (spans/s) between the samples at its first and last commit. Counts and times only, no text.
"""
import json
import statistics
import sys


def med(v):
    return round(statistics.median(v), 1) if v else None


def p95(v):  # nearest rank: the value at 95% of the sorted list
    return round(sorted(v)[min(len(v) - 1, int(0.95 * len(v)))], 1) if v else None


def one(path):
    r = json.load(open(path))
    names = r["commit_parts"]["names"]
    rows = r["commit_parts"]["ms_or_count_per_commit"]
    col = {n: i for i, n in enumerate(names)}
    harness = col["commit as the harness saw it (ms)"]
    spans_at = col["spans written at the commit"]
    samples = r.get("samples", [])

    def t_at(spans):  # the time of the first sample with at least this many spans written
        for s in samples:
            if s["spans"] >= spans:
                return s["t_s"]
        return samples[-1]["t_s"] if samples else None

    n = len(rows)
    tenths = []
    prev_spans = 0
    for k in range(10):
        part = rows[k * n // 10:(k + 1) * n // 10]
        if not part:
            continue
        last_spans = part[-1][spans_at]
        t0, t1 = t_at(prev_spans) if prev_spans else 0, t_at(last_spans)
        commit_ms = [x[harness] for x in part]
        tenths.append({
            "commits": len(part),
            "spans_at_end": last_spans,
            "load_spans_per_s": int((last_spans - prev_spans) / (t1 - t0)) if t1 and t1 > t0 else None,
            "commit_median_ms": med(commit_ms),
            "commit_p95_ms": p95(commit_ms),
            "commit_mean_ms": round(sum(commit_ms) / len(commit_ms), 1),
            "commit_sum_s": round(sum(commit_ms) / 1000, 1),
            "span_segments_at_end": part[-1][col["span segments after the last commit (count, not a sum)"]],
            "traces_segments_at_end": part[-1][col["traces segments after the last commit (count, not a sum)"]],
            "median_per_commit": {nm: med([x[i] for x in part]) for nm, i in col.items()
                                  if nm not in ("commit as the harness saw it (ms)", "spans written at the commit") and "not a sum" not in nm},
        })
        prev_spans = last_spans
    return {
        "file": path.rsplit("/", 1)[-1],
        "ok": r.get("ok"),
        "spans": r["truth"]["spans"],
        "commits": n,
        "ingest_seconds": r.get("ingest_seconds"),
        "ingest_spans_per_sec": r.get("ingest_spans_per_sec"),
        "commit_total_s": round(sum(x[harness] for x in rows) / 1000, 1),
        "commit_median_ms": med([x[harness] for x in rows]),
        "commit_p95_ms": p95([x[harness] for x in rows]),
        "commit_share_of_load": round(sum(x[harness] for x in rows) / 1000 / r["ingest_seconds"], 3) if r.get("ingest_seconds") else None,
        "tenths": tenths,
    }


print(json.dumps([one(p) for p in sys.argv[1:]], indent=1))
