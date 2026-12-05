#!/usr/bin/env python3
"""The CPU cost of loads, from the output of `/usr/bin/time -l` (macOS) of each load process (F-stage2).

Usage: cpu.py <label>=<time output file> ... > out.json

Per load: user and sys CPU seconds (and their sum), instructions retired and cycles elapsed (counters of the process:
less moved by other work on the machine than a time), peak RSS. Wall time ("real") is written too, but it is NOT a
result: the machine was shared (other agents' builds and tests ran), so only the CPU counters are compared.
"""
import json
import re
import sys

out = {}
for arg in sys.argv[1:]:
    label, path = arg.split("=", 1)
    text = open(path).read()
    m = re.search(r"([\d.]+) real\s+([\d.]+) user\s+([\d.]+) sys", text)
    real, user, sys_ = (float(x) for x in m.groups())

    def counter(name):
        c = re.search(r"^\s*(\d+)\s+" + re.escape(name) + r"\s*$", text, re.M)
        return int(c.group(1)) if c else None

    out[label] = {
        "user_seconds": user,
        "sys_seconds": sys_,
        "cpu_seconds": round(user + sys_, 2),
        "instructions_retired": counter("instructions retired"),
        "cycles_elapsed": counter("cycles elapsed"),
        "peak_rss_bytes": counter("maximum resident set size"),
        "wall_seconds_not_a_result": real,
    }
json.dump(out, sys.stdout, indent=1)
print()
