# The fair re-run (ANU-70)

The old table (`results/TABLES.md`) gave some rivals settings their own docs do not recommend. The harnesses below were changed so that each rival runs with its best documented settings for the version it pins. Each change has its doc link next to it in the harness and in the `settings` text of the result. The research that started it: `docs/market/9-rival-settings.md`; the preparation of the run (versions, caches, disk boundaries, the checklist): the ANU-70 research report of 2026-12-03 (sections 2 to 6). Nothing here is a result: no time and no size in this file.

The first fair harness wrote two disk numbers, `disk_live_bytes` and `disk_store_bytes`. They mixed allocated blocks, relation sizes, used pages and parts of folders, so they do not compare between engines: no disk ranking may be made from them. The harnesses now write the three sizes of "Disk" below; files that have only the old fields keep their old labels in the tables (`bench/report.mjs`).

## What to run

On a quiet machine (AGENTS.md Rule 2): AC power, no build, no test, no other agent.

```sh
pnpm install --frozen-lockfile      # root package.json + pnpm-lock.yaml: DuckDB 2.0.1 (@duckdb/node-api 2.0.1-r.1), LanceDB 0.41.0
bench/run-fair.sh dev all           # first: every answer must be correct and the manifest publishable (exit 0)
bench/run-fair.sh small all
bench/run-fair.sh heavy all
RESULTS=$PWD/results/fair node bench/report.mjs small
```

- Results go to `results/fair/` (not `results/`): the old files stay as they are, and one table holds only runs made back to back in one session (F21).
- `all` runs Magpie and the in-process engines with Docker off, then starts Docker Desktop if it is off and runs the server engines one container at a time. The runner never stops Docker: it is shared with other sessions and their containers (quit it yourself when no one needs it). `nodocker` and `docker` run one half.
- Order: Magpie, SQLite, DuckDB, Tantivy, LanceDB, chDB; then ClickHouse, Quickwit, GreptimeDB, Postgres, ParadeDB, Elasticsearch, Doris, OpenObserve. `ONLY="sqlite duckdb:fts-art"` plans only those steps (the manifest records it).
- Settings that change what a harness runs and that the plan does not name are refused before anything starts: `PIECES`, `MASK`, `CUT`, `MAGPIE_BENCH_RUNS`, `MAGPIE_DURABILITY`, `MAGPIE_BENCH_REOPEN_AT`, `FAIR_STORE`.
- Old stores and containers: the old harnesses left stopped containers named `tracestore-<engine>` and stores in `bench/<engine>/.data/<profile>-<variant>` with no owner record. The new names (`tracestore-<engine>-<run id>`) and the run's store folders (`.../<run id>/...`) never meet them, so nothing old is touched. A hand run of a harness refuses an old store with no owner record: remove such folders by hand if they are yours.
- A real data set (`real-*`) or `PRIVATE=1`: the harness output goes to `data/<profile>/run-fair-raw.log`, not to `results/`; the results log has the step lines with the sha256 and size of each step's output.

## How a run is kept clean (`bench/run-fair.sh`)

- **Builds first.** Magpie, Tantivy and the chDB venv are built before the first step; the harnesses then skip their own build (`FAIR_PREBUILT=1`). DuckDB's `INSTALL fts` runs before its load timer; `LOAD fts` is timed.
- **One step, one process group** (`bench/fair-step.mjs`). Each step leads a new process group. At `STEP_SECONDS` (default 4 h: a safety cap, not a planned time) the whole group gets SIGTERM, then SIGKILL after the grace time (20 s); exit 124. An interrupt of the supervisor (SIGINT, SIGTERM) starts the same stop at once (exit 130/143, code `INTERRUPTED`): a leader that ignores the signal cannot hold the step. A process still in the group after the harness ended is a failure (exit 125) and is stopped; if it cannot be stopped (exit 126) the run stops. Before this, the time limit reached the harness's shell only: a child that ignores SIGTERM lived on into the next step (shown with the old `perl alarm` line on 2026-12-03). Nothing is killed by name or pattern: several sessions share this Mac.
- **Containers of this run only** (`bench/lane.sh`). Every container gets the labels `magpie.fair=1` and `magpie.fair.run=<run id>` and the name `tracestore-<engine>-<run id>`. A container is removed only when its run label is exactly this run's, and only by the id that was checked (a container that takes the name in the meantime is not touched). A container of another run, stopped or not, or one with no label, is refused and reported, never removed. Every docker call is checked: a failed listing, removal or check is a failed cleanup, never "clean". After each server step the runner removes the run's containers and checks that none is left; the result (`cleanup:...` OK or `CLEANUP_FAILED`) goes into the manifest, and a failure stops the run before any store is touched. A harness whose cleanup fails exits 97.
- **Stores: ownership first** (`bench/fair-store.mjs`). A harness acquires its store before it changes any file: in a fair run the store is `bench/<engine>/.data/<run id>/<profile>-<variant>` (Magpie and Tantivy `index/<run id>/...`), so two runs never share one; next to it an owner record (run id, pid and start time of the harness). A store with no owner record, or whose holder process still runs, is refused (exit 3) and not touched. After the step the runner removes the store only when its owner record names this run (`release:...` in the manifest; `RELEASE_REFUSED` otherwise); a refused step never deletes anything. `KEEP_STORES=1` keeps the stores. A harness run by hand uses `.../<profile>-<variant>` and replaces only the store of a finished hand run.
- **Exit 1** when an answer is wrong, a query fails or is missing, a step fails, times out or leaves a process, or a check of the manifest fails.

### The manifest (`bench/fair-manifest.mjs`)

`$RESULTS/manifest-<profile>-<part>.json`, written before the first step and completed after the last. Hashes, counts and fixed codes only: never a text of a data set.

- Inputs first: the runner makes every input the plan reads (the extra data of Magpie's Q12..Q23, `bench/extra.mjs`) BEFORE `begin`; `begin` refuses to start when one is missing, and a harness never makes an input in a fair run.
- `begin`: run id, git commit (and whether the tree had changes), host (OS, CPUs, memory, power line of `pmset`), tools (Node and the SQLite it bundles, pnpm, rustc, the chDB venv's Python, Docker), the server lane, the required inputs and every input (`spans.ndjson`, `truth.json`, `q4-ref.ndjson`, `extra.ndjson`, `truth-extra.json`: sha256, bytes, lines), the sha256 of every harness and config file of `bench/` and of the lock files (`config_sha256` over all), and the planned steps. The runner exports the run id and `config_sha256`; every result file carries them (`fair_run`).
- `finish`, fail-closed: for each planned step, its exit code and fixed failure codes, the sha256 of its result file and the status of each query. `publishable: true` only when every planned step exited 0 and its result file passes `checkResult`:
  - the result belongs to THIS run: `fair_run.run_id` and `fair_run.config_sha256` are the manifest's (an old file of the same name is refused);
  - every expected query is there: Q1..Q8, and Magpie's Q12..Q23 (not on a real data set); `ok`, or `unsupported` only where `ALLOWED_UNSUPPORTED` says (LanceDB Q6); each ok query has a cold time and exactly 7 warm times, finite and not negative; Magpie ran 8 repetitions (`runs_per_query`, `runs_per_query_extra`);
  - the disk contract: headline `after-load`, an `after-queries` snapshot, every snapshot complete with its real sizes, L either a size with its exact flag and method or null with a reason;
  - `durability` with its note; the cache evidence of its engine (`CACHE_EVIDENCE`: the values read back, a hit counter that did not move); the runtime record (the container for a server, the peak RSS for an engine in process);
  - for a real data set or `PRIVATE=1`, no needle of the truth in a result file (a common word can give a false alarm: then check the file by hand);
  - and for the run: every runner check OK (container cleanup, store release), every required input hashed at `begin` and unchanged (size and time), and the harness and config files still the hashed ones.
- Codes: `OK`, `EXIT_<n>`, `TIMEOUT`, `INTERRUPTED`, `LEFTOVER_PROCESSES`, `CLEANUP_FAILED`, `RELEASE_REFUSED`, `NOT_RUN`, `MISSING_RESULT`, `BAD_RESULT_JSON`, `STALE_RESULT`, `QUERY_<id>_MISSING`, `QUERY_<id>_FAIL`, `QUERY_<id>_TIMES`, `REDUCED_RUNS`, `UNSUPPORTED_NOT_ALLOWED_<id>`, `NO_DISK_CONTRACT`, `DISK_PHASES`, `DISK_INCOMPLETE`, `DISK_SIZE_NULL`, `DISK_PUBLISHED`, `NO_DURABILITY`, `NO_CACHES_CHECKED`, `NO_CACHE_EVIDENCE`, `NO_RUNTIME`, `PRIVATE_TEXT`.

## Disk: three sizes (`bench/fair-disk.mjs`, contract `fair-disk-2`)

Every result file (Magpie's too) has three sizes, each on its own, never folded into one number:

| field | name | what it counts |
|---|---|---|
| `folder_file_bytes` | W | the lengths (`st_size`) of every regular file under the store's roots: data, WAL, metadata, caches, logs, old files, leftovers. Each inode once; symlinks not followed. |
| `folder_allocated_bytes` | A | what the host file system allocated for the same roots: one `du -sk` over all roots (macOS host, APFS; for a server: the host side of the bind mount, not the Docker VM disk). |
| `published_file_bytes` | L | the engine's live data: the files its manifest or catalog names now. `published_exact: true` = file lengths of named files; `false` = a figure of the engine's API (a proxy). `null` with a reason when not established. |

- **Roots.** One folder per variant, and every folder the engine writes to is under it (a server: every bind mount, also log folders where the image writes logs to files). Nothing of the benchmark is inside: state files (`<store>.ingest.json`), lane records (`<store>.lane.json`), logs and results are next to it. Binaries, images, dependencies and input data are outside for every engine. What stays outside on purpose (a log to stdout) is in the snapshot's `boundary`.
- **One state for every engine (the rule).** The headline sizes are those of the `after-load` snapshot: the load is done (indexes, compaction, checkpoint, publication: the engine's readiness), the engine is OPEN, and no query has run. Servers: the load-side server, still running (Quickwit: its loader is a separate process that exits, so the query server after its start, before any query). Engines in process: the load process with its store still open (SQLite and DuckDB connections after the checkpoint, the LanceDB table, the chDB session, the Tantivy index after its merges). Magpie: its readiness is `Store::close` (it waits for the merges; there is no other wait), so its open state is the store opened again read-only, before any query. Extra, labelled observations, never in the headline: `after-load-closed` for SQLite and DuckDB (a close deletes their WAL and shared-memory files) and `after-queries` for every engine. `diskFields` refuses another headline; the manifest refuses it (`DISK_PHASES`); `bench/report.mjs` shows W, A and L only for this state (`-` for any other).
- **Breakdown.** W by kind: `data`, `wal`, `metadata`, `cache`, `logs`, `temp`, `trash`, `other`, with bytes and files each (`by_kind`). The rules are per engine (`RULES` in `bench/fair-disk.mjs` for the engines in process; in each server harness for the others).
- **A folder that holds still.** Each attempt walks the roots, runs `du`, and walks again; the two walks must have seen the same folder (every path, device and inode, size and modification time). A change (a new file in a folder already listed, a file that grew after it was measured) means a new attempt, 1 s later, at most 5; a folder that never holds still is `UNSTABLE`. A walk that did not throw is not proof that nothing changed.
- **Fail closed.** A missing root is an error. A symlink whose target is outside the roots or missing, a file that cannot be read, a folder that keeps changing, a failed `du`, or an L above W make the snapshot incomplete: W and A are then `null` with problem codes, never a smaller number. A named file of L that is missing is an error, never 0. Named files count once per device and inode in every harness (also the Rust ones).
- **Legacy.** `disk_bytes` stays, computed as before, only as a labelled legacy field (`disk_bytes_legacy` says what it counted). It differs by engine: never compare it between engines.
- **One implementation.** The JS harnesses import `bench/fair-disk.mjs`; the Rust (Magpie, Tantivy) and Python (chDB) harnesses call its CLI (`snapshot`, `fields`).

| engine | L method | exact | phase |
|---|---|---|---|
| Magpie | the segment files that `meta.json` and `traces/meta.json` name (`CommitPoint::files`) | yes | after-load (opened read-only after its close) |
| SQLite | `st_size` of the db file after `wal_checkpoint(TRUNCATE)` (busy 0, every frame), connection open; used pages are a cross-check | yes | after-load (+ after-load-closed) |
| DuckDB | `st_size` of the db file after `CHECKPOINT`, WAL checked empty, connection open; used blocks are a cross-check | yes | after-load (+ after-load-closed) |
| Tantivy | the segment files `meta.json` names (`list_segment_files`, the delete file only for a segment with deletes), not a file-name prefix | yes | after-load |
| LanceDB | `table.stats().totalBytes` (manifest sizes; not deletion files: their count is a cross-check) | no | after-load |
| chDB | every file under the paths of the active parts (`system.parts`), read strictly (a folder that cannot be read is an error, not skipped), the part list equal before and after the walk, no merge running, the files not less than `bytes_on_disk`; else null with the reason (3 tries) | yes, or null | after-load |
| ClickHouse | every file under the paths of the active parts of both tables (`system.parts`, container path mapped to the host), `bytes_on_disk` as cross-check | yes | after-load |
| Quickwit | the `.split` files of the Published splits (splits API, paginated; their count checked against `describe`), `size_published_splits` as cross-check | yes | after-load (in the query server, before the queries) |
| GreptimeDB | the visible SST and index files of `information_schema.ssts_manifest`, stat'ed on the host; only when that query fails, `region_statistics` marked a proxy | yes (proxy fallback) | after-load |
| OpenObserve | the stream statistics `compressed_size + index_size + mindex_size` (MiB x 1048576): the file-list sizes, not stat'ed files. They refresh every 600 s: the load waits up to 21 min, outside every timer, for statistics that count every span, else `null` | no | after-load (after that wait) |
| Postgres | `pg_total_relation_size('spans')`: the server stats every file of every fork of the table, TOAST and indexes | yes | after-load |
| ParadeDB | the same, with the bm25 index; a PROXY until it is verified that pg_search 0.27.1 keeps all of its index in its relation files (the bm25 relation size is a cross-check) | no | after-load |
| Elasticsearch | `_stats` `primaries.store.size_in_bytes` (not reconciled with the files of the last Lucene commit: OPEN) | no | after-load |
| Doris | sum of `TABLET_LOCAL_SIZE` of the table's tablets (`information_schema.backend_tablets`) | no | after-load |

For ClickHouse, Quickwit and GreptimeDB the list of parts or splits is read before and after the walk; a change (a merge of the server) makes the walk run again (3 times at most, then the step fails).

A table of disk compares engines at ONE of the three sizes and says which. An L with `exact: false` is marked `~` in `bench/report.mjs`.

## Caches

Answer caches and intermediate-result caches are off; ordinary data caches (pages, blocks, decoded columns, index readers, the OS file cache) stay on for the warm runs. The query process reads the settings back in its own session before the first timed query (`checkSettings` in `bench/fair.mjs`, `check_settings` in `bench/fair.py`): a value that is not the one asked for stops the harness before any time. What was read is in `caches_checked`; an engine with no such cache says so there.

| engine | off, and read back |
|---|---|
| ClickHouse, chDB | `use_query_cache=0`, `use_query_condition_cache=0` (`system.settings` / `getSetting` in the query session); ClickHouse: the four query-cache and condition-cache events must stay 0 after the queries |
| Quickwit | `searcher.partial_request_cache_capacity` AND `searcher.predicate_cache_capacity` = 0 (`node.yaml`; the predicate cache keeps the matching documents per split and query: an intermediate-result cache, on before this round), read from `searcher_config` of `GET /api/v1/config` (the old harness read a key v0.9.3 does not have, so it checked nothing); after the queries the hit counters of both caches in `/metrics` (`bench/quickwit/metrics.mjs`): a hit fails the run, and a failed answer or a missing counter is `unknown`, never 0 hits, and fails it too |
| GreptimeDB | the four result caches at 0 (`standalone.toml`) and `wal.sync_write` of the variant, read from `GET /config` |
| OpenObserve | `ZO_RESULT_CACHE_ENABLED=false`, `ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false`, `ZO_FEATURE_QUERY_STREAMING_AGGS=false`. v1.2.0 has no endpoint that returns the two cache switches: `streaming_aggregation_enabled` of `/api/default/config` must be false, the result-cache counters of `/node/status` must stay 0, and the container env is recorded as labelled evidence |
| Elasticsearch | `index.requests.cache.enable=false`, `index.queries.cache.enabled=false` (`_settings`), `request_cache=false` on each search; the hit counters before and after the queries must not move |
| Doris | `enable_sql_cache`, `enable_query_cache`, `enable_condition_cache`, `enable_inverted_index_query_cache` = false (`SHOW VARIABLES` in the query connection). Known gap: the NULL-bitmap read (Limits) |
| Postgres, ParadeDB | no answer cache exists; `pg_settings` of the session recorded (ParadeDB: every `paradedb.%` setting too) |
| SQLite, DuckDB, LanceDB, Tantivy, Magpie | no answer cache exists; SQLite and DuckDB record the page/memory settings of the query connection |

## Resources: one server lane, native engines measured

- **Server lane** (`bench/lane.sh`): every server container has the same limit, `SERVER_MEM` (default 6g) and `SERVER_CPUS` (default 8), swap off (`--memory-swap` = `--memory`). Quickwit had no limit before. Each engine's own budgets are sized in the lane with the same ratios as before: Elasticsearch heap 1/2, Doris FE heap 1/4 and BE `mem_limit` 65%, Postgres and ParadeDB `shared_buffers` 1/4 and `effective_cache_size` 3/4. `bench/run-fair.sh` checks that the Docker VM has at least these CPUs and more memory. `runtime.container` of each result: image reference, image id and repo digests, platform, and the limits as Docker applied them (`lane_record` fails when they are not the lane's).
- **Native engines** run in the harness process with no memory cap (macOS has none per process). `runtime.memory`: the peak RSS (`ru_maxrss`) of the load process and of the query process. It counts mapped file pages, so it is not the engine's own heap (docs/agents/lessons.md). Embedded and server engines are two groups: their times include different work (a network protocol for the servers).

### Version lanes

- **pinned** (default, the reproducible lane): the versions in the table of "The variants". Results in `results/fair/`.
- **latest** (`LANE=latest bench/run-fair.sh ...`; `bench/lanes/latest.env`): only the versions change, so a version change is never read as a tuning change: PostgreSQL 19.0, GreptimeDB v1.3.2 (images, tags checked on Docker Hub on 2026-12-03), LanceDB 0.42.1 (its own `bench/lanes/latest/package.json` and lock). Results in `results/fair-latest/`. CONFIGURED, NOT RUN. Install its packages first: `(cd bench/lanes/latest && pnpm install --frozen-lockfile)`.
- Each server harness takes its image from `<ENGINE>_IMAGE` (default: the pin). The digest of what ran is in the result file.

## The timed part

One runner for the 8 runs of each query (`runQueries` in `bench/fair.mjs`, `run_queries` in `bench/fair.py`; Magpie, Tantivy, ClickHouse and Quickwit stop the clock the same way in their own loops). Inside the timer: every engine call and every piece of client work an answer needs: joins, sets, sorts, tie fetches, pagination, decoding, field mapping, building the answer. Outside: only the comparison with the truth. A timeout or an error is a FAIL (status `fail`), never `unsupported`. Fixed in this round:

- LanceDB Q4: `toArray()` gives lazy Arrow row proxies; the check decoded most fields. Now `toJSON()` decodes every field inside the timer.
- Postgres and ParadeDB Q4: the mapping of the lowercased column names to the 14 fields ran in the check; now inside the timer.
- Elasticsearch: a Q4 trace larger than the result window, or a Q6 terms aggregation that would cut models, fails inside the timer (before: the window was checked in the check).
- Tantivy: the diagnostic run of Q4 with a 1-block doc store cache ran between Q4 and Q5 and could change the warmth of Q5; it now runs after Q8 (`q4_doc_cache_1_block`).
- Probe: `node --import ./bench/fair-slow-truth.mjs bench/<engine>/run.mjs query ...` makes every read of a truth answer wait 200 ms; no query time may show it.

## What every harness does (`bench/fair.mjs`)

- Writes to `$RESULTS` when it is set.
- Q4: the timed part is as before; then each trace is checked outside the timer, value by value: every span of the trace comes back once, and its 14 fields are equal to the data's line (`data/<profile>/q4-ref.ndjson`, made by `bench/q4-ref.mjs` from the data and checked against the truth's counts and bytes). The same check is in `bench/magpie`, `bench/node/run.mjs`, `bench/python/run.py` (`bench/fair.py`), `bench/tantivy` and `bench/chdb`.
- Result fields (`fairFields`): `durability` (the tier at the ack of a write: `RAM`, `OS-buffered`, `disk-synced`) and `durability_note`, `caches_off`, `caches_checked`, the disk contract (above), `runtime`. `fairFields` refuses the old `disk_live_bytes`, `disk_store_bytes` and `disk_note`.
- Each record has `status`: `ok`, `fail` or `unsupported` (Magpie and Tantivy too). Every Q1..Q8 must be there (a missing one is a FAIL), and an empty `q4_traces` is refused. In `bench/report.mjs` a record of a new file without a status is FAIL; only the 70 old files pinned by sha256 in `bench/report-legacy.json` are read by the old rule.
- Exit 1 on a wrong answer, an error or a missing query, after the result file is written. An error in a result file is a code, a sha256 and a length (`errorNote`): an engine message can quote the data. `node bench/fair-test.mjs` and `python3 -I bench/fair_test.py` test these rules, the disk contract, the step supervisor and the manifest.
- Q4 integers are compared exactly: a boolean, an empty string, a fraction, NaN or Infinity is never a number of the data; a driver string of digits is.
- On macOS, plain `fsync()` does not empty the drive's cache; only `F_FULLFSYNC` does (Magpie's `Durability::Disk`). `disk-synced` covers both: the note of each engine says which call. In Docker the disk is the Linux VM's disk; whether its sync reaches the Mac disk as a full flush is not checked.

## The variants

Versions: the pin of the pinned lane; the version the engine reports at run time is in `version` of each result, the image digest in `runtime.container`, package versions in `runtime` or `packages`. Old result files in `results/` say DuckDB 1.5.2 because `pnpm-lock.yaml` still pinned `@duckdb/node-api` 1.5.2-r.2 while `package.json` asked 2.0.1-r.1 (lock fixed 2026-12-03): they are not results of the current pin. SQLite has no pin of its own: it is the one the running Node bundles (Node 24.11.0 bundles 3.50.4; old result files say 3.53.4 with Node 24.21.0).

| engine | variants (first = the fair default) | tier at ack | state |
|---|---|---|---|
| SQLite (node:sqlite, the running Node's) | `fts5-disk` (WAL, synchronous=FULL, fullfsync), `fts5-os` (WAL, NORMAL), `fts5c0-*` (FTS5 `columnsize=0`) | disk-synced (F_FULLFSYNC) / OS-buffered | run on dev, 8/8 correct |
| DuckDB 2.0.1 + fts | `fts-art-full` (fsync_mode=FULL), `fts-art` (ART index on traceId), `fts`, `scan-art`, `scan`, `mastratext` | disk-synced: FULL = F_FULLFSYNC, the others plain fsync | run on dev, 8/8 correct |
| Tantivy 0.27.0 | `fair-lz4` (norms off, positions kept, explicit tokenizer, 256-byte word limit), `fair-zstd` (zstd 8, 1 MB blocks), old `default`, `merged1`, `shuffled`, `ordered` | disk-synced (F_FULLFSYNC per file) | run on dev, 8/8 correct |
| LanceDB 0.41.0 | `default` | OS-buffered (lance never fsyncs) | run on dev: 7 correct, Q6 `unsupported` (declared), Q7 `client_side` |
| chDB 4.5.1 (core 26.11.1) | `textindex-fsync`, `textindex`, `textindex-zstd3`, `textindex-frozen` (OPTIMIZE FINAL in the load) | disk-synced (fsync, not F_FULLFSYNC) / OS-buffered | run on dev, 8/8 correct |
| ClickHouse 26.10.3.7 | `textindex-pos` (typed columns, raw text, index with positions per field, `hasPhrase`; EXPERIMENTAL in the docs), old `textindex`, `mastra`; query and condition caches off in all | OS-buffered | changed, NOT run |
| Quickwit 0.9.3 | `default` (partial request and predicate caches 0, `node.yaml`) | disk-synced (as read in source) | changed, NOT run |
| GreptimeDB 1.3.1 | `fulltext-sync` (wal sync_write), `fulltext`; `matches()` per field (the indexed function), UNION of the fields | disk-synced / OS-buffered | changed, NOT run |
| Postgres 18.7 | `gin` (one vector per field, by expression), `gin-stored` (stored vectors) | disk-synced | changed, NOT run |
| ParadeDB 0.27.1 | `bm25` (all columns for sums and joins in the index, `pdb.simple`, `===` operators) | disk-synced | changed, NOT run |
| Elasticsearch 9.5.7 | `default`, `best_compression` (zstd codec, norms off) | disk-synced (translog request) | changed, NOT run |
| Doris 4.1.5 | `inverted` (stopwords none, all result caches off) | read at run time (OS-buffered with defaults) | changed, NOT run |
| OpenObserve 1.2.0 | `fts` (WAL fsync on, index result cache off) | disk-synced | changed, NOT run |

"run on dev" above: the untimed `dev` profile on 2026-12-03 with the harnesses of this round (`bench/run-fair.sh dev nodocker`), not a result. `mastra-duckdb` is not in the fair run: it measures Mastra's public API (another Q6, no text search), not an engine.

## Look at these first in the Docker runs

- Every Docker harness: run its query phase once with the probe `bench/fair-slow-truth.mjs` (above): the 200 ms must not show in any time. Their split of answer and check was only read, not run.
- Every Docker harness: the disk snapshot is complete (no `UNREADABLE`, `EXTERNAL_LINK`, `DANGLING_LINK`, `PUBLISHED_OVER_FOLDER`): the host can read every file the container wrote, and every folder the engine writes to is under the store root. `runtime.container` has the lane's limits.
- ClickHouse `textindex-pos`: the DDL is accepted (SETTINGS clause, `preprocessor`, `support_phrase_search`), and Q3 passes. The symlinks of `data/` resolve through the container-path map.
- GreptimeDB: the UNION queries are correct, and `EXPLAIN ANALYZE` shows the full-text index in each arm; `ssts_manifest` has the columns the harness reads at v1.3.1.
- Postgres: Q3 on `heavy` (it failed before: the position limit); the plan uses the GIN indexes; PGDATA is under the mount.
- ParadeDB: the index DDL builds; the `plans` in the result show which queries run in the index; the bm25 index is in its relation's files (cross-check).
- Elasticsearch: Q7 on `heavy` pages over every trace (exhaustive, `client_side`); the `logs/` mount works; the cache hit counters stay at 0.
- Doris: `stopwords=none` in the DDL; `/api/show_config` answers; the compaction wait ends; the log folders get files.
- Quickwit: `node.yaml` is accepted, `searcher_config` shows both caches at 0, the splits API honours `split_states`, `offset`, `limit`, and the metric `quickwit_cache_cache_hits_total` exists.
- OpenObserve: the version comes from `/api/default/config`; the load with fsync on ends; `/node/status` and the `stats` of the stream schema have the fields the harness reads; how long the wait for the statistics takes (up to 21 min per step: if it is too long, the choice is `ZO_CALCULATE_STATS_INTERVAL` as a named variant, or L = null).
- GreptimeDB: `/config` has the `[region_engine.mito]` sections the harness reads; `file_path` of `ssts_manifest` is relative to the data home.

## Limits (for Linear ANU-81)

Known, not fixed in this ticket; none of them changes an answer of a run on `dev`, `small` or `heavy` today.

- The Q4 reference (`data/<profile>/q4-ref.ndjson`) is tied to the truth by span counts and bytes per trace, not by a hash of the source. A data file changed with the same counts and lengths would keep an old reference. Delete the file after `bench/gen.mjs` runs again. (The manifest records the sha256 of both.)
- `bench/tantivy-deep` still checks Q4 by the span count of the first trace only (`src/main.rs`). It is an experiment, not a row of the table, and `run-fair.sh` does not run it: no claim of the value check holds for it.
- Q12..Q23 run for Magpie only; no rival harness has them. "Every answer correct" in `run-fair.sh` means Q1..Q8 for the rivals.
- A process that leaves its process group on purpose (`setsid`) is not seen by `bench/fair-step.mjs`; no harness of `bench/` does that.
- L is an API figure (`exact: false`) for LanceDB, ParadeDB, Elasticsearch, Doris and OpenObserve: the exact list of their live files is not built or not verified (report section 4, "implementation gates"). Compare engines at W or A, or at L only where it is exact.
- The dedup of hard-linked named files in Tantivy's L has no unit test (`bench/tantivy` has no test target); Magpie's has one (`cargo test -p magpie-bench`, `disk_tests`), and both use the same (device, inode) rule.
- `lane_free_name` tells "no such container" from "Docker does not answer" with a second listing; between the two calls the daemon could change. Both cases refuse or pass on what was read; neither removes anything.
- W and A of a server are measured on the macOS host side of a Docker Desktop bind mount (virtiofs); the Docker VM's own disk is not counted. Native and server engines are on the same host file system.
- Doris: the query cache of the NULL bitmap is not turned off by the session switches (`bench/doris/run.mjs`, settings note; `read_null_bitmap` in `inverted_index_reader.cpp` at 4.1.5-release); Q7 (`error is not null`) may read it. Not verified.
- Node 24 `fs.rmSync` on a dangling symlink returns and leaves the link (seen 2026-12-03): the disk tests remove links with `unlinkSync`.

## Next: named best-settings variants and the substring suite (planned, NOT built)

A plan, in order. Each new variant gets a name, its doc link for the pinned version, the same correctness checks, the disk contract, and a dev smoke before any timed run. A version change and a tuning change are never in one variant.

1. **Freeze the baseline.** Run the current variants on `dev`, `small`, `heavy` in the pinned lane (this round's harnesses). Every later variant is compared with these files, back to back in one session.
2. **Pairs that change ONE thing** (report section 2), each next to its engine in `bench/run-fair.sh`:
   1. ClickHouse: `typed-pos-zstd3` and `typed-pos-lz4` (explicit text codec; positions kept); the roots view on/off only after the plans are checked.
   2. Quickwit: `pos-zstd8-b1000000` (today's defaults, named) against `pos-smallblocks`, plus one higher-compression candidate; the same memory cap and merge policy.
   3. OpenObserve: `fts-zstd-bulk` and `fts-fastcodec-bulk` (normal flush batches; the codec strings checked in the v1.2.0 source); today's short-flush layout kept as a named ingest-latency variant.
   4. ParadeDB: `bm25-min-columns` against `bm25-pushdown`; EXPLAIN after each change.
   5. PostgreSQL: `gin` and `gin-stored`, each with one fixed TOAST compression (pglz or lz4), named.
   6. Elasticsearch: `lz4-nonorms` and `zstd-nonorms` (today's `best_compression` changes two things at once: codec and norms).
   7. GreptimeDB: `tantivy-sync` and `bloom-sync` (the two full-text backends of the docs); OS-buffered pairs only if needed.
   8. Doris: `inverted-zstd` and `inverted-lz4`.
   9. SQLite: the current `columnsize` pair, plus an optional `-vacuum` suffix (a charged VACUUM: a compact frozen layout).
   10. LanceDB: `fts-pos-retained` against `fts-pos-frozen` (version cleanup): a retention change, never called a codec win.
   11. chDB: `pos-zstd1-fsync`, `pos-zstd3-fsync`, `pos-lz4-fsync` (today's zstd3 variant is not paired with fsync).
   12. Tantivy: the fair schema crossed with ordered and merged layouts: `fair-lz4-ordered`, `fair-zstd-ordered`, and their `-merged1` forms.
3. **Ordinary against frozen.** A variant that force-merges, optimizes FINAL, vacuums or cleans versions is labelled frozen and reported apart from the ordinary-service baseline; its extra work stays in the load time.
4. **The substring suite**, a separate suite, never rows of the Q1..Q8 table:
   1. Truth by brute force (a full scan of the source text, like `bench/extra-verify.mjs`): exact counts and newest-50 lists for patterns of 1 to 3 characters, longer patterns, patterns inside words, across a space or punctuation, Unicode and case variants, and grams that occur only out of order (a gram index that only intersects grams must fail them).
   2. Per engine one candidate index plus an exact check of every candidate, both timed: ClickHouse/chDB ngram text index + `LIKE`; PostgreSQL `pg_trgm` GIN; SQLite a trigram FTS5 table; Elasticsearch a `wildcard` field; Doris `NGRAM_BF` + `LIKE`; ParadeDB ngram field (the 0.27.1 syntax checked first); LanceDB ngram index; Tantivy a raw/ngram field; DuckDB a plain scan (no index found). A word-token wildcard is not a substring search: it is refused.
   3. Each candidate index is a named variant with its own disk sizes (it adds bytes).
   4. Until this suite exists, substring speed is "not measured" for every rival; Magpie's Q12 is not compared with any rival.
5. **The latest lane**: run `LANE=latest` after the pinned lane, the same profiles, in its own results folder.
6. **Semantic fixtures** before any general text-search claim: token length limits (LanceDB 40, Tantivy default 40), punctuation inside phrases, field boundaries, repeated tokens past vector position caps (Postgres), tied timestamps, large traces.

## Not done in this ticket

- Q12..Q23 for the rivals (their harnesses run Q1..Q8 only).
- The six small trace stores (NightsWatchDB, IMBH, Zenith, WispTraceDB, Farfield, Pitot), the real data sets, runs with several queries at once.
- The variants and the substring suite of "Next" above.
- An exact L for LanceDB, Elasticsearch, Doris and OpenObserve.
