#!/usr/bin/env python3
"""Refuses a Bash call of Claude Code that only waits in the foreground: `sleep 300`, `until grep -q done log; do sleep 20; done`.

The end of a background command wakes the agent, so such a call only blocks it, and is cut after 10 minutes.
Passes: `run_in_background`, a loop with sleeps under 3 s (a server that starts), under 30 s of sleep in all, and helper
agents (their turn may not go on after the end of a background command). Self-check: no-polling.py --test
"""

import json
import re
import sys

HERE_DOC = re.compile(r"<<-?\s*['\"\\]?(\w+)['\"]?[^\n]*\n.*?\n\s*\1\b", re.S)
SLEEP = re.compile(r"(?:^|[;&|({\n]|\b(?:do|then|else)\b)\s*(?:/bin/)?sleep\s+(\d+(?:\.\d+)?|[\"$])")
LOOP_BODY = re.compile(r"\bdo\b((?:(?!\bdone\b).)*)", re.S)


def seconds(command):
    return [float(n) if n[0].isdigit() else 60 for n in SLEEP.findall(command)]  # `sleep $N`: not known, so long


def waits(command):
    command = HERE_DOC.sub("", command)
    return any(n >= 3 for body in LOOP_BODY.findall(command) for n in seconds(body)) or sum(seconds(command)) >= 30


def test():
    for command in ["sleep 300; tail log", "sleep 20; date; /bin/sleep 20", "until grep -q rc= log; do sleep 20; done; tail log",
                    "for i in $(seq 60); do grep -q rc= log && break; sleep 10; done", "while true; do date\nsleep $N\ndone"]:
        assert waits(command), command
    for command in ["sleep 5; curl localhost", "until curl -s localhost; do sleep 0.5; done", "for f in *; do wc $f; done; sleep 6",
                    "cat > w.sh <<'E'\nwhile true; do sleep 60; done\nE\nchmod +x w.sh", "grep -n 'sleep 60' run.sh", "cargo test"]:
        assert not waits(command), command


if __name__ == "__main__":
    if sys.argv[1:] == ["--test"]:
        sys.exit(test())
    call = json.load(sys.stdin)
    tool = call["tool_input"]
    if "agent_id" not in call and not tool.get("run_in_background") and waits(tool.get("command", "")):
        sys.exit(print("Not run: this waits in the foreground. Run the wait (or the long command itself) with run_in_background: true. "
                       "Its end wakes you: do other work now, or end the turn.", file=sys.stderr) or 2)
