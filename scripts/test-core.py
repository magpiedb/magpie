#!/usr/bin/env python3
"""The tests of `magpiedb`, several test files at the same time, their stores on a RAM disk.

    scripts/test-core.py [--jobs N] [cargo arguments, for example --features pieces-default]

The tests of `cargo test --release -p magpiedb`, which runs one test file after the other, but for `load_memory`: it is
CPU work with GB of stores, and CI has three machines for it. The last line says how to run it. The long files are split
as in CI (.github/core-tests.py). The unit tests keep the real disk, as in CI (scripts/ram.sh, ci.yml).
Exit code 1 when a run fails. Its times are not for a document (AGENTS.md, rule 2).
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHARDS = {"model": ["model_1", "model_2"], "gate6_scan": ["scan"]}  # the targets that core-tests.py splits
UNIT = "magpiedb"  # the unit tests: they keep the real disk
# These first, so that a long one is not alone at the end.
LONG = ["model", UNIT, "gate6_scan", "why", "gate6_writer", "open_traces", "bulk", "quiet_pieces", "repeats"]
running = set()


def stop(*_):
    for child in list(running):
        child.kill()
    sys.exit(143)


def build(cargo_args):
    """Target name -> test program."""
    cmd = ["cargo", "test", "--release", "-p", "magpiedb", "--no-run", "--message-format=json-render-diagnostics", *cargo_args]
    out = subprocess.run(cmd, cwd=ROOT, stdout=subprocess.PIPE, text=True)
    if out.returncode:
        sys.exit(out.returncode)
    made = [json.loads(line) for line in out.stdout.splitlines() if line.startswith("{")]
    return {m["target"]["name"]: m["executable"] for m in made if m.get("executable") and m["profile"]["test"]}


def runs_of(tests):
    """(name, command) of each run."""
    runs = []
    for name, exe in tests.items():
        parts = []
        for shard in SHARDS.get(name, []):
            out = subprocess.run([ROOT / ".github/core-tests.py", shard], check=True, capture_output=True, text=True, cwd=ROOT).stdout
            parts += [line.split(" -- ", 1)[1].split() for line in out.splitlines()]
        parts = parts or [["--test-threads=4"]]
        runs += [(name if len(parts) == 1 else f"{name}.{i}", [exe, *args]) for i, args in enumerate(parts, 1)]
    return sorted(runs, key=lambda r: next((i for i, n in enumerate(LONG) if r[0].split(".")[0] == n), len(LONG)))


def run_all(runs, jobs, logs):
    """The names of the runs that failed."""
    disk = os.environ["MAGPIE_DISK_TMPDIR"]

    def one(run):
        name, cmd = run
        env = {**os.environ, "TMPDIR": disk} if name == UNIT else None
        start = time.monotonic()
        with open(logs / f"{name}.log", "w") as log:
            child = subprocess.Popen(cmd, cwd=ROOT / "crates/core", env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
            running.add(child)
            code = child.wait()
            running.discard(child)
        print(f"{'FAIL' if code else 'ok  '} {time.monotonic() - start:6.1f} s  {name}", flush=True)
        return name if code else None

    pool = ThreadPoolExecutor(jobs)
    try:
        return [name for name in pool.map(one, runs) if name]
    finally:
        pool.shutdown(cancel_futures=True)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--jobs", type=int, default=2, help="runs at the same time (default 2: the other sessions need CPUs too)")
    args, cargo_args = p.parse_known_args()
    if "MAGPIE_DISK_TMPDIR" not in os.environ:
        ram = str(ROOT / "scripts/ram.sh")
        os.execv(ram, [ram, sys.executable, *sys.argv])
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    tests = build(cargo_args)
    tests.pop("load_memory", None)
    runs = runs_of(tests)
    runs.append(("doc", ["cargo", "test", "--release", "-p", "magpiedb", "--doc", *cargo_args]))
    logs = Path(tempfile.mkdtemp(prefix="magpie-test-logs-", dir=os.environ["MAGPIE_DISK_TMPDIR"]))
    start = time.monotonic()
    failed = run_all(runs, args.jobs, logs)
    print(f"test-core: {len(runs) - len(failed)} of {len(runs)} runs passed in {time.monotonic() - start:.0f} s; logs: {logs}")
    for name in failed:
        print(f"test-core: FAILED: {logs / name}.log")
    print("test-core: NOT RUN: cargo test --release -p magpiedb --test load_memory")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
