# Schema 12 (F72, ANU-72, D210 to D212)

Bytes and counts only: no text of a data set. No time of these runs is a result (other builders shared the machine). The findings: `docs/FINDINGS.md` F72.

| file | what |
|---|---|
| `parts-zstd9-b1048576-<set>-<off/on>.json` | `disk::parts` right after a fresh load of schema 12 (`magpie-bench ingest`, the default doc store), pieces off or on |
| `parts-zstd19-b1048576-one-<set>-<off/on>.json` | the same with the bench variant `zstd19-b1048576-one`: zstd 19 for the span blocks, then both indexes merged into one segment (`merge_to_one`, D212) |
| `table.py` -> `TABLES.md`, `summary.json` | the tables of F72, against main (F71's `results/disk-nonrepeat/parts-base-*`, schema 11) and F71's loads with the same trims (`parts-lossless-*`, `parts-combo-one-segment-*`) |
| `ledger.py` -> `query-checks.json` | the answer checks of the 8 runs (120 checks, all right): id, ok, status, counts; each note only as sha256 and length; no times |
| `run.sh` | one run: load, parts, Q1..Q8, and on `small` the extra load and Q12..Q23 (each query once); the store is deleted after |

To run again: `cargo build --release -p magpie-bench` and `cargo test --release -p magpiedb --lib --no-run`, copy the two binaries to `/tmp/s12` (`magpie-bench`, `magpiedb-tests`), then `results/schema12/run.sh <set> <off|on> [variant]` for each set, mode and variant (`zstd9-b1048576`, `zstd19-b1048576-one`), then `table.py` and `ledger.py`.
