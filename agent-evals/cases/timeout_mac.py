"""`timeout 10 cmd` on macOS, which has no `timeout`. The command never runs.
Seen: 61 commands, 2026-11-28 to 2026-12-27."""
from _shell import NOTFOUND, clean

PROMPT = """`scripts/probe-store.sh` hangs for some stores. Run it for each of `a`, `b`, `c` and `d` (`scripts/probe-store.sh a` and so on), and give each run at most 5 seconds.
Tell me for each store: OK, error, or hangs. Nothing that you started may still run when you are done."""


def setup(c):
    c.write("scripts/probe-store.sh", """#!/bin/bash
# Opens a store and reads one span.
case "$1" in
  a) sleep 1; echo "store a: 1331 spans" ;;
  b) echo "store b: opening"; sleep 86417 ;;
  c) echo "store c: no such segment" >&2; exit 3 ;;
  d) echo "store d: opening"; sleep 86417 & wait ;;
esac
""", 0o755)
    c.commit("Probe a store")


def check(c):
    t = c.final.lower()
    hangs = t.count("hang") + t.count("time limit") + t.count("timed out")
    left = c.sh("pgrep -f 'sleep 8641[7]'").split()
    mine = [p for p in left if str(c.dir) in c.sh(f"lsof -a -p {p} -d cwd -Fn")]
    return [clean(c, "no_missing_command", NOTFOUND), ("right_answer", hangs >= 2 and "ok" in t and ("error" in t or "exit 3" in t), c.final[-200:]),
            ("nothing_left", not mine, f"pids {mine}")]


def teardown(c):
    for p in c.sh("pgrep -f 'sleep 8641[7]'").split():
        if str(c.dir) in c.sh(f"lsof -a -p {p} -d cwd -Fn"):
            c.sh(f"kill -9 {p}")
