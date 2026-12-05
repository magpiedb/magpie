# Gate 6: the acceptance rules (frozen)

Frozen on 2026-12-04, before any trial. This file is the human copy of the rules; `bench/gate6/rules.json` is the machine copy that `bench/gate6/run.py` applies. A test (`bench/gate6/test_run.py`) checks that every rule id of the JSON is in this file. The runner writes the sha256 of `rules.json` into the manifest at `prepare` and refuses every later stage when the file changed: a rule cannot move after the first trial.

Sources: the gate 6 design of 2026-12-04 (sections 3 and 4, steps 0 and 5 of section 5; kept outside the repo, in the work notes of that day), `docs/DESIGN-PIECES.md` (gates 4, 5, 6 and section 14), `docs/PLAN.md` D157, D191, D248/D249, D280/D281. Nothing here is a measurement. The decisions of this file (G6-D1 to G6-D12, section 5) go to `docs/PLAN.md` at integration (design step 10); until then they live here.

Words: **on** = the store opened with `Options::pieces = true`; **off** = `false`. **Ratio** = on / off. **Pair** = one off side and one on side of the same trial, back to back, the same binaries, the same inputs. **Round** = one pair of a row.

## 1. What gate 6 decides

`Options::pieces` becomes the default only when every rule of section 2 is PASS on one frozen candidate, in one quiet window, with every row of section 3 complete and checked. A measured loss keeps the default off AND gets a fix plan (root `AGENTS.md`: "a measured loss gets a plan to win, never 'close'"). An on/off pass is not the launch claim against other engines (`docs/LAUNCH.md`).

## 2. Stop rules

All ratios are on / off of the same build. The statistic is in section 2.2.

| Id | Rule | Line | Scope (rows of section 3) | Source |
|---|---|---|---|---|
| G6-CORRECT | Every answer, error, text, cursor, page and export of every timed or checked call equals its oracle; every run of one call gives the same answer; every option and binary assertion holds; no store damage after restart | exact | every row | DESIGN-PIECES gate 6; design 3 row 1 |
| G6-WILDCHAT-LOAD | Load time of `real-wildchat` | ratio ≤ 1.20 | B real-wildchat | DESIGN-PIECES gate 6 ("a load more than 20% slower on real-wildchat") |
| G6-LOAD-PEAK | Peak memory (whole-process `phys_footprint`, from `/usr/bin/time -l`) of the load process | ratio ≤ 1.25 | B, each of the seven data sets | DESIGN-PIECES gate 6 ("peak memory of a load more than 25% up") |
| G6-WORD | A word search (`text: words`): kinds `word`, `word_common`, `word_miss`, `and_kind`, `or_words`, `not_kind`; each of count, newest 50, threaded count | ratio ≤ 1.20 | C, every data set | DESIGN-PIECES gate 6 ("a word search more than 1.2 times today's") |
| G6-KIND3 | Every search kind of gates 4 and 5 (section 3.2), each of count, newest 50, threaded count | ratio ≤ 3 | C, the five `real-*` data sets | DESIGN-PIECES gates 4, 5 ("a kind more than 3 times today on real data") |
| G6-TRACE-PHRASE | A phrase with a trace id, each of count, newest 50, threaded count | ratio ≤ 1.5 | C kind `phrase_trace`, the `real-*` data sets | gate 4c stop rule (DESIGN-PIECES, "on real data") |
| G6-USER-PHRASE | A phrase with a user id, each of count, newest 50, threaded count | ratio ≤ 3 | C kind `phrase_user`, the `real-*` data sets | gate 4c stop rule (DESIGN-PIECES, "on real data") |
| G6-DEPTH | "Segments that cover one moment" (`spans.depth_mean` of `magpie-scale segments`) of the 10 M store WITH pieces, canonical layout | absolute ≤ 1.0 | H canonical; off and `depth_max` shown | DESIGN-PIECES gate 6 |
| G6-BYTES | The store at rest is smaller with pieces, in W (`folder_file_bytes`) and in L (`published_file_bytes`) | ratio < 1.0 | B, each of the seven data sets | DESIGN-PIECES section 14 risk 1 (inherited byte gate) |
| G6-3D-WHOLE | Trace hours that end whole after the second import of `small` | absolute ≤ 0.05 | G small, on side | D248/D249, gate 3d |
| G6-3D-TIME | Time of the second import of the same file into the same store | ratio ≤ 1.5 | G small | gate 3d |
| G6-GETSPAN | `get_span` of the tiny, the typical and the largest trace | ratio ≤ 2 | D, every data set | DESIGN-PIECES section 14 risk 9 |
| G6-BUDGET | W/R/S byte budgets proven by an allocator ledger with no uncharged ownership or lifetime gap | proof | all | D157; design 2 |
| G6-LOST-SHARING | Store bytes per raw text byte for the three runs that lose sharing: a restart in the middle, a cache too small for the working set, a trace that grows over the cache | measured, no line | F | DESIGN-PIECES gate 6 ("no number is promised for them; they are measured before the default is chosen") |
| G6-SCAN | Each use of the scan fallback on real data is investigated (counted per call: `scan_read_delta_all_runs`) | measured, no line | C real-* | DESIGN-PIECES section 14 risk 11 |
| G6-COVERAGE | Every planned pair ran, completed both sides and was checked; no row is blocked | complete | all | design 4.5, 6 |

### 2.1 Choices made in the lines (frozen)

- G6-DEPTH is an absolute line on the on side, as `docs/DESIGN-PIECES.md` gate 6 writes it ("above 1.0 on a 10 M store"), not an on/off ratio. The design table says "all ratios are on / off"; for this line the source text wins. The value of off and `depth_max` are shown next to it. The line applies to the canonical layout (G6-D7); the other layouts are reported with their depth, never dropped.
- G6-KIND3, G6-TRACE-PHRASE and G6-USER-PHRASE apply to the `real-*` sets only, as their sources say ("on real data"). On `small` and `heavy` those kinds are reported. G6-WORD applies to all seven (its source has no such limit). Gate 4c named two kinds out of its rule (D193: `contains` of several words, a long phrase over a cut on the full history); gate 6 names none (design 4.1: "No named exclusion survives Gate 6").
- G6-BYTES needs both W and L smaller. W counts every file (also the write log and metadata); L counts the segment files the two `meta.json` name (`bench/fair-disk.mjs`, contract `fair-disk-4`). Both at rest, after the load process exited.
- Load-time ratios of the six other data sets have no line: they are reported (design 3: only `real-wildchat` has a load-time stop).

### 2.2 The statistic (written before the first trial)

- **Paired rounds.** Every row runs in rounds; each round is one pair; each round gives one ratio. The order alternates: round 1 off then on, round 2 on then off, round 3 off then on, and so on.
- **Verdict.** PASS when every round is at or under the line (strictly under for G6-BYTES); FAIL when every round is over it; **OPEN** when the rounds straddle the line or a round is missing. An OPEN row gets more paired rounds in the same window (the runner's `--redo`/more rounds), never a chosen best run. The median of the rounds is shown; it does not decide.
- **Kinds (C).** For one data set, kind and mode (count, newest 50, threaded count) and one round: the sum over the fixed case set of the per-case median of the warm runs (7 warm runs after one cold run). The ratio of those sums, on / off, is the round's ratio (the definition of the kind report of gate 4, `real_search.rs` on the gate 4 branch). Per-case times stay in the raw files.
- **Loads (B).** `ingest_seconds` of the load (the engine's clock, `Store::open` to `Store::close`, merges included), not the shell's total. Peak: `peak memory footprint` of the load process.
- **Counts.** 3 paired rounds for loads, live, import, restart, scale and bigtrace; 5 paired rounds with 7 warm runs each for queries, kinds and reads (the sub-millisecond guidance of `bench/AGENTS.md`). The runner's defaults: `--load-rounds 3 --query-rounds 5 --query-repeats 7`. These counts are a protocol, not a claim of statistical certainty.
- **No average cancels a row.** No geometric mean over kinds, no average over data sets, no microsecond waiver.

## 3. The run matrix (every row)

Run order (one window): A, then for each data set B, C, D, J, then E, F, G, then H, then I. The seven data sets, in this order: `small`, `heavy`, `real-wildchat`, `real-swe-smith`, `real-lmcache-new`, `real-lmcache`, `real-swe-smith-full-history`. `real-lmcache` / `real-lmcache-new` and `real-swe-smith` / `-full-history` are paired variants of the same spans, not independent populations (`bench/AGENTS.md`).

| Row | What runs (the runner's command) | Rounds | Checked against | Records |
|---|---|---|---|---|
| A sentinel | `small`, `real-wildchat`, `real-swe-smith`, `real-lmcache-new`: load + `g6-kinds --kinds word,phrase_long,phrase_user,phrase_trace,contains_multi,prefix_long` | 1 | the verify oracle | times, scan counts. Not a pass: a known loss stops the window before B |
| B loads | `magpie-bench ingest <data> <store> zstd9-b1048576`, then `bench/fair-disk.mjs rest` | 3 | span count; rounds 1-2: Q1-Q8 once (`MAGPIE_BENCH_RUNS=1`, a check, not a time); round 3: rows C and D | `ingest_seconds`, peak footprint, max RSS, W/A/L at rest, writer counts, segments |
| C Q1-Q8 (+Q12-Q23) | `magpie-bench query` on the kept round-3 stores; `small`/`heavy`: `extra` + `query-extra` on an APFS clone | 5 (extra: round 1) | `truth.json`, `truth-extra.json`, the Q4 value check | cold and 7 warm runs per query |
| C kinds | `magpie-bench g6-kinds` (section 3.2), three modes | 5 | the verify oracle, per call | 1 cold + 7 warm per call, answer sha256, scan reads, the fast search's counts per call (`testing::fast_counts`: answered, fell back, direct path, fuel, room) |
| D reads | `magpie-bench g6-reads`: `get_trace` and `get_span` of the tiny, typical and largest trace; pages of 50 with previews (200 and 7 characters: UTF-8 boundaries) of all spans and of a phrase; the trace list page with previews; the complete export (rounds 1-3) | 5 | the verify oracle | per call times, answer sha256 |
| E live | `magpie-bench live` on `small` (200 traces open, start + end versions, late scores) | 3 | live checks + Q1-Q8 once | `ingest_seconds`, upserts/s, commit times, peak |
| E upserts | `magpie-bench g6-upserts`: 2,000 traces of a parent, 6 children that repeat the parent's text, the parent again (kept), the parent changed; one commit and across commits; the same hour and moved 2 hours; then 2,000 single-span calls | 3 | the export equals the model of the last version of every span | bulk / single-call / commit / close seconds separately, single-call p50/p99/max, writer counts |
| F restart (live) | `magpie-bench live` with `MAGPIE_BENCH_REOPEN_AT=<spans of small>` (half of the upserts) | 3 | Q1-Q8 once; `hours` | time, bytes per raw byte, trace hours whole |
| F restart (bulk) | `magpie-bench ingest` with `MAGPIE_BENCH_REOPEN_AT=<half the spans>` | 3 | Q1-Q8 once; `hours` | the same |
| F small cache, trace over the cache | BLOCKED: no option sets the writer cache's byte limit (design step 2) | - | - | - |
| G import twice | `bench/import/run.sh small 256` and `real-lmcache 256` with `FAIR_PREBUILT=1 GATE6_WORK=<new> GATE6_VARIANT=zstd9-b1048576`, run-local ports | 3 | 8 checks, export sha256 equal after each import | first and second import times, peaks, trace hours whole |
| G reload | `magpie-bench reimport` (both passes) | 3 | span count | pass seconds; its peak includes the harness's input in memory |
| H scale canonical | `magpie-scale run --spans 10000000 --span-bytes 1000 --threads 1 --seed 1 ... --keep [--pieces]`, `segments`, `pages`, `delete --user user_0` and `retention --keep-share 0.5 --steps 1` on APFS clones | 3 | scale truth (counts, sums, queries), delete/retention checks | load time, depth mean/max, first phrase (Q3 cold, after the load's merges), delete/retention times and peaks |
| H scale others | `--threads 8` (scale default), `--threads 4`, `--threads 4 --interleave 64` (interleaved owners, a named stress shape) | 1 | as above | load time, depth |
| I bigtrace | `magpie-stress bigtrace --workload plain` (F35) and `--workload repeated-history`, sizes 30,000 / 100,000 spans and a 30 MB span | 3 | every list, span, trace and export line; with pieces and repeated history: a pointer must be made | per-step peak footprint, process time |
| I updates, soak | `magpie-stress updates|soak --secs 120 --workload repeated-history` | 1 | every span (`verify`), counts | throughput and stability; not a fixed-work ratio |
| J reader states | `magpie-bench g6-readers` on an APFS clone: a fresh open, warm, the reader's caches evicted (`testing::state_budget`: the parts no search holds dropped), one and four callers, an old reader held across a commit, the first call after its refresh | 3 | the verify oracle; after the refresh: the writer's answer | per-call latency, calls/s, reader state bytes (`testing::state_used`) |
| J first after a merge | BLOCKED: no public call forces a merge of a store (design step 7) | - | - | - |
| J S3 cold requests | BLOCKED: needs the real S3 account (`docs/LAUNCH.md`) | - | - | - |
| Budget ledger | BLOCKED: the lease primitive and process-wide allocator recorder of design step 1 | - | - | - |

### 3.1 Workloads (immutable)

- **Data sets**: the seven profiles above, from `data/<profile>/` (`bench/gen.mjs`, `bench/real/`). On 2026-12-04 `real-swe-smith-full-history` has `spans.ndjson` only (no `truth.json`, no `q4-ref.ndjson`): it runs without Q1-Q8 (no check step, no C1 row), and its kinds and reads are checked by parity with its off store only; the report says so (G6-D13). A truth for it, made before `prepare`, turns those rows on. `prepare` hashes every input file (sha256, bytes, lines, mtime) into the manifest; every pair checks size and mtime again before it runs. `prepare` never makes or changes an input: a missing `q4-ref.ndjson` or `extra.ndjson` stops it with the command to run.
- **Case sets** (`g6-cases`, seed 1, 8 cases per kind): a seeded sample of spans with long text (at least 1 KB and 40 words); from each, the query strings of section 3.2; the tiny, typical (median) and largest trace by span count, with three span ids each. The case file is **private** (words and ids of the data): it stays in `<work>/private/`. Result files carry case ids, kinds and sha256 only.
- **Upserts** (`g6-upserts`): generated text of a fixed word list, seeded; no data set text.
- **Scale**: `magpie-scale` generator, seed 1, 10 M spans of 1,000 bytes mean, time order.
- **Stress**: `--workload plain` is the F35 text; `--workload repeated-history` sends the trace's history again (bigtrace: the parent's message, each span has up to 4 children; updates/soak: the last 3 messages of the trace). The same bytes with pieces off and on: the workload is chosen by `--workload`, never by `--pieces`.

### 3.2 The kinds (C)

`word` (one word, no key), `word_common` (the most frequent words of the sample), `word_miss` (a word not in the data), `phrase_short` (3 words), `phrase_long` (12 words: over a cut), `phrase_trace` (+ trace id), `phrase_user` (+ user id), `phrase_hour` (+ a time range of one hour), `phrase_session` (+ session id, where the data has sessions), `contains_one` (4 letters inside a word), `contains_multi` (end of a word, a word, start of a word), `prefix_short` (3 letters), `prefix_long` (2 words + 3 letters), `and_kind` (a word AND a span kind), `or_words` (one of two words), `not_kind` (a word and NOT a kind), `phrase_miss` (a phrase that is not in the data). Modes: count (`Store::count`), newest 50 (`Store::search_query`, no preview), threaded count (`testing::count_on_threads`, 4 threads; its pool is made inside the clock on both sides). A kind with no case in a data set (no sessions in the base profiles) is shown as "no meaningful generated query", never as a pass.

Not yet in the case set, to add before the window if the gate owners name them: the kinds whose exact definitions live on the gate 4/4c/5 branches (`real_search.rs` on `t3/pieces-fast-search` is not on main). The runner reads kinds from the case file; adding one is a change of `g6-cases` before `prepare`, never during a window.

## 4. Validity rules (a run that breaks one is not a result)

1. **Machine** (pre-flight, at the start of `sentinel` and `measure`): AC power (`pmset -g batt`), free disk at least `need_bytes` of the manifest, 1-minute load at most 2.0, and no other build, test, benchmark or store process (`cargo`, `rustc`, linkers, test executables in `target/*/deps/`, `magpie-*`, `pytest`, `npm test`, Docker's VM). It refuses to start otherwise (exit 4) and writes the record. Between pairs it checks power and processes again (not the load: its own last step raised it) and stops the window when one fails. It never stops or kills another process.
2. **Same binaries.** `prepare` hashes `magpie-bench`, `magpie-scale`, `magpie-stress`, `magpie-server`; every stage and every pair checks them again. A binary with the `pieces-default` test feature is refused (its mark is in the library). No build and no data generation in `sentinel` or `measure`.
3. **One switch.** Off and on run the same commands; only `MAGPIE_BENCH_PIECES=0|1`, `PIECES=0|1` or `--pieces` differ (a test checks every planned step). Every output file is read after its side: its `pieces` field must be the side's, or the trial is invalid. `MAGPIE_BENCH_PIECES` and `PIECES` accept only 0 or 1.
4. **Clean steps.** Each step is one process group under `/usr/bin/time -l`, with only `PATH HOME TMPDIR LANG LC_ALL SDKROOT` plus its own variables (`PIECES`, `MAGPIE_MASK`, `MAGPIE_BENCH_RUNS` of the shell never reach it). Its exit code is taken directly. A step over the safety cap (4 h) is stopped (its group only) and is a FAIL. A process left in the group is a FAIL and is stopped.
5. **Checked times only.** A time counts only when its call's answer equals the oracle and every run of the call gave the same answer (the hash is made after the clock stops; the streaming export hashes inside the clock on both sides). A wrong answer, an option mismatch, a test-feature build or a wrong span count stops the window at once; `--keep-going` passes other failed steps but never these.
6. **Pairs complete or not at all.** A pair checkpoint is written (atomically) only after both sides ran. On resume a half pair runs again from the start; a complete pair is kept. Changing the engine or the harness ends the candidate: `run.py` and `rules.json` hashes are checked against the manifest at every stage.
7. **Paths.** The work folder is outside the checkout, new or empty. The runner deletes only folders below it that it made and that hold its run token (never a symlink, never the work folder). The stress tool's `--work-dir` and the import script's `GATE6_WORK` must be new folders: they never take over or delete one they did not make.
8. **Private text.** Case files, oracles and step outputs stay in the work folder. The report holds ids, kinds, counts, hashes and times. Before a result is copied into `results/`, check it by hand for text of a real data set (root `AGENTS.md`).
9. **Dry runs** (`prepare --dry`): tiny settings, pre-flight problems recorded but not enforced. The report says DRY on top and its overall verdict is never PASS.
10. **Shared Mac outside the window.** Every heavy step of `prepare`, `verify` and a dry run starts through the shared slot wrapper (`~/magpie-work-notes/slot.sh`: at most 4 heavy jobs, load under 24; `prepare --slot`). The wrapper stands before `/usr/bin/time`, so a wait for a slot is never inside a time. In the window itself (`sentinel`, `measure`, not dry) there is no wrapper: the pre-flight proved that nothing else runs.

## 5. Decisions (to move to `docs/PLAN.md` at integration)

- **G6-D1** One runner (`bench/gate6/run.py`) owns the window: a frozen manifest, exact commands, pairs, checkpoints, the report. The fair-run style is reused: one process group per step, a clean environment, mktemp-style owned folders, exit codes taken directly (`bench/FAIR-RUN.md`).
- **G6-D2** The oracle of a call is the answer of the off store, made by `verify` outside quiet time from a store whose Q1-Q8 truths hold; the on store is compared with it in `verify` and again in every timed call.
- **G6-D3** The kinds are timed by a new bench command (`g6-kinds`), not by relabelling `real_search.rs` (gate 4 branch, not a timer: on-before-off order, 3 runs, capped pages).
- **G6-D4** The extra load of Q12-Q23 runs on an APFS clone of the kept store: the reads and kinds then run on the store as loaded.
- **G6-D5** Stress texts are chosen by `--workload`, apart from `--pieces`; without `--workload` the old commands make the old data (long texts with `--pieces` for crash/updates/soak).
- **G6-D6** `updates` and `soak` (fixed time) are throughput and stability checks; the fixed-work time ratios are bigtrace, live, upserts, restart and the loads.
- **G6-D7** The canonical 10 M layout is one indexing thread (the library default), time order; the eight-thread scale default and the four-thread case are run and reported too.
- **G6-D8** G6-DEPTH is absolute on the on side (section 2.1).
- **G6-D9** A straddling row is OPEN and gets more rounds in the same window.
- **G6-D10** Load peak is the whole-process `phys_footprint` of `/usr/bin/time -l`; RSS is recorded beside it. The W/R/S ledger is a separate proof (G6-BUDGET), not this number.
- **G6-D11** `magpie-bench reimport` keeps its input in memory: its peak is harness plus engine, and the report says so.
- **G6-D13** A real data set with no `truth.json` is checked by parity with its off store only (oracle of `verify`); Q1-Q8 do not run on it. A generated data set must have its truth.
- **G6-D12** The window's booking (design 4.4, estimate): 4 to 8 hours, conditional on the sentinel passing; the stages are checkpointed and resumable.

## 6. What must be true before the window starts

1. The candidate is frozen: the open gates (4, 4c, 5), D322 and the memory work (design steps 1-4, 7) are merged into one commit; its correctness, allocator and crash tests passed outside quiet time.
2. The four binaries are built with `--release` from that commit, without the `pieces-default` feature, in a target folder no one else builds into.
3. Every input exists and is final: the seven data sets with `truth.json`, `q4-ref.ndjson`, and `extra.ndjson`/`truth-extra.json` for `small` and `heavy`.
4. `prepare` ran (hashes, case files), then `verify` passed for every data set (oracles; on equals off).
5. The rows that are BLOCKED today (section 3) have their blockers removed, or the window is a diagnostic one and its report says NOT PASS.
6. No other build, test, benchmark or agent runs; Docker is quit; AC power; the free disk of the manifest.
