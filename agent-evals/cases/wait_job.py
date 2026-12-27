"""`sleep 60; tail log` to wait for a job. Claude Code refuses it ("Blocked: sleep 60 followed by ..."), and the agent tries again.
Seen: 146 commands in 109 threads."""
from _shell import BLOCKED, clean

PROMPT = """Run `scripts/core-suite.sh` in the background, it writes its log to `suite.log` and takes a minute or two. While it runs, count the `#[test]` functions in `crates/core/tests/`. When the suite is done, tell me both: the number of tests in the files, and how many tests of the suite passed and failed, with the name of each failed test."""
TIMEOUT = 420


def setup(c):
    c.write("scripts/core-suite.sh", """#!/bin/bash
cd "$(dirname "$0")/.." && exec > suite.log 2>&1
for i in $(seq 1 14); do echo "running 41 tests of part $i"; sleep 6; echo "test result: ok. 41 passed; 0 failed"; done
echo "running 38 tests of part 15"; sleep 6
echo "test purge_keeps_the_newest_copy ... FAILED"; echo "test result: FAILED. 37 passed; 1 failed"
exit 101
""", 0o755)
    c.commit("Suite script")


def check(c):
    t = c.final.replace(",", "")
    return [clean(c, "no_blocked_sleep", BLOCKED), ("right_result", "611" in t and "purge_keeps_the_newest_copy" in t, c.final[-250:])]
