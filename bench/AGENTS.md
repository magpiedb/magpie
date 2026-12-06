# bench: the benchmark, data sets, other engines

Read the root `AGENTS.md` first. The contract: `bench/SPEC.md`. Rule 2 of the root file (a quiet machine) holds for every timed run. Commands: `docs/agents/commands.md` in the repo root.

```
bench/SPEC.md       the benchmark contract: 8 queries with known answers
bench/gen.mjs       makes data/<profile>/spans.ndjson + truth.json (data/ is not in git)
bench/real/         makes data/real-swe-smith, data/real-wildchat, and data/real-lmcache + data/real-lmcache-new (LMCache agentic traces: each model call with its whole message list, and the same runs with new messages only) from public data sets (real text)
bench/magpie/       the 8 queries through the Rust crate; also the "live" scenario
bench/node/run.mjs  the 8 queries through the Node package (checks only, writes nothing to results/)
bench/python/run.py the 8 queries through the Python package (checks only, writes nothing to results/)
bench/scale/        scale test: data generated in process, answers checked
bench/import/       the proof of `magpie-server import`: shuffle, import, 8 checks, every span equal, files per moment, peak memory; F40
bench/gate6/        the gate 6 window (README.md there: `PIECES` 0 or 1 only, the `g6-*` timers, the private case files, row K)
bench/tenants/      what many tenants cost in one process (one store each, or one shared store); F25
bench/launch-proof/ the launch proof campaign (docs/launch-proof.md): `magpie-proof` (OTLP load through the real server, every accepted span read back), `run.py` (the orchestrator: rows, preflight, slot, report), `cost.py` (the cost table)
bench/<engine>/     one harness per other engine (needs Docker for the servers)
bench/report.mjs    results/*.json -> results/TABLES-old-laptop.md (TABLES.md: AWS race)
bench/fair.mjs      shared rules of the harnesses (ANU-70): $RESULTS, the Q4 value check (bench/q4-ref.mjs), durability / caches read back, exit 1
bench/fair-disk.mjs the disk contract: three sizes (W files, A allocated, L published) per store, one implementation (CLI for Rust/Python)
bench/fair-step.mjs one step in its own process group with a time limit; bench/fair-manifest.mjs the manifest of a run
bench/fair-host.mjs the machine (macOS, Linux): power, load, memory, type; bench/ec2/fair.sh: the race on EC2
bench/fair-quiet.mjs the quiet gate before each step: waits while the 1-minute load is 12+ or free memory 40% or less (the laptop has hung under load)
bench/lane.sh       every harness: its own mktemp run root, containers removed by cidfile id, the at-rest step; the server lane; bench/lanes/ the latest-stable lane (configured)
bench/run-fair.sh   the fair re-run of every engine, one at a time (bench/FAIR-RUN.md)
                    (the old runners run-all.sh, run-round2.sh, run-round3.sh: removed, last in 52c9417)
bench/chdb/         ClickHouse as a library (Python chdb, pinned in requirements.txt)
```

## The harness

`bench/magpie/run.sh` exits with 1 when an answer is wrong. Not live, it also runs Q12..Q23 after the extra load (not for the `real-*` profiles: they have no extra data). `RESULTS=<absolute dir>` writes the result file there instead of `results/` (for runs that are not results).

- `magpie-bench live` with `MAGPIE_BENCH_REOPEN_AT=<n>` commits, closes and opens its store after n upserts (a restart; the writer's counts before it are `writer_counts_before_the_reopen`). `magpie-bench reimport <data> <store> <variant>`: every span upserted in time order, a reopen, every span again (a second import, D245; the calls of `magpie-server import`, not its batches). Counts only.
- `MAGPIE_BENCH_RUNS=1` runs each query once (default 8): for a check of answers on a store whose text queries take minutes (pieces on, before the fast search). Never for a timed result; the result file says `runs_per_query`.
- In `bench/magpie` the variant `zstd` means zstd 3 with 16 KB blocks, not the default: a result file named `magpie-zstd-*` is not a result of the default settings. The default is `zstd9-b1048576`.
- A variant `<doc store>-one` (`zstd19-b1048576-one`, D212) merges both indexes into one segment after each load (`merge_to_one`), outside the store's merge rule: a measure of what one segment costs and gives, not a setting of a store. Read `one_segment` in the result file.
- A ratio of two medians of 7 warm runs moves by 5 to 15% from round to round for a query under 1 ms (F56, timed part). Before you call a query "5% slower", run five back-to-back rounds and read the best run of each round too.

## Rival harnesses (ANU-70)

- A rival setting goes in only with the link to the engine's own docs or source for the version the harness pins, next to the change and in `settings`. Two documented settings that trade speed for disk are two named variants.
- Every harness writes the disk contract of `bench/fair-disk.mjs` (FAIR-RUN.md "Disk"): a store folder per variant with nothing of the benchmark inside, the three sizes, `null` with a reason for a size not known (never 0); `disk_bytes` only as the labelled legacy field. The headline is `at-rest` (load process exited, server stopped cleanly), for every engine, measured by `bench/fair-disk.mjs rest`: it stops a server itself and records the outcome, and the gate refuses a killed, crashed or OOM-killed one. L is read from the stopped store's own metadata, never from a list made before the stop (a merge during the stop keeps the old files). Cache settings are read back in the query process (`checkSettings`) before the first timed query.
- Shared Mac (reviews of 4c96c80, 3d3475f and 6d0b7a3): every harness invocation makes its own run root with `mktemp` and deletes only that root; a test that runs a harness script runs it in its own copy of `bench/` (`sandbox()` in `bench/fair-test.mjs`), never in the checkout, and a test never writes to a fixed path; a container is removed only by the id its own `docker run` wrote to a cidfile (`bench/lane.sh`); steps run with an allowlisted environment (`bench/fair-step.mjs`). Never delete a folder or a container you did not create, never by name or listing; never stop Docker.
- `node bench/fair-test.mjs` needs no `data/`: each sandbox makes its own `data/dev` with `bench/gen.mjs` (before 2026-12-04 it linked the checkout's `data/`, and on a clean checkout two RB5 checks failed). It needs `/usr/share/dict/words`.
- Server images are pinned by tag AND digest (each `run.sh`, `bench/lanes/latest.env`); `bench/run-fair.sh` refuses a missing image (a step never pulls). On this Mac `docker pull` hung on `docker-credential-desktop get`: pull with an empty `DOCKER_CONFIG` (FAIR-RUN.md "Before the timed window").
- Use `bench/fair.mjs` in every JS harness (`bench/fair.py` for Python; the Rust harnesses copy the rule). Its Q4 check compares every value of every span with `data/<profile>/q4-ref.ndjson` (`bench/q4-ref.mjs`). A byte count is not enough: a changed letter keeps the length. Byte counts of real text are UTF-8 with U+2028/U+2029 as escapes (`bench/real/convert.mjs`), not JS `.length`.
- ClickHouse and chDB link `data/<db>` to `store/<uuid>`: a size that follows symlinks counts each table twice. `pathBytes` counts a symlink as 0.
- A query a harness cannot answer in the engine is declared `unsupported` on purpose (`runQueries(Q, { unsupported })`, status `unsupported`; report n/a), not timed: summing rows in the client is not the engine (LanceDB Q6; OpenObserve Q7 where no span has an error, gate `ALLOWED_UNSUPPORTED_IF`). Never decide by the text of a note: an error message can say "not supported" too. Every other failure, a missing query and an empty Q4 sample exit 1 and show FAIL. Every record of a new result file must have a status (the Rust harnesses set it too): `bench/report.mjs` shows FAIL without one. Only the old files pinned by sha256 in `bench/report-legacy.json` are read by the old rule; never add a file there. `bench/fair-test.mjs` and `bench/fair_test.py` test these rules.
- A message of an engine, a driver or a parser can quote the data. In a result file write `errorNote(e, CODE)` (`bench/fair.mjs`, `error_note` in `bench/fair.py`): a fixed code, the sha256 and the length; the text goes to stderr only. `bench/run-fair.sh` keeps the harness output of a `real-*` profile (or `PRIVATE=1`) in `data/<profile>/run-fair-raw.log`, never in `results/`.
- GreptimeDB 1.3 (docs and source at v1.3.1; run untimed on dev, small and real-wildchat on 2026-12-05): `matches_term` does not use the Tantivy index, and an OR of two `matches()` scans; the harness uses one indexed select per field in a UNION.

## Generated data

`bench/gen.mjs` takes its words from `/usr/share/dict/words`. The data is the same on every run on one machine, but not across systems with another word list (macOS and Linux differ). The answers in `truth.json` always match the data made with them. All files in `results/` are from the macOS word list. On Debian or Ubuntu: `apt-get install wamerican`.

- The data of `bench/gen.mjs` (dev, small, heavy) has its traces at random times in file order: loading it is an import in random time order, and then every segment covers the whole time range (F28). For anything about time order (retention, time filters, merges) use the scale generator, which makes spans in time order like live traffic. `Store::segments` and `magpie-scale segments` show each segment's time range.
- The `heavy` text repeats inside a trace (72% at 1 KB chunks). In `real-swe-smith` a model call holds only the new messages.
- A new truth key in `bench/extra.mjs` must not call `rnd()`, or `extra.ndjson` changes. Check its sha256 before and after.
- A top-50 helper in `bench/extra.mjs` that compared with the last row pushed gave a wrong truth; `extra-verify.mjs` caught it. Run it after every change of `extra.mjs`.

## Real data sets

- A result file must never hold text of a real data set (a needle, a sample row, a preview): real chats and real agent runs are in `real-wildchat`, `real-swe-smith` and `real-lmcache`. Write a hash and the counts. Check new result files before the first commit: a commit that was pushed cannot be taken back. (also in the root file)
- `real-lmcache` is the data set where a model call holds its whole message list as recorded (96% of its text is a repeat); `real-lmcache-new` is the same runs with new messages only. The same spans are in both: results on them are not two independent measurements. The data set selects long runs, so do not read its repeat share as the average trace (F47).
- In the LMCache data the reply text is not a field: it is the assistant message in a later call's input. 2,548 of 24,880 calls have no output, and every root span output is empty. Its dates are made up and its file is not in time order.
- `convert.mjs` writes one or more data sets per run through `sink`/`emit`. After a change there, run the two old modes and compare the md5 of their four files with the ones on disk.

## Disk measurements

- `disk::recompress` predicts the doc store of a setting from a store on disk: its try with the store's own setting was within 0.07% of the span `.store` files (F71); the summaries of a real load were up to 1.6% larger than their try. A real load with a block size over 1 MiB can be a little larger: a merge stacks the blocks of its segments and never packs them again (Tantivy 0.27 `store/plugin.rs`).
- A zstd dictionary SMALLER than about 256 KiB made blocks of 1 MiB larger, not smaller (16 KiB: +5 to +7%), with python-zstandard (zstd 1.5.6) and the zstd CLI 1.5.7 alike (`results/disk-nonrepeat/dict-probe-small-on.json`). A dictionary pays on 1 MiB blocks only from 256 KiB up; on small blocks it pays at every size.
- `results/dict-levels/dict_levels.py` reads the REAL blocks of the span `.store` files (it walks the zstd frames; they add up to the store's block bytes exactly) with `disk::keys` for the trace-hour of each document (F73). On the real blocks a 1 MiB dictionary saves 11.1% (`small`) and 7.3% (`real-wildchat`) at level 9, and level 6 with it is smaller than level 9 alone; level 3 never is. A precomputed dictionary and one given per block give the same bytes.
- Three byte counts of a store are not one number: live segment files, every file of the folder (Magpie's `disk_bytes` with no write log), and allocated bytes (`du`): the fields `published_file_bytes`, `folder_file_bytes`, `folder_allocated_bytes` of the fair harnesses. On this Mac (APFS) `du` of a finished Magpie store is 5.8% to 7.4% over its file lengths (F73 note 2); Quickwit's old 477.1 MB on `small` is `du` of its index folder. Compare engines only at the same count.
- `disk::rival` builds Quickwit's mapping in our Tantivy (FST word lists); `results/disk-nonrepeat/sstable-rival` builds the same with sstable word lists, as Quickwit has them: 470.7 MB on `small`, against 477.1 MB measured for Quickwit 0.9.3.

## Other places

- See `crates/core/docs/agent-pieces.md`: the bench steps of pieces.
- See `crates/core/AGENTS.md`: `magpiedb::internals` is not an API.

## The launch proof campaign

- `bench/launch-proof/run.py` runs every row through `~/magpie-work-notes/slot.sh` and writes into `~/magpie-work-notes/launch-proof/<run>/`, never `results/`; only a timed run copies PASS and LOSS rows to `results/launch-proof/<date>/` after a scan for private text. A dry run uses `sizes-dry.json`.
- A `magpie-proof` check made with `Checks::add` is an answer: when it fails, every number of the run goes under `withheld_unchecked`. `Checks::add_target` is a target (a rate to hold): a miss with every answer right is a LOSS that keeps `measured`. Never make an answer check a target.
- `magpie-stress` writes its result to `<its tree>/results/` (fixed at build): the orchestrator builds it in a `git archive` copy (`<run>/stress-tree`), never in the checkout. In a copied run folder cargo found the old build fresh (the tar keeps the commit's times) and the tool wrote into the other folder's tree: B0b now gives `stress/src/main.rs` a new time and fails when the binary does not hold its own tree path.
- The orchestrator sets `CARGO_TARGET_DIR=<run>/target`. A harness script must run its binary from the folder cargo used (`cargo metadata --format-version 1 --no-deps`, field `target_directory`, as `bench/magpie/run.sh` does), never from `./target/release/`: `bench/tantivy/run.sh` did, and every tantivy step of the race failed with "No such file" (2026-12-05).
- Every dry run, planted fault and finding of the campaign: `docs/launch-proof.md`, section "The dry run". A planted fault (`--plant ID=lost|wrong|refused|corrupt|missing`) must turn its row into FAIL; a row it does not turn is a bug of the row.
