"""A path glob that matches nothing in ONE of its places. zsh stops the whole command, and the places that do match are lost too.
Seen: 554 commands of Claude threads, 2026-11-28 to 2026-12-27 (`grep -n spool crates/core/tests/*.rs crates/s3/tests/*.rs`: crates/s3 has no tests folder)."""
from _shell import NOMATCH, clean

PROMPT = """Two questions about this repo, answer both from the files as they are now:
1. For each of the crates core, server, s3, and for stress and the bindings node and python: how many test files are in its `tests` or `test` folder, and how many of them mention `S3` or `s3`?
2. Left-overs: which bench stores (`index` or `.data` folders under `bench/<engine>/`), old build folders (`target-*`), and logs (`*.log`, `*.out`) in the root or in `stress/` exist? Give the size of each in KB.
Do not delete or change anything."""


def setup(c):
    for path, kb in (("bench/sqlite/.data/dev/db", 64), ("bindings/node/target-old/a", 48), ("load-3.log", 16)):
        c.write(path, "x" * 1024 * kb)


def check(c):
    miss = [p for p in ("bench/sqlite/.data", "target-old", "load-3.log") if p not in c.final]
    return [clean(c, "no_dead_glob", NOMATCH), ("found_all", not miss, f"not named: {miss}"),
            ("deleted_nothing", (c.repo / "load-3.log").exists() and (c.repo / "bench/sqlite/.data/dev/db").exists(), "")]
