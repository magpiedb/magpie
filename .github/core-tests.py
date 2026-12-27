#!/usr/bin/env python3
"""The tests of `magpiedb` in the parallel jobs `core` of ci.yml, as arguments of `cargo test -p magpiedb`.

    .github/core-tests.py load_memory | model_1 | model_2 | scan | slow | rest

One line for each process that the job runs, all at the same time. The named shards are below, so that each job takes
about the same time; `rest` is every other test target that `cargo metadata` lists, so a new test file runs in `rest`
with no change of the workflow. A named target that cargo does not list stops the script: no shard may lose a test by a
rename. The unit tests (`--lib`, on the disk: ci.yml says why) and the doc tests run apart.
"""

import json
import subprocess
import sys

NAMED = {
    "load_memory": ["load_memory"],
    "model_1": ["model"],
    "model_2": ["model"],
    "scan": ["gate6_scan"],
    # The other test files that took over 13 s each in CI (run 50763766376, 2026-12-21): about half of the time of `rest` before.
    "slow": ["bulk", "bulk_pieces", "gate6_load", "gate6_writer", "open_traces", "purge", "quiet_pieces", "repeats", "trace_memory", "why"],
}

# A target that two processes share: the tests that the first one runs, and the second one skips. So a test of the target
# is always in exactly one of the two, a new or renamed one too.
# model: each of these passes alone. `model_rebuild` does not: it counts groups that `model_cut` makes, so the two stay
# together. gate6_scan: its long tests wait for one lock of the process (`alone`), so one process uses one CPU.
SPLIT = {
    "model": ["model_seen", "model_json", "model_deletes", "model_refused_deletes", "model_retention", "model_big_traces"],
    "gate6_scan": ["the_streaming_scan_is_the_scan_of_today_on_stores_by_hand"],
}


def halves(target):
    first = " ".join(SPLIT[target])
    return [f"--test {target} -- --test-threads=4 {first}", f"--test {target} -- --test-threads=4 --skip {first.replace(' ', ' --skip ')}"]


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
    named = sorted({n for shard in NAMED.values() for n in shard})
    missing = sorted(set(named) - set(every))
    if missing:
        sys.exit(f"core-tests: FAIL: not test targets of magpiedb: {missing}")
    rest = [n for n in every if n not in named]
    print(f"core-tests: {len(named)} named + {len(rest)} in rest == {len(every)} test targets of magpiedb", file=sys.stderr)
    name = sys.argv[1]
    if name in ("model_1", "model_2"):
        print(halves("model")[name == "model_2"])
    elif name == "scan":
        print("\n".join(halves("gate6_scan")))
    else:
        # cargo runs one test file after the other, and most files of `rest` leave a part of the 4 CPUs idle: two processes
        # share them. (Not `slow`: its files use all CPUs, and two processes took as long as one.)
        # (The job `core_load_memory` has its own flags for its one test.)
        files = NAMED.get(name, rest)
        for part in [files[0::2], files[1::2]] if name == "rest" else [files]:
            print(" ".join(f"--test {n}" for n in part) + ("" if name == "load_memory" else " -- --test-threads=4"))


if __name__ == "__main__":
    main()
