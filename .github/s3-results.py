#!/usr/bin/env python3
"""Every S3 test of magpie-server passed against MinIO, between its two runs (crates/s3/AGENTS.md, "MinIO and tests").

    .github/s3-results.py <normal.json> ... <upgrade.json>

<normal.json> ...: S3_TEST_RESULT of `cargo test -p magpie-server --test s3` (the tests of an upgrade and of packs
print NOT RUN there), in one file or, when jobs share the tests, one for each job. <upgrade.json>, the last:
S3_TEST_RESULT of `--features test-pack-thread --test s3 -- upgrade pack_` with `MAGPIE_OLD_BIN` (the released 0.4.0).
The list of tests comes from `const TESTS` in crates/server/tests/s3.rs: a test that neither run passed is a failure,
also a new one. The last line says OK or FAIL; the exit code is 0 or 1.
"""

import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "crates/server/tests/s3.rs"
LOCAL = "MinIO on localhost"


def listed():
    text = SOURCE.read_text()
    block = re.search(r"^const TESTS: &\[\(&str, Test, Needs\)\] = &\[\n(.*?)^\];", text, re.S | re.M)
    if not block:
        raise SystemExit(f"FAIL: no `const TESTS` list in {SOURCE.relative_to(ROOT)}")
    names = re.findall(r'^\s*\("([a-z0-9_]+)",', block.group(1), re.M)
    if len(names) != len(set(names)):
        raise SystemExit("FAIL: a name is twice in `const TESTS`")
    return set(names)


def read(path, errors):
    try:
        run = json.loads(pathlib.Path(path).read_text())
    except (OSError, ValueError) as e:
        errors.append(f"{path}: {e}")
        return None
    ok = {t["test"] for t in run["tests"] if t["result"] == "ok"}
    not_run = {t["test"] for t in run["tests"] if t["result"].startswith("not run")}
    other = {t["test"] for t in run["tests"]} - ok - not_run
    if not run["service"].startswith(LOCAL):
        errors.append(f"{path}: ran against {run['service']!r}, not the local MinIO")
    if run["failed"] or other:
        errors.append(f"{path}: {run['failed']} failed: {', '.join(sorted(other))}")
    if (run["passed"], run["notRun"]) != (len(ok), len(not_run)):
        errors.append(f"{path}: its counts (passed {run['passed']}, notRun {run['notRun']}) are not those of its list")
    print(f"{path}: {len(ok)} passed, {run['failed']} failed, {len(not_run)} not run")
    return ok, not_run


def main():
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    errors = []
    names = listed()
    parts, upgrade = [read(path, errors) for path in sys.argv[1:-1]], read(sys.argv[-1], errors)
    if all(parts) and upgrade:
        upgrade_ok, upgrade_not_run = upgrade
        normal_ok, normal_not_run = (set().union(*sets) for sets in zip(*parts))
        if upgrade_not_run:
            errors.append(f"the run with the old server did not run: {', '.join(sorted(upgrade_not_run))}")
        if not upgrade_ok:
            errors.append("the run with the test format passed no test")
        if normal_not_run != upgrade_ok:
            errors.append(
                "the tests not run in the normal build are not the tests the build with the test format passed: "
                f"only not run: {sorted(normal_not_run - upgrade_ok)}; only passed there: {sorted(upgrade_ok - normal_not_run)}"
            )
        missing = names - normal_ok - upgrade_ok
        if missing:
            errors.append(f"{len(missing)} tests of const TESTS passed in neither run: {', '.join(sorted(missing))}")
        unknown = (normal_ok | upgrade_ok) - names
        if unknown:
            errors.append(f"passed tests that const TESTS does not list: {', '.join(sorted(unknown))}")
        passed = len((normal_ok | upgrade_ok) & names)
    for e in errors:
        print(f"s3-results: {e}")
    if errors:
        print("FAIL: the S3 tests did not all pass against MinIO")
        sys.exit(1)
    print(f"OK: all {passed} S3 tests of const TESTS passed against MinIO ({len(normal_ok)} normal, {len(upgrade_ok)} with the old server)")


if __name__ == "__main__":
    main()
