# Pieces with many open traces and many stores (ANU-72, step C): raw results

The findings are F173.1 to F173.6 in `docs/FINDINGS.md`, the decisions are D676 to D681 in `docs/PLAN.md`. One line of JSON per run: counts, bytes, CPU seconds and instructions only, never a text of a data set. NO time is in these files: the machine was shared.

Sides: `off` (pieces off), `base` (step B, commit `c9e9aec5`), `c1`, `c3`, `c7` (this step, `c7` is the code as it is now; the purse of the loads changed after `c1`, and a store with no piece yet loads since `c7`).

| file | what | made by |
|---|---|---|
| `shuffled.jsonl` | `small` and `real-swe-smith` in a random order (all, a half, a quarter of the traces): a load, its merges, the digest of its export | `scripts/mac.py`, the sets: `../anu72-pieces-win/scripts/part.py` |
| `sets.jsonl` | the seven data sets in their normal order | `scripts/mac.py` |
| `live.jsonl` | a quarter of `small` as live traffic with all its 22,774 traces open and a commit after each 2,000 events; with the account of the writer, with 8 MiB for it, and with a cache for 50,000 spans. At the end both indexes are merged into one segment each, so the sizes have no old versions in them | `MODE=live VARIANT=zstd9-b1048576-one scripts/mac.py` |
| `small-stores.jsonl` | the `dev` set, and the first 1,000 and 10,000 spans of five sets (`head -n`): off, before and now, each with both indexes merged into one segment | `VARIANT=zstd9-b1048576-one scripts/mac.py` (`dev` without `-one`) |
| `tenants.jsonl` | 100 stores in one process: the bytes of the process with a little traffic and after it, pieces off and on, before and now (`now` twice) | `TENANTS=100 SPANS=1000 TEXT=3000 cargo test --release -p magpiedb --test tenant_memory -- --ignored --nocapture measure` |
| `crash-c.jsonl` | the crash test with pieces; the tables of the traces are pushed out and loaded again between the kills. "The rounds of the crash test" below says which row is which | `scripts/crash.sh` |
| `after-merge.jsonl` | the code after the merge with main (2026-12-14): all of `small` in a random order (`off`, `merged`), 100 stores in one process, and the 11 runs of the crash test | `scripts/mac.py`, `measure` and `scripts/crash.sh`, as above |
| `merge-rule.jsonl` | what the merge rule of `traces/` (D679) costs a store with pieces off: the live traffic of `live.jsonl`, three runs with the engine of 0.2.1 (`main`, commit 39439c56, with the bench of this step) and three with this one (`now`) | `MODE=live VARIANT=zstd9-b1048576 ENV="MAGPIE_BENCH_WINDOW=1000000 MAGPIE_BENCH_COMMIT_EVERY=2000" scripts/mac.py` |
| `plants-c.txt` | the planted bugs and the tests that found each | `scripts/plants-c.py` |

The rounds of the crash test (`round`):
- `crash` to `crash3`: builds on the way.
- `crash4`: the code as it is now (11 runs, 144 kills). Two runs say `pass: false` with one reason: no kill came between the two commits of a commit, so the test did not see that moment. No accepted write was lost there.
- `crash5`: those two runs once more (32 kills). They saw that moment and pass.

In a row of `scripts/mac.py`: `L` is the bytes of the published files after the merges, `loaded` and `merged` the files, documents and deleted documents of both indexes before and after them.

`cpu` and `ginstr` the CPU seconds and the billions of instructions of the load (`/usr/bin/time -l` of macOS), `merge_ginstr` those of the merges, `footprint` the most memory of the process, `counts` what the writer did with the texts, `budget` its accounts, `env` the settings of the bench.
