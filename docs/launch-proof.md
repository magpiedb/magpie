# The launch proof campaign

The owner's goal (Anurag, 2026-12-05): "test properly, stress test that we will get our limits and our selling points,
rather than shallow testing, and no assumption". Before the launch, Magpie must prove on the final code (a) each
selling point against the rivals and (b) each limit a company must know: where it slows, refuses or breaks, with
numbers from a run.

This file is the plan: one row per claim and per limit, the orchestrator that runs them, and the window plan.
**Status (2026-12-05): BUILT and proven by a dry run (untimed, busy machine). No timed row has run. Every duration
below is an ESTIMATE unless it names a result file.**

- Orchestrator: `bench/launch-proof/run.py` (Python standard library; run it with `python3 -I`). Its tests:
  `python3 -I bench/launch-proof/test_run.py`.
- Client tool: `bench/launch-proof/` (package `magpie-proof`): it drives the real `magpie-server` binary over OTLP
  (HTTP protobuf, HTTP JSON, gRPC) and the query API, and checks every answer. Its subcommands: `ingest`,
  `under-load`, `bigspan`, `bigtrace`, `tenants`, `killsoak`, `diskfull`, `s3`, `store-bytes`.
- Sizes: `bench/launch-proof/sizes.json` (the real ones) and `sizes-dry.json` (tiny, for a dry run). Every load and
  size is a parameter: change one with `--set key.sub=JSON`, never in the code.
- Cost table: `bench/launch-proof/cost.py`, the last row.

## How to run

```sh
cd <checkout>                                   # a clean checkout of the commit to prove (a timed run refuses changes)
python3 -I bench/launch-proof/run.py plan --commands                  # every row and its exact commands
python3 -I bench/launch-proof/run.py preflight                        # exit 4 when the machine is not quiet
python3 -I bench/launch-proof/run.py run --window 1                   # one window (setup rows first, then the window)
python3 -I bench/launch-proof/run.py run --window 1 --data-from <a checkout with data/real-wildchat>
python3 -I bench/launch-proof/run.py run --only L4-sustained --set sustained.rate=1200
python3 -I bench/launch-proof/run.py report --run-dir <run folder>    # the table again
python3 -I bench/launch-proof/run.py run --dry --window 1             # a dry run: sizes-dry.json, untimed
```

- The run folder: `~/magpie-work-notes/launch-proof/<date>-<dry|timed>-<commit>/` (never `/tmp`, never `results/`):
  `run.json` (commit, machine, every call and its sizes hash), `sizes.json` (the sizes used), `rows/<id>/` (the
  row's `log.txt`, `exits.json` with every step's exit code written as soon as the step ends, `status.json`, its
  result files), `report.md` and `report.json`.
- Resumable: a row with PASS, LOSS or FAIL is skipped when the same run folder runs again; a NOT RUN row is tried
  again (its need may be met now); `--again ID,...` runs a row again (the old folder is kept beside it). A row that was stopped (Ctrl-C, SIGTERM: the orchestrator stops the process
  group of its own step, never another process) is `INTERRUPTED` and runs again in a fresh folder.
- Every step runs through `~/magpie-work-notes/slot.sh` (when the file exists; on an AWS machine it does not) with
  an allowlisted environment (`PATH` with the orchestrator's Node first, `HOME`, the Rust toolchain variables,
  `CARGO_TARGET_DIR=<run>/target`, `CARGO_BUILD_JOBS=4`, `SDKROOT` on macOS; no credentials). A dry run adds
  `nice -n 15`. Gate 6's window steps are the one exception: its runner holds every slot itself and refuses to start
  while any slot is held.
- After the steps of a row, the orchestrator deletes the stores and images its tools made under `rows/<id>/work*/`
  (every `*.log` stays).
- The preflight before each row: AC power (macOS), 1-minute load under 2, no heavy-job slot held by another job, no
  process over 30% CPU outside the orchestrator, Docker off (or on for a Docker row), the free disk the row needs. A
  timed row waits for a quiet machine up to `--quiet-wait-min` (30) and is then NOT RUN with the reason. A dry run
  records the readings and does not wait. Rows of the window `any` (correctness and failure rows) do not need a quiet
  machine; their times are labelled and never a speed result.
- Docker: `--docker as-is` (default) never starts or stops it; a Docker row is NOT RUN when Docker is off.
  `--docker start-and-quit` starts Docker Desktop before the first Docker row and quits it after the last one, only if
  the orchestrator started it. Inside a window the Docker rows run last.
- Publish (timed runs only): the result files of PASS and LOSS rows are copied to
  `results/launch-proof/<date>/<id>/` with a `MANIFEST.json` of their sha256, after a scan: a needle of a real data
  set's `truth.json` or a string over 400 characters refuses the copy of that row (the row says so). A dry run never
  writes into `results/`.

## Statuses

| status | means | numbers shown |
|---|---|---|
| PASS | every answer checked and every target met | yes |
| LOSS | every answer checked, a target missed (a rate not held, a rival faster, the disk bar missed) | yes, with the target |
| FAIL | a wrong or unchecked answer, a crash, a missing result, a step that failed | **never** |
| NOT RUN | a need was not met; the reason is written (not merged, AWS only, the disk guard, not quiet, no data, Docker) | never |

A row with a wrong or unchecked answer can never print a time, in three places: `magpie-proof` writes the times of a
run with a failed answer check under `withheld_unchecked`, never under `measured` (a missed target with every answer
right keeps `measured` and says `missed_targets`); the orchestrator's verifier gives FAIL for any failed check,
missing file or bad exit; and the report drops the numbers of every row that is not PASS or LOSS, whatever its status
file holds (`test_run.py`, class `NeverATimeOfAFail`).

## The rows

Windows: `setup` (builds, data), `0` (gate 6, quiet), `1` (the launch table and the claims, quiet), `2` (heavy,
scale, soak, quiet), `any` (correctness and failure rows, a busy machine is fine), `aws` (Linux only), `last` (the
cost table). The exact command of every row, with the sizes of the call, is printed by `run.py plan --commands`; the
table gives its form. `<P>` = `rows/<id>`, `S` = `sizes.json`.

### Setup

| row | what it proves | command | check | estimate |
|---|---|---|---|---|
| B0-build | every row runs the binaries of one commit | `cargo build --release -p magpie-server -p magpie-bench -p magpie-scale -p magpie-proof` (target `<run>/target`) | exit 0, the four binaries exist; their sha256 in `binaries.json` | ~10 min |
| B0b-stress-tree | `magpie-stress` writes its results into its own tree, never into this checkout's `results/` | `git archive HEAD` into `<run>/stress-tree`, `cargo build -p magpie-stress` there (its own target folder) | exit 0 | ~10 min |
| B1-data | every row reads the same hashed data | `node bench/gen.mjs <p>`, `bench/q4-ref.mjs`, `bench/extra.mjs` when missing; `real-*` cloned from `--data-from` (`cp -c`: no disk used) | every needed profile has `spans.ndjson` + `truth.json`; sha256 in `data.json` | 0 s to 1 min per profile |
| B2-race-setup | the race's own rules hold on this checkout | `pnpm install --frozen-lockfile` (root and `bench/lanes/latest`), `node bench/fair-test.mjs`, `python3 -I bench/fair_test.py` | exit 0 of each | ~5 to 15 min |

### Window 0: gate 6 (pieces on vs off)

| row | claim / question | workload, data | command | check, pass rule | records | estimate |
|---|---|---|---|---|---|---|
| G6-pieces | the pieces claim (disk saved, speed kept); it sets the default of `pieces`, which the race then measures | gate 6's rows on `dev`, `small`, `heavy`, `real-wildchat`, `real-swe-smith`, `real-lmcache` | `bench/gate6/run.py prepare`, `verify`, `preflight`, `sentinel`, `measure`, `report` (README of `bench/gate6`) | gate 6's own rules (`docs/gate6/acceptance.md`); sentinel exit 5 = LOSS; preflight exit 4 = NOT RUN | gate 6's report | 4 to 8 h (gate 6 README) |

NOT RUN until branch `t3/gate6-harness-acceptance` (and the memory work it needs) merges: the row needs
`bench/gate6/run.py` in the checkout.

### Window 1: the launch table and the claims (quiet machine, about 6 to 7 h)

| row | claim / question | workload, data | command | check, pass rule | records | estimate |
|---|---|---|---|---|---|---|
| R1-race-nodocker | search, whole-trace and sum speed, load time and disk against the in-process rivals | `dev`, `small`, `real-wildchat`; pinned lane + latest LanceDB | `bench/run-fair.sh <p> nodocker` (`RESULTS=<P>/results/<lane>`) | each manifest: publishable (timed) or only `UNTIMED` (dry); every step's Q1..Q8 `ok` | the race's result files and manifests | ~1.5 to 2 h |
| R2-race-docker | the same against the server rivals (ClickHouse, Quickwit, Elasticsearch, GreptimeDB, Postgres, ParadeDB, OpenObserve) | same profiles; `real-wildchat` without Postgres and ParadeDB (they refuse U+0000); Doris left out (never publishable) | `ONLY="..." bench/run-fair.sh <p> docker`, latest lane for Postgres and GreptimeDB | as R1 | as R1 | ~2 h |
| C1-trace-queries | "whole-trace queries" are fast (Q4, Q5, Q7) | R1 + R2 results of `small`, `real-wildchat` | in the orchestrator (no run) | each query: Magpie's warm median is the lowest of every rival product → PASS, else LOSS with the faster rival | Magpie ms, best rival and its ms, ratio (derived) | seconds |
| C2-sums | sums are fast (Q6) | as C1 | as C1 | as C1 | as C1 | seconds |
| C3-search | full-text search is fast (Q1, Q2, Q3, Q8) | as C1 | as C1 | as C1 | as C1 | seconds |
| C4-disk | disk close to Quickwit (docs/LAUNCH.md 15a) | at-rest L of Magpie and Quickwit (`bench/fair-disk.mjs`) | as C1 | L(Magpie) / L(Quickwit) ≤ `race.disk_bar` (1.05) on each profile → PASS, else LOSS | both L, the ratio, the A ratio | seconds |
| C5-load | load time against the rivals (information: no public claim yet) | as C1 | as C1 | Magpie's load time is the lowest → PASS, else LOSS | load seconds | seconds |
| L1-ingest-http-1k | the highest sustained ingest through OTLP/HTTP protobuf | 1 KB spans, 10 per trace, 50 traces per request; clients step up `S.ingest.steps` (1 to 256) for `step_secs` (60) each, until more than half of the answers are not OK or the server ends | `magpie-proof ingest --proto http` | every accepted span read back whole and once (all 13 fields); the store's count equals the export; a clean stop (exit 0) and the same count after a restart; the lightest step all OK; every refusal a documented one (429 BUSY, 503 BODY_TIMEOUT, ...) | per step: accepted spans/s, MB/s, p50/p99 of accepted writes, answers by class, retries, server CPU per span, server peak memory; the best step; the first step with refusals | ~15 min |
| L1b-ingest-http-50k | the same with 50 KB spans (the research's typical size) | `steps_50k`, `step_secs_50k`, 2 traces per request; a free-disk guard per step | `magpie-proof ingest --span-bytes 50000` | as L1 | as L1 | ~10 to 20 min |
| L1c-sdk-batch-http / -grpc | the default `--max-body-bytes` (64 MiB since D341, ANU-87) takes an OpenTelemetry SDK's default export (512 spans, `OTEL_BSP_MAX_EXPORT_BATCH_SIZE`) of typical 50 KB LLM spans (~26 MB) | `S.sdk_batch`: 64 traces of 8 spans of 50 KB per request; 1 and 4 clients; default server flags | `magpie-proof ingest --batch-traces 64 --spans-per-trace 8 --span-bytes 50000` | as L1: must PASS (fixed by ANU-87, cf2c9d1) | as L1 | ~5 min each |
| L2-ingest-grpc-1k | the same through OTLP/gRPC | as L1 | `magpie-proof ingest --proto grpc` | as L1 (gRPC codes: UNAVAILABLE BUSY, ...) | as L1 | ~15 min |
| L3-ingest-json-messages | the JSON door and the GenAI message mapping under load | OTLP/HTTP JSON, `gen_ai.input.messages` lists | `magpie-proof ingest --proto http-json --shape messages` | as L1; the stored text (`user: ...`) equal byte for byte | as L1 | ~8 min |
| L4-sustained | edge row: 1,000 spans/s of 50 KB, `--durability disk`, for 600 s | 16 clients, 1 trace of 10 spans per request, an absolute schedule | `magpie-proof ingest --rates 1000 --must-sustain 0.97` | as L1; target: accepted spans ≥ 0.97 × rate × seconds (a miss is a LOSS with its numbers) | the rate held, p50/p99, server CPU cores and peak memory | ~20 min (30 GB raw) |
| L4b-peaks | the tier peak above the sustained rate | `S.sustained.peaks` (1,200 and 2,000 spans/s) for `peak_secs` (120) | as L4 | as L4 | as L4 | ~10 min |
| L5-under-load-q1 / -q8 | query p50/p99 of the 8 checked queries while ingest runs at the tier peaks (2, 12, 120, 1,200 spans/s) | base store `small` (library load), background spans that change no answer; 1 and 8 query threads | `magpie-proof under-load` | every answer equal to `truth.json` in every phase; every background span read back; the base spans counted | per phase and query: n, p50, p99, max; the background record | ~10 min each |
| L6-lib-ingest-max | the library's highest ingest | `magpie-stress ingest-max --secs 20` | in the stress tree | its `pass` | its cases | ~2 min |
| L10-mask-lib | the price of "masked on write" in the library | `small` and `real-wildchat`, mask off and on (`bench/magpie/mask-10-rules.json`), back to back, `rounds` (2) | `MASK=... bench/magpie/run.sh <p> zstd9-b1048576` | every query `ok` in each run; the on run says it was masked | load seconds off/on (median), the cost in % (derived) | ~20 to 40 min |
| L10b-mask-server | the same through the server | best ingest step, off vs on (`--mask`) | `magpie-proof ingest` twice | as L1, both | both best steps | ~15 min |

### Window 2: heavy, scale, S3 (quiet machine, about 11 to 14 h; can be split)

| row | claim / question | workload, data | command | check, pass rule | records | estimate |
|---|---|---|---|---|---|---|
| SC-<spans>-<bytes> | the scale limit at this size | generated spans in time order (the scale generator), `S.scale.spans` (1M, 3M, 10M, 30M, 100M, 1G) × `S.scale.span_bytes` (1K, 5K, 25K, 50K), smallest first | `magpie-scale run --keep --store <P>/work/store`, then `magpie-proof store-bytes`; at `ops_on` (100M × 1K) also `pages`, `segments`, `scores`, `delete`, `retention` | `ok` and every query `ok`; L read from the store's commit (`CommitPoint::files`) and L ≤ W; each extra command's checks | load spans/s and MB/s (the library, `magpie-scale`'s default durability `none`, as F21), L, A and raw bytes per span, peak RSS, each query's warm median | 100M × 1K: ~943 s load (F21) + checks; others scale with spans × bytes |
| SC-fit-1K | the largest 1 KB store this machine's disk allows, when the largest grid row does not fit | `fit_largest`: (free − 25 GB) / 1.5 / 1,000 B, in whole millions, at most `laptop_max_spans` | as SC | as SC | as SC | as SC |
| L8c-bigtrace-50k | edge row: one trace of 100,000 spans of 50 KB | one trace, requests of 1,000 spans | `magpie-proof bigtrace --spans 100000 --span-bytes 50000` | as L8 | as L8 | ~20 min |
| S3-minio | S3 mode at scale on a local MinIO | writer at `S.s3.rate` (120 spans/s, the scale-up peak) of 50 KB for `secs` (1,800); a read-only reader | `magpie-proof s3 --minio <binary>` | every accepted span read back from the READER, 0 missing, 0 changed; a writer killed and started again has the same count | S3 requests per hour and per GB uploaded (writer), per query (reader), fetched bytes, the cold first query | ~40 min |
| R4-race-heavy / R4b-race-heavy-docker | the race at the largest generated profile | `heavy`; R4 the in-process engines (Docker off), R4b the server engines (Docker on, one container at a time) | `bench/run-fair.sh heavy nodocker`; `... heavy docker` | as R1 | as R1 | ~4 h each (FAIR-RUN, scaled; an estimate) |

A scale row is NOT RUN when the bench/scale guard would refuse it: it needs `disk_factor × spans × bytes +
min_free_disk_gb` free (1.5 × raw + 25 GB; 100M × 1 KB needs 175 GB). On this Mac (about 170 to 180 GB free) that
means: every 1M row, 3M up to 25 KB, 10M at 1K and 5K, 30M at 1K, and 100M × 1K only when 175 GB are free (else
SC-fit-1K takes the largest that fits). These are the guard's arithmetic, not a measurement; the orchestrator reads
the free disk at the row's start.

### Window any: correctness and failure (a busy machine is fine; times are labelled, never results)

| row | claim / question | workload | command | check, pass rule | records |
|---|---|---|---|---|---|
| L7-bigspan-default | the largest span with the default limits; edge row: one span of 30 MB must be accepted | one span per size: 1, 5, 20, 30, 60, 100 MB (100 MB is over the 64 MiB body limit) | `magpie-proof bigspan --sizes 1M,5M,20M,30M,60M,100M --must-accept 30M` | an accepted span: read back byte for byte, a 16+ letter word at its end found, a phrase of its last 3 words found; a refused one: a documented 413 class that reaches a client which reads the answer after its whole body (D341 reads and drops the rest), nothing of the trace stored; 30 MB not accepted is a LOSS | per size: answer, write time, server peak memory |
| L7g-bigspan-grpc | the same through OTLP/gRPC | as L7 | `... --proto grpc` | as L7 (refused: `ResourceExhausted TOO_LARGE`) | as L7 |
| L7c-lib-bigspan | the library's own big-span limit | `magpie-stress bigspan` | stress tree | `pass` | its sizes |
| L8-bigtrace | edge row: one trace of 100,000 spans | 3,000, 10,000, 30,000, 100,000 spans of 1 KB | `magpie-proof bigtrace` | the span list walked to the end gives N distinct spans; count by trace id = N; a word of the last span found; every span read back | write time, spans/s, list walk time, GET of the whole trace (time, bytes, whether it completes), server peak memory |
| L8b-lib-bigtrace | the library's own big-trace limit | `magpie-stress bigtrace` | stress tree | `pass` | its cases |
| L9-tenants | many tenants, `--max-open-tenants 100` | new tenants step up 10, 100, 300, 1,000, 3,000 (each its own generator tag), writes to a sample of old ones too; HTTP protobuf | `magpie-proof tenants --steps ... --max-open 100` | answer checks: no crash; every not-OK answer a clear refusal (`503 tenant`, `429 BUSY`, the documented deadlines; `503 cannot` is not); every tenant's spans read back whole and once from its own store only (no foreign span); `GET /v1/storage` count = spans exported per tenant; a tenant refused on every try has no store; clean stop; the same counts after a restart. Target: the first step (not over `--max-open`) all OK at the first try (a miss is a LOSS) | per step: answers by class, p50/p99 of new and old writes, server memory now and peak, threads, open files, disk per tenant; `ulimit -n`, `kern.num_taskthreads`, `kern.maxfilesperproc`; the failure mode where it stops |
| L9b-tenants-high | past the thread room (ANU-88, F100, D342..D346) | `--max-open 1000`, steps 100, 300, 1,000, 2,000, then a burst: reads of 600 tenants at once (`--burst 600`), past this Mac's room of about 267 stores | `magpie-proof tenants --max-open 1000 --burst 600` | must PASS: every acked span visible on the live server and after a restart, no folder left for a tenant with no store, stop exit 0, every refusal a clear `503 THREADS` or tenant-limit `503` with `Retry-After` (an HTTP 429/503 without it is not clear), every tenant refused in the burst answers at a later try. A `503 THREADS` is allowed, not required: on macOS the server keeps itself under the limit by closing the store used longest ago, so all OK is the right answer there; the 503 itself is proved on Linux in F100 (Docker `--pids-limit 700`: 4 of 140 got `503 THREADS`, all accepted spans shown). The count is recorded (`burst.threads_refusals`) | as L9, and the burst's answers, the room the server printed, its threads |
| K1-killsoak-disk / -os | 0 accepted writes lost over many `kill -9` of the server | load for 2 h (disk) / 1 h (os), a kill every 30 to 120 s (it waits up to 5 s for a request in flight), restart on the same store each time | `magpie-proof killsoak --server-args "--durability disk"` (refuses `--durability none` unless `--negative-control 1`) | the server never ended by itself and started again after every kill; at least one kill hit requests in flight; after every kill the store holds every span acked so far and no more than were sent; clean stop; every acked span read back whole and once, refused spans absent, no foreign span; `/v1/storage` = spans exported; every request with no answer is in the store whole or not at all | kills, kills with requests in flight, acked spans, requests with no answer (whole / absent / in part), restart times p50 and max |
| K2-lib-crash | 0 accepted writes lost in the library at every kill point | `magpie-stress crash --n 100`, durability disk, os, and pieces on | stress tree | each `pass` | kills, writes |
| K3-lib-soak | hours of writes and reads with every count checked | `magpie-stress soak --secs 7200` | stress tree | `pass` | its counts |
| D1-diskfull | the disk fills up under load | a 2 GB APFS image (`hdiutil`), a filler file, load until refused, then space freed | `magpie-proof diskfull` (macOS only) | the server stays up; every refusal clear; 0 acknowledged spans lost or changed; writes accepted again after space is freed, without a restart | the first disk refusal's class and time, recovery time |
| S6-bindings | the Node and Python packages answer the 8 queries right | `small` | `npm ci && npm run build && npm test`; `node bench/node/run.mjs`; the Python package build and tests; `bench/python/run.py` | exit 0 of each (each exits 1 on a wrong answer) | - |
| S7-otel-e2e | real OpenTelemetry SDK exporters into the server | `crates/server/e2e` | `npm ci && MAGPIE_SERVER=<bin> node run.mjs` | exit 0 and the line `e2e: ok` | - |
| S8-import | `magpie-server import`: shuffle, import, 8 checks, every span equal (F40) | `small` | `RESULTS=<P>/results bench/import/run.sh small` | every check of `import-small.json` true | its memory peaks |

L1c and L7 must PASS since cf2c9d1 (ANU-87, F99, D341: `--max-body-bytes` 64 MiB by default, and over HTTP the rest of a body over the limit, by at most 64 MiB, is read and dropped, so the client gets the 413 and not a reset). Before that both failed in the dry runs of 2026-12-05 (dry, busy machine): L1c over HTTP had 10 answers `413 body` and 3 no answer, over gRPC 170 answers `ResourceExhausted TOO_LARGE`, 0 spans stored; L7 lost the 413 of its 20 MB span to a reset connection. The row that raised the limit by hand (L1d) and the raised-limit 30 MB row (L7b) were dropped: the defaults are now the same.

L9b-tenants-high runs on ANU-88 (merged at 1db7755; this branch has it since fe79a31). Before it, the proof-b builder's run
(`magpie-proof tenants --steps 100,200,300 --max-open 400 --old-sample 20`, 2026-12-05, dry, busy machine) found the
bug: at 300 open stores 6,143 threads, `503 cannot` (os error 35), 30 acked spans not visible until a restart, stop
exit 1, a folder left (F100 point 1). On fe79a31 by hand (`--steps 100,300 --max-open 1000 --burst 300`, dry, busy
machine): every check passed, and the burst of 300 reads at once got 300 answers OK, no `503 THREADS`: the server closes
the store used longest ago first and refuses only when every open store is in use, a request holds its store only while
it runs, and an export holds its own commit, not the store (`crates/server/src/api.rs`). So on this Mac no traffic of
this tool fills the room of about 267 stores; the `503 THREADS` path is shown by the unit tests of
`crates/server/src/tenants.rs` and by the review's Linux run with `--pids-limit 700` (F100 point 7). Showing it here would
need the server in a Linux container with a pids limit (not built).

D1-diskfull runs on the full-disk fixes (F97, F98, ANU-86), merged into `main` at 4ac8f75 and into this branch at
b77245a: it must PASS. Before that merge it failed as expected (a disk error was a `503 io` and writes did not come
back by themselves).

### AWS (Linux arm64)

| row | claim / question | command |
|---|---|---|
| SC-1G-<bytes> | the large tier: 1 billion spans (10M/day for 90 days is 900M) | on a Linux machine: `python3 -I bench/launch-proof/run.py run --window aws --run-dir <big disk>/lp-run` |

Budget (the owner, 2026-12-05): the AWS spend stays under 2,500 INR and is used by the race and the 1 B run of the main
session. This campaign's timed rows run on the laptop only; on the laptop the SC-1G rows are NOT RUN by design (over
`laptop_max_spans`). On Linux the orchestrator has no `pmset` and no `slot.sh` (steps run directly), the run folder on
the given disk, the same guard. The real S3 run of `scripts/s3-real-run.sh` stays with the main session.

### Last: the cost table

| row | what | inputs | pass rule |
|---|---|---|---|
| Z-cost | what Magpie costs to run per company tier, next to each vendor's list price | `inputs.json` written by the orchestrator from the rows' results (only PASS rows; L4 also as LOSS): disk bytes per span (SC rows: L and A), ingest spans/s and server CPU per span (L1, L1b, L2), sustained (L4, L4b), memory (SC peak RSS), query latency (SC, L5), S3 requests (S3-minio), the EC2 test when `results/ec2-deploy-2026-12-05/cost-inputs.json` exists; `prices/aws-prices.json` (made by `prices/fetch-aws.sh` with the owner's `aws login`, us-east-1, the query and the date kept); `prices/vendors.json` (from the scale research, each with its link and read date). L5 is not an input (its base store is a bench profile, not a store of a tier's span size) | `cost.py` exits 0; it exits 1 and names each missing input |

Every cell of the cost table has its source or "derived: <formula>"; an estimate is never shown as a measurement. A dry
run's inputs carry `"fixture": true` and the table says DRY in every cell.

## Sizes (the research's defaults)

From `~/magpie-work-notes/2026-12-05/scale-tiers-research.md` (its tiers, peaks and span sizes are that report's
estimates, not measurements):

| tier | spans/day | held | spans held | peak spans/s |
|---|---|---|---|---|
| small team | 10,000 | 30 days | 300,000 | 2 |
| startup | 100,000 | 30 days | 3,000,000 | 12 |
| scale-up | 1,000,000 | 90 days | 90,000,000 | 120 |
| large | 10,000,000 | 90 days | 900,000,000 | 1,200 |

Scale steps 3M (the startup month), 10M, 30M (the scale-up month), 100M (scale-up 90 days; the laptop headline), 1G
(the large tier; AWS). Span sizes 1 KB, 5 KB, 25 KB and 50 KB (the typical one) where the disk allows. Edge rows: one
trace of 100,000 spans, one span of 30 MB, 1,000 spans/s of 50 KB with `--durability disk`. Change any of them in
`sizes.json` or with `--set` (for example `--set scale.spans=[3000000,10000000]`).

## Window plan

Every hour below is an ESTIMATE from the rows' estimates (FAIR-RUN's untimed runs, F21, gate 6's README), never a
measurement. All on this laptop (Rule 2: one window at a time, nothing else running, AC power; the preflight checks
power, load, slots and Docker before each timed row). No AWS: 0 INR. Quiet windows 0, 1, 2a, 2b: about 22 to 29 h;
with the `any` rows about 30 to 37 h.

| window | rows | machine | estimate |
|---|---|---|---|
| 0 | G6-pieces | quiet, nothing else (gate 6 holds every slot) | 4 to 8 h |
| 1 | R1; L1, L1b, L1c (2), L2, L3, L4, L4b, L5 (2), L6, L10, L10b; then R2 (Docker on); then C1..C5 | quiet; Docker off, then on for R2 | ~7 h (R1 ~2 h, R2 ~2 h, L4 ~0.5 h, L10 ~0.5 h, the rest ~2 h) |
| 2a | R4-race-heavy, then R4b-race-heavy-docker | quiet; Docker off for R4, on for R4b | ~8 h |
| 2b | SC grid that fits the disk (11 rows: 1M to 100M x 1K, 1M to 10M x 5K, 1M and 3M x 25K, 1M x 50K; 364 GB raw in all), L8c, S3-minio | quiet; Docker off; 186 GB free needed for 100M x 1K | 3 to 6 h (load alone ~1 h from F21's 9.4 s per GB; generation, checks and extra commands the rest) |
| any | L7, L7g, L7c, L8, L8b, L9, L9b, K1 (2), K2, K3, D1, S6, S7, S8 | not timed (answers only), but not during a timed window: they load the machine | ~7.5 h (K1-disk 2 h, K3 2 h, K1-os 1 h, K2 ~0.75 h, the rest ~1.5 h) |
| last | Z-cost | anywhere, after `prices/fetch-aws.sh` (a free price-list call) | seconds |

Order: window 0 first, because gate 6 decides the default of `pieces`, and the race (window 1) must measure the
default the launch ships. Window 1 next: it makes the launch table (LAUNCH item 10, 11) and the claim rows. Window 2
then gives the scale and cost numbers (the 1 B row is the main session's AWS run). The `any` rows can run in any gap, before or between windows.

Must merge first:

1. Gate 6: the harness (`t3/gate6-harness-acceptance`) and the memory work it measures; without them G6-pieces is
   NOT RUN, and window 1 would measure a default that may change.
2. The doc-store level (LAUNCH item 7, branch `t3/docstore-zstd-levels`): it changes the disk of every store, so C4
   and every SC row must run after it.
3. Done: the disk-full fixes and D322 (a refused delete by filter must not stop a store from opening) are on `main`
   at 4ac8f75 and merged into this branch.
4. Not a merge, a setting: the Docker Desktop VM needs at least 8 CPUs and more than 6 GB for R2 and R4b (the server
   lane asks 8 CPUs and 6g, `bench/lane.sh`); on 2026-12-05 this Mac's VM had 4 CPUs and 6.2 GB, and `run-fair.sh`
   refuses that with exit 2 ("the Docker VM has 4 CPUs, the lane asks 8"). Every pinned image of the race was on this
   Docker on 2026-12-05. A dry run asks a 2-CPU, 2g lane instead (answers only). The orchestrator quits a Docker it
   started before the next row that does not need it, and a timed quiet row is NOT RUN while Docker runs.
5. For the cost table: `prices/aws-prices.json` (the owner runs `bench/launch-proof/prices/fetch-aws.sh` after
   `aws login`) and, when it lands, `results/ec2-deploy-2026-12-05/`.

## Claims this campaign checks, and wording found out of date

From a read of the README, `docs/guide/`, the package READMEs, `docs/PRODUCT.md`, `docs/MARKET.md`, `docs/LAUNCH.md`
and the landing page (`~/magpie-site`, read only) on 2026-12-05:

| claim (where) | row |
|---|---|
| "Small and fast, against 13 engines"; disk size, phrase search, whole-trace query, sums by model, load time (landing page, Bench panel) | R1, R2, R4, R4b, C1..C5 |
| "Full-text search ..., whole-trace queries and token/cost sums, in one engine" (README) | C1, C2, C3, S6, S8 |
| "OTLP over HTTP (protobuf or JSON) and gRPC, with the GenAI conventions mapped" (README) | L1, L2, L3, S7 |
| "Crash-safe writes: tested by killing it mid-write" (landing page); "a kill -9 loses no accepted write" (guide) | K1, K2, K3 |
| "Masked on write" (landing page, README) | L10, L10b (its price; what it masks is F53) |
| "up to 81% smaller" with pieces (landing page) | G6-pieces |
| large traces "30,000 and 100,000 spans in one trace, a 30 MB span" (MARKET) | L7, L8, L8b, L8c |
| tenants: "at most 100 open tenant stores"; "the 293rd store fails" (guide) | L9, L9b |
| S3: "tested on a local MinIO only" (README) | S3-minio (still MinIO; the real S3 run is the main session's) |
| "Speed of the server is not measured"; "No rate limit" (guide limits) | L1..L5 measure it; the limits page must change after window 1 |

Out of date or in conflict (for the main session; this branch changes none of them):

1. "up to 81% smaller", "stored once" (landing page) describe `pieces`, which is off by default; the page never says
   "with pieces on".
2. "Private data never reaches disk" (landing page): masking is off by default and finds only what a rule matches.
3. "Safe upgrades" (landing page) against "no upgrade in place before release 1" (guide).
4. `docs/guide/limits.md`: format "13 today" (it is 14), schema 13 disk numbers, and a link to a README table
   (`#numbers-so-far`) that no longer exists.
5. `docs/PRODUCT.md`: disk stage 2 "not merged" (it is), "we do not build a web UI" (the viewer exists).
6. The package READMEs show `npm install` / `pip install` with no "not published yet" note.
7. The Bench panel's "13 engines" includes Doris (never publishable today); Postgres and ParadeDB cannot load
   `real-wildchat`; the panel says "HEAVY DATA SET" but heavy runs in window 2.
8. The landing page says "open source" while the repo is private, and its S3 line has no "MinIO only" note.
9. "Other stores keep every copy" (landing page) has no source.
10. `docs/MARKET.md`: the rival table says "faster in all four" (old code, rivals at default settings) while the same
    file says it claims nothing.

## The dry run (untimed, busy machine: not results)

Nothing in this section is a result: every row ran on `sizes-dry.json` (tiny data), untimed, on a busy laptop
(other sessions, Docker of another session on). It proves the rows, their checks and the orchestrator, not Magpie's
speed. The run folders are in `~/magpie-work-notes/launch-proof/` (not in git).

### The final dry run: `dry-final`, commit a849b80, 2026-12-05 18:41 to 19:09 IST

`python3 -I bench/launch-proof/run.py run --dry --docker start-and-quit --run-dir ~/magpie-work-notes/launch-proof/dry-final`, exit 0.

| status | rows |
|---|---|
| PASS (47) | B0-build, B0b-stress-tree, B1-data, B2-race-setup; R1, R2, R4, R4b; L1, L1b, L1c-sdk-batch-http, L1c-sdk-batch-grpc, L2, L3, L4, L4b, L5-q1, L6, L10, L10b; C2, C4; SC-20K-1K, SC-60K-1K, SC-20K-5K, SC-60K-5K, SC-20K-25K, SC-20K-50K, SC-60K-25K, SC-60K-50K; L8c, S3-minio; L7, L7g, L7c, L8, L8b, L9; K1-disk, K1-os, K2, K3; D1; S6, S7, S8; Z-cost |
| LOSS (4) | C1, C3, C5: SQLite or DuckDB faster on the tiny `dev` data with a 2-CPU lane (dry: not a result; the claim rows are decided only by window 1). L9b: the target "past the thread room the burst got `503 THREADS`" was missed, every answer check passed (see below) |
| NOT RUN (6) | G6-pieces (the gate 6 harness is not merged); SC-fit-1K (by design: SC-60K-1K is the largest that fits); SC-1M-1K, -5K, -25K, -50K (over the dry laptop maximum of 60K spans) |
| FAIL | none |

What some rows showed (dry, busy machine; counts are checks, not speeds):

- D1-diskfull (on the full-disk fixes, ANU-86): 207,050 spans accepted until the first `503 io` refusal; while the disk
  stayed full 160 of 160 answers were `503 io`, the server stayed up; 209,820 acked spans read back whole and once;
  after the space was freed, writes came back with no restart (273,580 acked spans read back, again after a restart);
  0 missing, 0 changed, 0 refused-but-present.
- K1-killsoak-disk and -os: 4 kills each, all 4 with requests in flight; every acked span read back whole and once.
- L1c over HTTP and gRPC (64 traces x 8 spans x 50 KB = about 26 MB a request, defaults): every request accepted, 7,168
  spans read back each.
- L7 and L7g: 1 MB and 20 MB spans accepted and read back byte for byte, 70 MB refused with a 413 class that a client
  which reads after its whole body gets (D341).
- L9b (`--steps 100,300 --max-open 1000 --burst 300`): the thread room the server printed was 267 stores; the burst of
  300 reads at once got 300 answers OK in 1.5 s (server threads after: 5,897), so no `503 THREADS`. Every other
  check passed: no folder left, stop exit 0, every span back after a restart. See "The `503 THREADS` gap" below.

### Planted faults: `dry-plants` and `dry-zcost`

A planted fault must turn its row into FAIL (a planted kind each row type can have). Each ran on a copy (`cp -c -R`) of
`dry-final`, same binaries. Scripts: `~/magpie-work-notes/launch-proof/plants.sh`, `plants2.sh`, `plants3.sh`. The second and third used `run.py`
with the fixes below before they were committed (the Rust binaries are those of a849b80).

| row | plant | status | caught by |
|---|---|---|---|
| L1-ingest-http-1k | lost (one trace counted as accepted, never sent) | FAIL | every accepted span read back whole and once |
| L1b-ingest-http-50k | refused (a server limit below one request: every request refused) | FAIL | the lightest step: every request accepted at the first try |
| L2-ingest-grpc-1k | wrong (the reference of one accepted span changed by one byte) | FAIL | every accepted span read back whole and once |
| L5-under-load-q1 | wrong (one expected Q1 answer changed) | FAIL | Q1 equal to the truth in every phase |
| L7-bigspan-default | refused (a tiny `--max-body-bytes`) | FAIL | each size: accepted (`--must-accept`), the refusal reaches the client |
| L7g-bigspan-grpc | wrong (the expected bytes changed) | FAIL | the span read back byte for byte |
| L8-bigtrace | lost | FAIL | every accepted span of every trace read back whole and once |
| L9-tenants | lost | FAIL | every tenant's accepted spans read back whole and once |
| K1-killsoak-os | wrong | FAIL | every acked span read back whole and once |
| D1-diskfull | lost | FAIL | every accepted span read back (disk full, space freed, after a restart) |
| S3-minio | lost | FAIL | every accepted span read back from the reader, every query answer right |
| R1-race-nodocker | corrupt (the manifest: Q1 FAIL) | FAIL | the manifest's codes; C3-search after it: NOT RUN (it needs R1) |
| SC-20K-1K | corrupt (`scale.json`: Q1 not ok) | FAIL | magpie-scale checks: Q1 |
| L10-mask-lib | corrupt (a result file: Q1 not ok) | FAIL | queries not ok: Q1 |
| L10b-mask-server | corrupt (`result-off.json`: `pass` false) | FAIL | `pass` false with exit 0: a result and an exit that do not agree |
| S8-import | corrupt (`import-dev.json`: a check false) | FAIL | import checks: Q1 |
| L6-lib-ingest-max | corrupt (`stress-ingest-max.json`: `pass` false) | FAIL | `pass` is not true |
| K2-lib-crash | corrupt (`stress-crash-lp-disk.json`: `pass` false) | FAIL | `pass` is not true |
| Z-cost | missing (the S3 input taken out; `dry-zcost`, a fresh copy) | FAIL | `cost.py` exit 1: MISSING `s3.writer`, `s3.reader`, and nothing else |

The first planted run found four gaps, all in the campaign's tools, all fixed before the rows above ran again:

- R1 corrupt stayed PASS: the plant changed the first JSON file by name (a chDB result, not the manifest), and R1
  checked only the manifests. Now R1 also checks that every result file has the sha256 its manifest holds, and a
  corrupt plant changes the manifest first (tests: `test_v_race_and_planted_manifest`,
  `test_v_race_refuses_a_result_changed_after_its_manifest`).
- L6 and K2 failed for the wrong reason ("no stress-*.json"): `magpie-stress` fixes its result folder at build
  (`CARGO_MANIFEST_DIR`), and in the copied run folder cargo found the old build fresh, so the tool wrote into
  `dry-final`'s tree. B0b now gives the crate's `main.rs` a new time (cargo builds it again) and fails when the binary
  does not hold this run's tree path (`test_stress_tool_built_for_another_tree_is_a_fail`).
- L8 with `refused` ended with exit 2 (usage): `bigtrace` has no refused plant (only lost and wrong). A usage exit is
  a FAIL too, but not a proof; L8 now plants `lost`.
- Z-cost failed with three missing inputs, not one: in `dry-plants` the planted ingest and S3 rows had failed, so their
  inputs were gone too. It now runs alone in a fresh copy.

### Bugs found by the dry runs

Product (fixed on `main`, merged here):

| bug | Linear | found by | fixed |
|---|---|---|---|
| An OTLP SDK batch over the 4 MiB body limit was refused (HTTP `413 body`, some resets; gRPC `TOO_LARGE`): a default SDK batch of large spans could never be stored | ANU-87 | L1c | cf2c9d1 (D341, F99: 64 MiB default) |
| A 413 of a large span reached the client as a reset connection | ANU-87 | L7 | cf2c9d1 (D341: the rest of an oversized body is read and dropped) |
| Many tenant stores used up the threads of the process: `503 cannot` (os error 35), acked spans not visible until a restart, stop exit 1, a folder left | ANU-88 | L9b | 1db7755 (F100, D342..D346) |
| A full disk: `503 io` and writes did not come back by themselves | ANU-86 | D1 | 4ac8f75 (F97, F98) |

The campaign's own tools (fixed on this branch, each found by a row that failed):

- `bench/tantivy/run.sh` and `bench/tantivy-deep/run.sh` ran `./target/release/`, not cargo's target folder: every
  tantivy step of R1 failed ("No such file"). They now read `cargo metadata`.
- An untimed `run-fair.sh` exits 1 by design; a dry race now lets its manifest decide.
- C rows ran before R2 (NOT RUN): derived rows now run last in their window.
- A dry run with `--docker start-and-quit` never started Docker; the dry R2 lane asked 8 CPUs of a 4-CPU VM (exit 2):
  a dry lane is now 2 CPUs, 2g.
- R4 started Docker while it was still stopping ("Docker is not running"): start and quit wait for 3 stable checks,
  and R4 is split into R4 (Docker off) and R4b (Docker on).
- L8c sent 1,000 spans of 50 KB in one request (50 MB, a 413): its batch is now 200; a test checks that every
  request of every row fits the default body limit.
- Z-cost: `cost.py` refused the S3 record's extra fields; the orchestrator now passes only the fields it reads.
- `client::word` named an answer "-" when it began with a number.
- A corrupt plant reached `magpie-proof` as a flag; only `lost`, `wrong`, `refused` reach it now.
- The plants themselves: see the table above (R1, L6, K2, L8, Z-cost).

### The `503 THREADS` gap

On this Mac no traffic of `magpie-proof` makes the server answer `503 THREADS`: the server closes the store used
longest ago first and refuses only when every open store is in use at once, and a request holds its store only while
it runs. A burst of 300 at once (more than the room of 267) was all OK. So L9b's target stays a LOSS here, with every
answer check a PASS. The refusal itself is shown by the unit tests of `crates/server/src/tenants.rs` and the ANU-88
review's Linux run with `--pids-limit 700` (F100 point 7). To show it on a real client path we need the server in a
Linux container with a small pids limit and requests that hold their stores (not built).

### Runs by the builders (dry, busy machine)

- D1 on the merge of 4ac8f75 (56a42f4): 10 of 10 checks, first refusal `503 io:DISK_FULL` at 85,118,976 bytes free,
  257,680 acked spans read back, 0 lost.
- `magpie-proof killsoak` (builder b): 4 kills, 111,500 acked spans, 0 lost.
- The SDK batch on a5a0cfb (before ANU-87): HTTP 10 x `413 body` and 3 no answer, gRPC 170 x `TOO_LARGE`, 0 spans;
  with the limit raised by hand 15 requests OK, 7,680 spans.
- Tenants on fe79a31 by hand (`--steps 100,300 --max-open 1000 --burst 300`): room 267, 300 reads at once all OK, every
  check passed.

## Limits of the campaign

- One laptop (Apple M5, 10 cores, 24 GB) for every row but the AWS one; a result holds for this machine.
- The scale rows use the scale generator's synthetic text; the race and the mask rows also use real chats
  (`real-wildchat`), never other real sets for speed.
- `magpie-proof` is one client process: at very high rates the client can limit the load. Each step records the
  client's own CPU (`client_cpu_cores`): a step where it is near the core count says the client, not the server, was
  the limit.
- The S3 row runs on a local MinIO: its request counts are real requests of Magpie, its times are not those of S3.
- A timed row's preflight is the orchestrator's own reading; the race and gate 6 also apply their own, stricter gates.
- D1 detaches and deletes its disk image when it ends (`image.detach` in its result). A D1 killed by a signal cannot:
  its image stays attached (a trial run stopped by hand on 2026-12-05 left one). Find it with `hdiutil info` (mount
  point under the run folder) and detach it with `hdiutil detach /dev/diskN`.
