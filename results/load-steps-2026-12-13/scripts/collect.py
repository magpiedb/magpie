#!/usr/bin/env python3
"""Make `runs.jsonl` (one line per load) from the logs of `magpie-bench`: the numbers only, no file names.
python3 scripts/collect.py <folder with log/ log2/ log3/> > runs.jsonl"""
import glob, json, os, re, statistics, sys

for part, folder in (("steps", "log"), ("fix", "log2"), ("live", "log3")):
    for f in sorted(glob.glob(os.path.join(sys.argv[1], folder, "*.txt"))):
        m = re.match(r"(\w+?)-(?:(small|real-wildchat)-)?(\d+)\.txt", os.path.basename(f))
        line = next(x for x in open(f) if x.startswith(("ingest ", "live ")))
        j = json.loads(line.split(" ", 1)[1])
        out = dict(part=part, build=m[1], data=m[2] or "small", round=int(m[3]), seconds=round(j["ingest_seconds"], 3),
                   commits=j["commits"], segments=j.get("segments"), disk_bytes=j["disk_bytes"], peak_rss_bytes=j.get("peak_rss_bytes"))
        if part == "live":
            c = sorted(j["commit_ms"]["all"])
            out.update(commit_ms_p50=round(statistics.median(c), 2), commit_ms_p95=round(c[int(len(c) * .95)], 2))
        print(json.dumps(out))
