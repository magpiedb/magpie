#!/usr/bin/env python3
"""Which jobs of ci.yml can a pull request affect? Lines `engine=true|false` and `server=true|false` for $GITHUB_OUTPUT.

    .github/ci-changes.py <base commit> <head commit>
    .github/ci-changes.py --self-test

`engine`: the tests of magpiedb and of our Tantivy, the release check, the Node and Python packages, the benchmark
checks. `server`: magpie-server, magpie-s3, the viewer, the end-to-end runs. A job is left out only when EVERY changed
file is under a path below that says so; a path that is not here (`Cargo.lock`, `testdata/`, a workflow, a new folder)
runs everything. A push to main runs everything too (ci.yml does not ask this script there).
"""

import subprocess
import sys

# No crate, test or script of the engine jobs reads a file of these.
NOT_ENGINE = ("crates/server/", "crates/s3/", "crates/s3-fault/", "web/viewer/", "integrations/")
# No job of ci.yml reads a file of these. (`docs/` and `docs-site/` are in neither list: tests of the Python package and of
# magpie-server read them.)
NOT_SERVER = ("integrations/",)


def affected(files):
    # No file at all is no answer: everything runs.
    return {
        "engine": not files or not all(f.startswith(NOT_ENGINE) for f in files),
        "server": not files or not all(f.startswith(NOT_SERVER) for f in files),
    }


def self_test():
    everything, server, nothing = (True, True), (False, True), (False, False)
    cases = [
        ([], everything),
        (["crates/core/src/store.rs"], everything),
        (["Cargo.lock", "crates/server/Cargo.toml"], everything),
        (["crates/server/src/main.rs", "crates/core/src/lib.rs"], everything),
        (["a-new-folder/x"], everything),
        (["docs-site/agent-setup.mdx"], everything),
        ([".github/workflows/ci.yml"], everything),
        (["integrations/grafana-datasource/package.json", "testdata/query-examples.json"], everything),
        (["crates/server-new/x.rs"], everything),
        (["crates/server/src/main.rs"], server),
        (["web/viewer/package.json", "web/viewer/pnpm-lock.yaml"], server),
        (["integrations/grafana-datasource/package.json", "crates/s3/src/lib.rs"], server),
        (["integrations/grafana-datasource/package.json"], nothing),
    ]
    for files, want in cases:
        got = tuple(affected(files).values())
        if got != want:
            sys.exit(f"ci-changes: SELF-TEST FAILED: {files}: (engine, server) is {got}, not {want}")
    print(f"ci-changes: self-test passed: {len(cases)} cases", file=sys.stderr)


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    # --no-renames: a file that moved counts at its old place too.
    files = subprocess.run(["git", "diff", "--name-only", "--no-renames", "-z", *sys.argv[1:]], check=True, capture_output=True, text=True).stdout.split("\0")[:-1]
    for name, yes in affected(files).items():
        print(f"{name}={str(yes).lower()}")
        print(f"ci-changes: {len(files)} changed files, {name}: {'run' if yes else 'left out'}", file=sys.stderr)


if __name__ == "__main__":
    main()
