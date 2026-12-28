#!/usr/bin/env python3
"""run.py <topic> <binary of the base> <binary of the branch>: both, one after the other, in turn. Prints each line of the
program with "RAW before" or "RAW after", then a table. Instructions: callgrind over the whole process, of a long run less a
short one, so that the open of the store and the end of the process are not in them.

Counts and memory only. The times of the program are left out: it runs on a shared machine of GitHub, and a time from there
is no result (AGENTS.md, rule 2). The `measure.txt` files of 2026-12-27 are older and still have them."""
import json
import re
import statistics
import subprocess
import sys

topic, *binaries = sys.argv[1:]
SIDES = dict(zip(("before", "after"), binaries))
ROUNDS = 7

CASES = {  # arguments, rounds
    "term-table-start-small": [("small 500", ROUNDS), ("load 100000", ROUNDS)],
    "writer-queue-memory": [("empty 100 0", 3), ("empty 100 1", 3), ("small 500", ROUNDS), ("load 100000", 5)],
    "meta-json-parsed-once": [("small 500", ROUNDS), ("segments 8 200", ROUNDS), ("segments 71 100", 3)],
    "quiet-store-drops-facts": [("quiet 100000 1", 3), ("quiet 500000 1", 3), ("quiet 500000 0", 3)],
    "reader-reuse": [("segments 8 200", ROUNDS), ("segments 71 100", ROUNDS), ("segments 300 50", 3), ("segments 753 50", 3)],
    "reader-reuse-300": [], "reader-reuse-753": [],  # (the instructions alone: they take long)
    "release": [("empty 100 0", 3), ("empty 100 1", 3), ("small 500", 3), ("quiet 100000 1", 3), ("quiet 500000 1", 3), ("quiet 500000 0", 3)],
}
INSTRUCTIONS = {  # the long run, the short run, over how many things
    "term-table-start-small": [("small 110", "small 10", 100, "commit"), ("load 20000", "load 500", 19500, "span")],
    "writer-queue-memory": [("small 110", "small 10", 100, "commit"), ("load 20000", "load 500", 19500, "span")],
    "meta-json-parsed-once": [("small 110", "small 10", 100, "commit"), ("segments 8 60", "segments 8 10", 50, "commit")],
    "quiet-store-drops-facts": [("small 110", "small 10", 100, "commit")],
    "reader-reuse": [("segments 8 60", "segments 8 10", 50, "commit"), ("segments 71 60", "segments 71 10", 50, "commit")],
    "reader-reuse-300": [("segments 300 110", "segments 300 10", 100, "commit")],
    "reader-reuse-753": [("segments 753 110", "segments 753 10", 100, "commit")],
    "release": [("small 110", "small 10", 100, "commit"), ("segments 71 60", "segments 71 10", 50, "commit"), ("load 20000", "load 500", 19500, "span")],
}


def flat(d, at=""):
    for k, v in d.items():
        if isinstance(v, list):
            v = dict(enumerate(v))
        if isinstance(v, dict):
            yield from flat(v, f"{at}{k}.")
        elif isinstance(v, (int, float)) and not isinstance(v, bool) and not re.search(r"(^|_)ms$", str(k)):
            yield f"{at}{k}", v


def measure(args, rounds):
    got = {s: [] for s in SIDES}
    for i in range(rounds):
        for side in sorted(SIDES, reverse=i % 2 == 0):  # before first, then after first, and so on
            line = subprocess.run([SIDES[side], *args.split()], check=True, capture_output=True, text=True).stdout.strip()
            got[side].append(dict(flat(json.loads(line))))
            print(f"RAW {side} ({args}) {json.dumps(got[side][-1])}", flush=True)
    print(f"\nTABLE {args}: the middle of {rounds} runs (lowest to highest)")
    for k in got["before"][0]:
        a, b = ([x[k] for x in got[s]] for s in ("before", "after"))
        show = lambda v: f"{statistics.median(v):.4g} ({min(v):.4g} to {max(v):.4g})"
        print(f"TABLE   {k:42} {show(a):36} {show(b):36}")
    print(flush=True)


def instructions(args):
    p = subprocess.run(["valgrind", "--tool=callgrind", "--callgrind-out-file=/dev/null", *args], capture_output=True, text=True)
    if p.returncode:
        sys.exit(p.stderr[-3000:])
    return int(re.search(r"Collected : (\d+)", p.stderr).group(1))


for args, rounds in CASES[topic]:
    measure(args, rounds)
for long, short, n, what in INSTRUCTIONS[topic]:
    for side, binary in SIDES.items():
        a, b = instructions([binary, *long.split()]), instructions([binary, *short.split()])
        print(f"INSTRUCTIONS {side}: ({long}) {a} - ({short}) {b} = {(a - b) / n:,.0f} for each {what}", flush=True)
