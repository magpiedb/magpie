# Disk on text with few repeats (F71, ANU-72)

Bytes and counts only: no text of a data set, no dictionary. Every time in a run folder of this work is from a busy machine and is not a result. The findings: `docs/FINDINGS.md` F71.

| file | what |
|---|---|
| `parts-base-<set>-<on/off>.json` | `disk::parts` right after a fresh load (`magpie-bench ingest`, zstd9-b1048576), pieces on or off |
| `parts-scratch*-...`, `parts-nonorms-...`, `parts-rangecol-...`, `parts-lossless-...`, `parts-noprev-...` | the same after a load with a scratch build of `experiment.patch`: no switch, `MAGPIE_EXP_NO_NORMS=1`, `MAGPIE_EXP_RANGE_COLUMNS=1`, both, `MAGPIE_EXP_NO_PREVIEWS=1` |
| `parts-sstable-...` | a build of the workspace with `experiment-sstable.patch` (Tantivy feature `quickwit`: word lists as sstable) |
| `parts-one-segment-...` | the base store copied, `disk::merge_one`, then `disk::parts` |
| `parts-combo-...` | the combined load before the merge (its segments as written) |
| `parts-combo-one-segment-...` | `MAGPIE_EXP_NO_NORMS=1 MAGPIE_EXP_RANGE_COLUMNS=1`, variant zstd19-b1048576, then `disk::merge_one` |
| `sweep-<set>-<on/off>-<a/b>.json` | `disk::recompress` of the base store at the zstd levels and block sizes of `scripts/sweep.sh` |
| `dict-<set>-<on/off>.json`, `dict-level19-<set>-on.json` | `dict.py`: a zstd dictionary trained on 1 in 10 trace-hours, tested on the others (offline) |
| `dict-probe-small-on.json`, `dict_probe.py` | python-zstandard against the zstd CLI on 30 blocks, with the same dictionary |
| `rival-quickwit-mapping-<set>.json` | `disk::rival`: Quickwit's mapping (`bench/quickwit/index.yaml`) in Tantivy 0.27, FST word lists, one segment |
| `rival-quickwit-mapping-sstable-<set>.json` | the same built by `sstable-rival/` (Tantivy feature `quickwit`) |
| `rival-quickwit-mapping-magpie-tokenizer-<set>.json` | `disk::rival` with `DISK_TOKENIZER=magpie` |
| `first-try/` | the first `disk::rival` with two writer threads: WRONG (a trace was cut over two segments), kept as the record of the mistake |
| `table.py` -> `TABLES.md`, `F71-tables.md`, `summary.json` | the tables of F71 |
| `ledger.py` -> `query-checks.json` | the query checks of each run with pieces off (13 runs, 160 checks, all right): id, ok, status, counts; each note only as sha256 and length; no times |
| `load.sh`, `scripts/*.sh` | the runs, in this order: `base`, `sweep`, `exp`, `merge`, `rival-dict`, `rival2`, `exp2`, `sst`, `tok`, `dict19`, `combo` |

To run again: build `magpie-bench` and the test binary of `magpiedb` (`cargo test --release -p magpiedb --lib --no-run`) and copy both to `$TMPD` (`/tmp/magpie-disk-nonrepeat`: `magpie-bench`, `magpiedb-tests`; later scripts name the copies `magpiedb-tests2..4`); the scratch builds: apply a patch to a copy of the checkout and build with `CARGO_TARGET_DIR=/tmp/magpie-exp-target` (`experiment.patch`) or `/tmp/magpie-exp-sst-target` (`experiment-sstable.patch`); `dict.py` needs `zstandard==0.23.0` in a venv of its own (`/tmp/magpie-dict-venv`). The `docs` files of `disk::docs` hold the text of the store: they stay in `/tmp` and the scripts delete them.
