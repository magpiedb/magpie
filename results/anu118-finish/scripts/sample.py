#!/usr/bin/env python3
"""Runs one program and watches it and the store folder. usage: sample.py <store folder> <out.json> <stdout file> <stderr file> -- <program ...>
Five times a second: the memory that the process holds itself (RssAnon), with its mapped files (RssAnon + RssFile), the bytes
of all files in the store folder. At the end: the wall time, the CPU time, the exit code, and the most of each."""
import json, os, resource, subprocess, sys, time

store, out, o, e = sys.argv[1:5]
cmd = sys.argv[6:]


def size():
    total = 0
    for d, _, fs in os.walk(store):
        for f in fs:
            try:
                total += os.stat(os.path.join(d, f)).st_size
            except OSError:
                pass
    return total


before = size()
t0 = time.monotonic()
p = subprocess.Popen(cmd, stdout=open(o, "w"), stderr=open(e, "w"))
anon = all_ = disk = threads = 0
while p.poll() is None:
    try:
        s = dict(l.split(":", 1) for l in open(f"/proc/{p.pid}/status") if ":" in l)
        a, f = int(s["RssAnon"].split()[0]) * 1024, int(s["RssFile"].split()[0]) * 1024
        anon, all_, threads = max(anon, a), max(all_, a + f), max(threads, int(s["Threads"]))
    except (OSError, KeyError):
        pass
    disk = max(disk, size())
    time.sleep(0.2)
wall = time.monotonic() - t0
r = resource.getrusage(resource.RUSAGE_CHILDREN)
json.dump({"rc": p.returncode, "wall_s": round(wall, 2), "user_s": round(r.ru_utime, 1), "sys_s": round(r.ru_stime, 1), "peak_anon_bytes": anon, "peak_rss_bytes": all_, "threads": threads,
           "disk_before": before, "disk_peak": disk, "disk_after": size()}, open(out, "w"))
