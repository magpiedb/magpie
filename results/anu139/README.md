# ANU-139: the checks before release 0.2.0 (2026-12-12)

What they say: `docs/RELEASE-BAR.md`, `docs/FINDINGS.md` F146 to F148. Every text in the data is made up (`gen.py`).

- `summary.txt`: the result line of every check on the Mac (new code: `b49e940e`).
- `linux-11265888.txt`: every check again, from nothing, on Linux arm64 (AWS) with `main` at `11265888`: the output of `all_linux.sh`.
- `not-in-debug.txt`: the checks of F148, without and with the fix.
- `scripts/`: the checks as they ran, in a work folder `/tmp/rel-bar`. They name folders of that day: read them before a run.

| script | what it does |
|---|---|
| `gen.py` | the writes (as JSON calls and as OTLP) and the 1,753 questions |
| `drv.mjs`, `drv.py`, `rsdrv/`, `drv_http.py` | one driver for each door (Node, Python, Rust, the server): runs the calls of a file and writes the answers, one JSON line each |
| `cmp.py` | compares two answer files line by line; exit 1 on a difference that has no documented reason |
| `a3_server.sh`, `a3_libs.sh` | a store of 0.1.0 in the new code, more writes, a reopen, the way back |
| `a6_back.sh`, `a7_backup.sh`, `a8_s3.sh` | 0.1.0 opens a store of the new code; backups; S3 on MinIO |
| `big.mjs`, `a9_big.sh` | a bigger store of 0.1.0: 375,302 spans, 159 MB |
| `own-all.sh` | every check of the server with the binary that was built for this check |
| `kill_load.py`, `kill_check.py` | loads a server and kills it (SIGKILL); checks that every answered write is there once |
| `fixture_make.mjs`, `fixture_questions.py` | made `testdata/stores/v0.1.0-killed` with the npm package 0.1.0. The result is fixed: never made again |
| `claims.mjs` | the limits that the package READMEs name, run on a package |
| `newuser_srv.sh`, `linux_srv.sh`, `qs-*.sh`, `rust-door.sh` | the quick start on a clean machine |
| `linux.sh` | on a Linux arm64 machine: a release build of the new server, the steps of a new user, stores of 0.1.0 |
| `plant.sh` | three bugs planted in the engine: the test `release_0_1_0` must fail on each |
| `dbg.sh`, `dbg/main.rs` | a `not` around a phrase, with and without `--release`, with the crate 0.1.0 and the new one (F148) |
| `not_delete.sh`, `not_delete_way_out.sh` | deletes with a `not` in a debug build, and who can open the store after that (F148) |
| `not_fuzz.mjs`, `ask_all.py` | random filters with `not`, each answer checked by a second way to calculate it; every question to a server, and the requests that got no answer (F148) |
| `all_linux.sh`, `tenants.py`, `examples.py` | every check of part A, the limits and the new-user steps, from nothing, on one Linux arm64 machine |
| `build-all.sh` | the builds of the new code |

The raw files keep the working names of the finding: `F-R-1` to `F-R-3` are F146 to F148.
