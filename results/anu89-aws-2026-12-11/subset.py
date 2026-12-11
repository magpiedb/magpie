#!/usr/bin/env python3
"""ANU-89: the part of a `magpie-scale run` result that F125 reads, for the repo (the whole result stays in the
notes of the run; its sha256 is in the output and in SHA256SUMS).

    python3 -I results/anu89-aws-2026-12-11/subset.py <result.json> <machine.env> <build.env> > <name>-commit-parts.json

Keeps: the flags, the machine, the build, the checks (counts and each query's ok, with its warm median), the commit
times of the harness, `commit_parts` and the watchdog samples (spans, time, segments, traces, memory). Floats are
rounded to 3 places and byte counts written in GB, so that no run of 12 digits is in the file (the rule for AWS
account ids). No text of the data: the notes of the queries are left out. `tenths.py` reads the output as it reads
a whole result.
"""
import hashlib
import json
import sys


def r3(x):
    return round(x, 3) if isinstance(x, float) else x


def env(path):
    out = {}
    for line in open(path):
        if "=" in line:
            k, v = line.rstrip("\n").split("=", 1)
            out[k] = v
    return out


src, machine_env, build_env = sys.argv[1:4]
raw = open(src, "rb").read()
r = json.loads(raw)
m, b = env(machine_env), env(build_env)
keep_flags = ["spans", "span_bytes", "threads", "commit_mb", "heap_mb", "durability", "zstd_level",
              "docstore_block_bytes", "spans_per_trace", "users", "seed", "runs", "merge_threads", "pieces",
              "interleave", "disk_factor", "min_free_disk_gb", "max_rss_gb", "conc_secs", "verify", "query_only"]
out = {
    "source": {"file": src.rsplit("/", 1)[-1], "sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw)},
    "name": r["name"],
    "ok": r["ok"],
    "build": {"code": b.get("code"), "engine_sha256": b.get("engineSha256"), "harness_sha256": b.get("harnessSha256"),
              "rustc": b.get("rustc")},
    "machine": {k: m.get(k) for k in ("type", "kernel", "os", "cpus", "cpu", "memKiB", "fs")},
    "flags": {k: r["flags"].get(k) for k in keep_flags},
    "truth": {"spans": r["truth"]["spans"], "traces": r["truth"]["traces"],
              "raw_gb": round(r["truth"]["raw_bytes"] / 1e9, 3)},
    "counts": r["counts"],
    "queries": {q: {"ok": v["ok"], "warm_median_ms": v["warm_median_ms"]} for q, v in sorted(r["queries"].items())},
    "concurrency": {"failures": r["concurrency"]["failures"], "total_queries": r["concurrency"]["total_queries"],
                    "seconds": r["concurrency"]["seconds"]},
    "ingest_seconds": r3(r["ingest_seconds"]),
    "ingest_spans_per_sec": r3(r["ingest_spans_per_sec"]),
    "total_seconds": r3(r["total_seconds"]),
    "generator_spans_per_s": r3(r["generator"]["spans_per_s"]),
    "disk_gb": round(r["disk_bytes"] / 1e9, 3),
    "segments": r["segments"],
    "peak_rss_mb": r["peak_rss_mb"],
    "commits": {k: r3(v) for k, v in r["commits"].items() if k != "all_ms"},
    "commit_parts": {"names": r["commit_parts"]["names"],
                     "ms_or_count_per_commit": [[r3(x) for x in row] for row in r["commit_parts"]["ms_or_count_per_commit"]]},
    "samples": [{k: r3(s[k]) for k in ("t_s", "spans", "traces", "segments", "rss_mb")} for s in r["samples"]],
}
print(json.dumps(out, indent=None, separators=(",", ":")))
