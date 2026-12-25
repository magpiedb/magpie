#!/usr/bin/env python3
"""The tests of `magpie-server` in the parallel jobs `server` of ci.yml, as arguments of `cargo test -p magpie-server`.

    .github/server-tests.py <part>/<parts>

The test targets that `cargo metadata` lists are dealt out in turn, so the parts together have each of them once, a
new test file too. The first part also has the unit tests. `s3` is in no part: it needs a MinIO (the job `s3`).
"""

import json
import subprocess
import sys

ELSEWHERE = "s3"


def main():
    try:
        part, parts = (int(n) for n in sys.argv[1].split("/"))
    except (IndexError, ValueError):
        sys.exit(__doc__)
    if not 1 <= part <= parts:
        sys.exit(f"server-tests: FAIL: no part {part} of {parts}")
    out = subprocess.run(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], check=True, capture_output=True, text=True).stdout
    (pkg,) = [p for p in json.loads(out)["packages"] if p["name"] == "magpie-server"]
    tests = [t for t in pkg["targets"] if t["kind"] == ["test"]]
    off = [t["name"] for t in tests if not t.get("test", True) or t.get("required-features")]
    if off:
        sys.exit(f"server-tests: FAIL: test targets that a plain `cargo test` does not run: {off}")
    names = sorted(t["name"] for t in tests)
    if ELSEWHERE not in names:
        sys.exit(f"server-tests: FAIL: no test target {ELSEWHERE}: which job runs it now?")
    names.remove(ELSEWHERE)
    mine = names[part - 1 :: parts]
    print(f"server-tests: part {part} of {parts}: {len(mine)} of {len(names)} test targets, and {ELSEWHERE} in its own job", file=sys.stderr)
    print(" ".join((["--lib", "--bins"] if part == 1 else []) + [f"--test {n}" for n in mine]))


if __name__ == "__main__":
    main()
