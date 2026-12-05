#!/usr/bin/env python3
"""W, A and L of loaded stores, from the at-rest snapshot that `bench/fair-disk.mjs rest` wrote into each
`<store>.ingest.json` (F-stage2). W: file lengths of every file under the store; A: what the file system allocated
(`du -sk`); L: the files the last commit names.

Usage: awl.py <label>=<store>.ingest.json ... > out.json
"""
import json
import sys

out = {}
for arg in sys.argv[1:]:
    label, path = arg.split("=", 1)
    d = json.load(open(path))
    s = d["snap"]
    w, a, l = s["folder_file_bytes"]["bytes"], s["folder_allocated_bytes"]["bytes"], s["published_file_bytes"]["bytes"]
    out[label] = {
        "W_folder_file_bytes": w,
        "A_folder_allocated_bytes": a,
        "L_published_file_bytes": l,
        "A_minus_W": a - w,
        "complete": s["complete"],
        "problems": s["problems"],
        "filesystem": s.get("filesystem"),
        "spans": d.get("spans"),
        "segments": d.get("segments"),
        "commits": d.get("commits"),
    }
json.dump(out, sys.stdout, indent=1)
print()
