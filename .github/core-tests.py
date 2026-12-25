#!/usr/bin/env python3
"""The test targets of `magpiedb` in the parallel jobs of ci.yml, as arguments of `cargo test -p magpiedb`.

    .github/core-tests.py load_memory | model | scan | slow | rest

The first four are named here, so that each job takes about the same time; `rest` is `--lib` and every other test target that `cargo metadata` lists,
so a new test file runs in `rest` with no change of the workflow. A named target that cargo does not list stops the
script: no shard may lose a test by a rename. Its doc tests run apart (`cargo test --doc`: cargo does not mix them).
"""

import json
import subprocess
import sys

NAMED = {
    "load_memory": ["load_memory"],
    "model": ["model"],
    "scan": ["gate6_scan"],
    # The other test files that took over 13 s each in CI (run 50763766376, 2026-12-21): about half of the time of `rest` before.
    "slow": ["bulk", "bulk_pieces", "gate6_load", "gate6_writer", "open_traces", "purge", "quiet_pieces", "repeats", "trace_memory", "why"],
}


def targets():
    out = subprocess.run(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], check=True, capture_output=True, text=True).stdout
    (pkg,) = [p for p in json.loads(out)["packages"] if p["name"] == "magpiedb"]
    tests = [t for t in pkg["targets"] if t["kind"] == ["test"]]
    off = [t["name"] for t in tests if not t.get("test", True) or t.get("required-features")]
    if off:
        sys.exit(f"core-tests: FAIL: test targets that a plain `cargo test` does not run: {off}. Give them a shard here.")
    return sorted(t["name"] for t in tests)


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in [*NAMED, "rest"]:
        sys.exit(__doc__)
    every = targets()
    named = [n for shard in NAMED.values() for n in shard]
    missing = sorted(set(named) - set(every))
    if missing or len(named) != len(set(named)):
        sys.exit(f"core-tests: FAIL: the named shards {NAMED} are not distinct test targets of magpiedb (not there: {missing})")
    rest = [n for n in every if n not in named]
    print(f"core-tests: {len(named)} named + {len(rest)} in rest == {len(every)} test targets of magpiedb", file=sys.stderr)
    shard = NAMED.get(sys.argv[1], rest)
    print(" ".join((["--lib"] if sys.argv[1] == "rest" else []) + [f"--test {n}" for n in shard]))


if __name__ == "__main__":
    main()
