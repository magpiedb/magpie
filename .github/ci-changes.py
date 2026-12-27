#!/usr/bin/env python3
"""Which jobs of ci.yml can a change affect? Lines `engine=true|false`, `server=...`, `bindings=...` for $GITHUB_OUTPUT.

    .github/ci-changes.py <base commit> <head commit>
    .github/ci-changes.py --self-test

`engine`: the tests of magpiedb and of our Tantivy, the release check. `server`: magpie-server, magpie-s3, the viewer,
the end-to-end runs. `bindings`: the Node and Python packages, the benchmark checks. A job is left out only when EVERY
changed file is under a path below that says so; a path that is not here (`Cargo.lock`, `testdata/`, `scripts/`, a
workflow, a new folder) runs everything. ci.yml asks for a pull request and for a push to main; once a week it runs
everything.
"""

import subprocess
import sys

# Text for people and old results. `packages_pack` checks the pages (check-walls.py) and always runs. The other jobs read
# none of these, but for the pages in SERVER_READS and BINDINGS_READ.
TEXT = ("docs/", "docs-site/", "results/", "proofs/", "deploy/", "README.md", "CHANGELOG.md", "AGENTS.md", "CLAUDE.md", "CONTRIBUTING.md", "CODE_OF_CONDUCT.md", "SECURITY.md")
# `every_setup_is_in_the_docs` (crates/server/src/setup.rs) has them in the binary of the tests.
SERVER_READS = ("docs/guide/opentelemetry.md", "docs-site/agent-setup.mdx")
# `test_the_types_that_the_docs_import` (bindings/python/tests/test_types.py) reads every page.
BINDINGS_READ = ("docs/", "docs-site/", "README.md")
# No crate, test or script of the engine jobs reads a file of these.
NOT_ENGINE = ("crates/server/", "crates/s3/", "crates/s3-fault/", "web/viewer/", "integrations/", *TEXT)
# No job of ci.yml reads a file of `integrations/`.
NOT_SERVER = ("integrations/", *TEXT)


def affected(files):
    # No file at all is no answer: everything runs.
    engine = not files or not all(f.startswith(NOT_ENGINE) for f in files)
    return {
        "engine": engine,
        "server": not files or not all(f.startswith(NOT_SERVER) and f not in SERVER_READS for f in files),
        "bindings": engine or any(f.startswith(BINDINGS_READ) for f in files),
    }


def self_test():
    everything, server, bindings, nothing = (True, True, True), (False, True, False), (False, False, True), (False, False, False)
    cases = [
        ([], everything),
        (["crates/core/src/store.rs"], everything),
        (["Cargo.lock", "crates/server/Cargo.toml"], everything),
        (["crates/server/src/main.rs", "crates/core/src/lib.rs"], everything),
        (["a-new-folder/x"], everything),
        ([".github/workflows/ci.yml"], everything),
        (["integrations/grafana-datasource/package.json", "testdata/query-examples.json"], everything),
        (["crates/server-new/x.rs"], everything),
        (["docs/FINDINGS.md", "crates/core/AGENTS.md"], everything),
        (["results/x.json", "scripts/mcp-demo-runs.jsonl"], everything),
        (["LICENSE"], everything),
        (["docs-new/x.md", "README.mdx"], everything),
        (["crates/server/src/main.rs"], server),
        (["web/viewer/package.json", "web/viewer/pnpm-lock.yaml"], server),
        (["integrations/grafana-datasource/package.json", "crates/s3/src/lib.rs"], server),
        (["crates/server/src/api.rs", "results/x/README.md", "CHANGELOG.md"], server),
        (["crates/server/src/api.rs", "docs/FINDINGS.md"], (False, True, True)),
        (["docs-site/agent-setup.mdx"], (False, True, True)),
        (["docs/guide/opentelemetry.md", "results/x.json"], (False, True, True)),
        (["docs/FINDINGS.md", "docs-site/limits.mdx", "README.md"], bindings),
        (["integrations/grafana-datasource/package.json"], nothing),
        (["results/x.json", "CHANGELOG.md", "deploy/grafana/README.md"], nothing),
    ]
    for files, want in cases:
        got = tuple(affected(files).values())
        if got != want:
            sys.exit(f"ci-changes: SELF-TEST FAILED: {files}: (engine, server, bindings) is {got}, not {want}")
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
