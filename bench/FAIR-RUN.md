# The fair re-run (ANU-70)

The old table (`results/TABLES.md`) gave some rivals settings their own docs do not recommend. The harnesses below were changed so that each rival runs with its best documented settings for the version it pins. Each change has its doc link next to it in the harness and in the `settings` text of the result. The research that started it: `docs/market/9-rival-settings.md`. Nothing here is a result: no time and no size in this file.

## What to run

On a quiet machine (AGENTS.md Rule 2): AC power, no build, no test, no other agent.

```sh
npm install                         # root package.json (no lock file in git): DuckDB is now 2.0.1 (@duckdb/node-api 2.0.1-r.1)
bench/run-fair.sh dev all           # first: every answer must be correct (exit 0)
bench/run-fair.sh small all
bench/run-fair.sh heavy all
RESULTS=$PWD/results/fair node bench/report.mjs small
```

- Results go to `results/fair/` (not `results/`): the old files stay as they are, and one table holds only runs made back to back in one session (F21).
- `all` runs Magpie and the in-process engines with Docker off, then starts Docker Desktop, runs the server engines one container at a time, and quits Docker. `nodocker` and `docker` run one half.
- Exit 1 when an answer is wrong, a query fails or is missing, an engine fails, or a step passes `STEP_SECONDS` (default 4 h). The list of failed steps is at the end of `results/fair/run-<profile>.log`. Only a query the harness declares `unsupported` on purpose (LanceDB Q6) is a finding, not a failure (SPEC Rules); the text of a note never decides.
- A real data set (`real-*`) or `PRIVATE=1`: the harness output goes to `data/<profile>/run-fair-raw.log`, not to `results/`; the results log has the step lines with the sha256 and size of each step's output. `ONLY="sqlite duckdb:fts-art"` runs only those steps.
- Order: Magpie, SQLite, DuckDB, Tantivy, LanceDB, chDB; then ClickHouse, Quickwit, GreptimeDB, Postgres, ParadeDB, Elasticsearch, Doris, OpenObserve.

## What every harness now does (`bench/fair.mjs`)

- Writes to `$RESULTS` when it is set.
- Q4: the timed part is as before; then each trace is checked outside the timer, value by value: every span of the trace comes back once, and its 14 fields are equal to the data's line (`data/<profile>/q4-ref.ndjson`, made by `bench/q4-ref.mjs` from the data and checked against the truth's counts and bytes). The same check is in `bench/magpie`, `bench/node/run.mjs`, `bench/python/run.py` (`bench/fair.py`), `bench/tantivy` and `bench/chdb`. Before, most harnesses (Magpie's too) checked only the span count.
- Result fields: `durability` (the tier at the ack of a write: `RAM`, `OS-buffered`, `disk-synced`) and `durability_note`, `caches_off`, `disk_live_bytes` (the data and every index), `disk_store_bytes` (all that is needed to recover it), `disk_note`. `disk_bytes` is computed as before. `bench/report.mjs` shows the new columns (`-` for files that do not have them; Magpie's result has none yet).
- One runner for the 8 runs of each query (`runQueries`, `run_queries` in `bench/fair.py`): the query builds its answer (engine calls, client joins, filters, sorts) and the clock stops; then its check compares with the truth. Magpie, Tantivy, ClickHouse and Quickwit stop the clock the same way in their own loops. Probe: `node --import ./bench/fair-slow-truth.mjs bench/<engine>/run.mjs query ...` makes every read of a truth answer wait 200 ms; no query time may show it.
- Each record has `status`: `ok`, `fail` or `unsupported` (Magpie and Tantivy too). Every Q1..Q8 must be there (a missing one is a FAIL), and an empty `q4_traces` is refused. In `bench/report.mjs` a record of a new file without a status is FAIL; only the 70 old files pinned by sha256 in `bench/report-legacy.json` are read by the old rule.
- Exit 1 on a wrong answer, an error or a missing query, after the result file is written. An error in a result file is a code, a sha256 and a length (`errorNote`): an engine message can quote the data. `node bench/fair-test.mjs` and `python3 -I bench/fair_test.py` test these rules.
- Q4 integers are compared exactly: a boolean, an empty string, a fraction, NaN or Infinity is never a number of the data; a driver string of digits is.
- On macOS, plain `fsync()` does not empty the drive's cache; only `F_FULLFSYNC` does (Magpie's `Durability::Disk`). `disk-synced` covers both: the note of each engine says which call. In Docker the disk is the Linux VM's disk; whether its sync reaches the Mac disk as a full flush is not checked.

## The variants

| engine | variants (first = the fair default) | tier at ack | state |
|---|---|---|---|
| SQLite 3.50.4 (node:sqlite) | `fts5-disk` (WAL, synchronous=FULL, fullfsync), `fts5-os` (WAL, NORMAL), `fts5c0-*` (FTS5 `columnsize=0`) | disk-synced (F_FULLFSYNC) / OS-buffered | run on dev, 8/8 correct |
| DuckDB 2.0.1 + fts | `fts-art-full` (fsync_mode=FULL), `fts-art` (ART index on traceId), `fts`, `scan-art`, `scan`, `mastratext` | disk-synced: FULL = F_FULLFSYNC, the others plain fsync | run on dev, 8/8 correct |
| Tantivy 0.27.0 | `fair-lz4` (norms off, positions kept, explicit tokenizer, 256-byte word limit), `fair-zstd` (zstd 8, 1 MB blocks), old `default`, `merged1`, `shuffled`, `ordered` | disk-synced (F_FULLFSYNC per file) | run on dev, 8/8 correct |
| LanceDB 0.41.0 | `default` | OS-buffered (lance never fsyncs) | run on dev: 7 correct, Q6 `not supported` (it summed in JS), Q7 `client_side` |
| chDB 4.5.1 (core 26.11.1), NEW | `textindex-fsync`, `textindex`, `textindex-zstd3`, `textindex-frozen` (OPTIMIZE FINAL in the load) | disk-synced (fsync, not F_FULLFSYNC) / OS-buffered | run on dev, 8/8 correct; text index with positions works |
| ClickHouse 26.10.3.7 | `textindex-pos` NEW (typed columns, raw text, index with positions per field, `hasPhrase`; EXPERIMENTAL in the docs), old `textindex`, `mastra`; query and condition caches off in all | OS-buffered | changed, NOT run |
| Quickwit 0.9.3 | `default` (partial request cache 0, `node.yaml`) | disk-synced (as read in source) | changed, NOT run |
| GreptimeDB 1.3.1 | `fulltext-sync` (wal sync_write), `fulltext`; `matches()` per field (the indexed function), UNION of the fields | disk-synced / OS-buffered | changed, NOT run |
| Postgres 18.7 | `gin` (one vector per field, by expression), `gin-stored` (stored vectors) | disk-synced | changed, NOT run |
| ParadeDB 0.27.1 | `bm25` (all columns for sums and joins in the index, `pdb.simple`, `===` operators) | disk-synced | changed, NOT run |
| Elasticsearch 9.5.7 | `default`, `best_compression` (zstd codec, norms off) | disk-synced (translog request) | changed, NOT run |
| Doris 4.1.5 | `inverted` (stopwords none, all result caches off) | read at run time (OS-buffered with defaults) | changed, NOT run |
| OpenObserve 1.2.0 | `fts` (WAL fsync on, index result cache off) | disk-synced | changed, NOT run |

`mastra-duckdb` is not in the fair run: it measures Mastra's public API (another Q6, no text search), not an engine.

## Look at these first in the Docker runs

- Every Docker harness: run its query phase once with the probe `bench/fair-slow-truth.mjs` (above): the 200 ms must not show in any time. Their split of answer and check was only read, not run.
- ClickHouse `textindex-pos`: the DDL is accepted (SETTINGS clause, `preprocessor`, `support_phrase_search`), and Q3 passes.
- GreptimeDB: the UNION queries are correct, and `EXPLAIN ANALYZE` shows the full-text index in each arm.
- Postgres: Q3 on `heavy` (it failed before: the position limit); the plan uses the GIN indexes.
- ParadeDB: the index DDL builds; the `plans` in the result show which queries run in the index.
- Elasticsearch: Q7 on `heavy` pages over every trace now (exhaustive, `client_side`).
- Doris: `stopwords=none` in the DDL; `/api/show_config` answers; the compaction wait ends.
- Quickwit: `node.yaml` is accepted and the result shows the cache at 0.
- OpenObserve: the version comes from `/api/default/config`; the load with fsync on ends.

## Limits (for Linear ANU-81)

Known, not fixed in this ticket; none of them changes an answer of a run on `dev`, `small` or `heavy` today.

- The Q4 reference (`data/<profile>/q4-ref.ndjson`) is tied to the truth by span counts and bytes per trace, not by a hash of the source. A data file changed with the same counts and lengths would keep an old reference. Delete the file after `bench/gen.mjs` runs again.
- `bench/tantivy-deep` still checks Q4 by the span count of the first trace only (`src/main.rs`). It is an experiment, not a row of the table, and `run-fair.sh` does not run it: no claim of the value check holds for it.
- Q12..Q23 run for Magpie only; no rival harness has them. "Every answer correct" in `run-fair.sh` means Q1..Q8 for the rivals.
- A step stopped by `STEP_SECONDS` gets SIGALRM on the harness's shell only: a child process (an engine or a loader) may keep running into the next step. `docker_clean` removes containers only. Check `ps` after a time-out before the next timed step.
- Doris: the query cache of the NULL bitmap is not turned off by the session switches (`bench/doris/run.mjs`, settings note); Q7 (`error is not null`) may read it. Not verified.

## Not done in this ticket

- Q12..Q23 for the rivals (their harnesses run Q1..Q8 only).
- The six small trace stores (NightsWatchDB, IMBH, Zenith, WispTraceDB, Farfield, Pitot), the real data sets, runs with several queries at once.
- One memory budget for all engines (the limits are as before, written in `settings`).
- Substring indexes for Q12 (trigram, n-gram), codec sweeps, projections and sort orders: one change at a time, later.
