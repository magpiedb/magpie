# AGENTS.md

Rules and verified facts for any AI agent (or person) that works in this repo. Read it before you change anything. Keep it short and true: when you learn something that would have saved you time or a mistake, add it here in the same change.

## What this is

Magpie is a trace store for AI agents: full-text search over prompts, whole-trace queries, and sums, in one engine. Rust core on Tantivy. It is a product in progress, not a scratch repo.

Magpie is for any company, not for one framework (Anurag, 2026-11-29). The main doors are OpenTelemetry (`magpie-server`) and the library (Rust, Node, later Python). Framework adapters such as `bindings/mastra` are thin and optional. Never publish anything with the Mastra name: `bindings/mastra/package.json` stays `"private": true`, and no release workflow publishes it (Anurag, 2026-11-29). Learn from other products (Langfuse, LangSmith, Datadog, Braintrust, Mastra) through public docs and open code only; never copy private company code or details into this repo.

- Names (2026-11-29): the product is Magpie. In the package shops the name is `magpiedb`, because `magpie` is taken on crates.io, npm and PyPI: the Rust crate `magpiedb` (`crates/core`; before: `magpie-core`), the npm package `magpiedb` with `magpiedb-<platform>` binaries, the PyPI package `magpiedb` (`import magpiedb`). The server stays `magpie-server`. Old sections of `docs/FINDINGS.md` and files in `results/` keep the old names.
- Plan and status: `docs/PRODUCT.md` (start here), `docs/PLAN.md` (engine decisions D1.., stop conditions).
- What the market needs: `docs/MARKET.md` (features of 10 products, what the store must do for each, Magpie's status, the must-have list; sources in `docs/market/`). The order of the roadmap comes from it. Update its "Magpie today" cell in the same change that ships a feature.
- Every measurement: `docs/FINDINGS.md` (F1..), raw files in `results/`.
- Work items: Linear, personal workspace "Anurag Ojha", team `ANU`, project "Magpie".

## What we believe (Anurag, 2026-12-01)

- Proof, not assumption. You are a model: never assume. Read the code, read the docs, look on the internet, run it.
- Prove the worst case for real: the data set that loses, the crash at the bad moment, the rival with its best settings.
- Scale, not short-term happiness. Architecture and foundation, not random change.
- A product, not a project: a company must be able to run it for years (failure, upgrades, security).
- A measured loss gets a plan to win, never "close".
- If you need a resource (a machine, an account, a key), ask for it.
- A bug: first reproduce it (a test that fails), then fix it, then a review by another model, then merge. Never fix a bug you did not see fail.

## Rule 1: no claim without proof

This repo exists to show numbers to other people. A wrong number is worse than no number.

- A number goes into a doc only with its source: a file in `results/`, a test, or a command a reader can run.
- A time counts only if the answer was checked as correct. A wrong answer is a FAIL, not a time.
- If you did not measure it, write "not measured" or "OPEN". Do not estimate and present it as a result.
- Before you state a fact about the code or the repo, look: read the file, run the command. Do not answer from memory of an earlier state. Files change between sessions.
- State limits next to results: one machine, synthetic text, what was not tested.
- Numbers from other vendors are reference points with a link, never "we beat X" unless we ran X ourselves on the same data.

Mistakes already made here (do not repeat):
- A commit message said "10 engines" when 8 were tested. Count from `results/`, not from memory.
- Three engines returned saved answers on repeat runs (result caches on by default), which looked 20x faster than real. Turn result caches off and say so.
- A doc line said a scale run was "not re-queried after the fixes" when it had been. Check the order of events in the logs before you write about them.
- A test script reused an old container with less memory than the script said.
- `for a in "x y"; do cmd $a; done` in zsh passes ONE argument. Use `${=a}` or an array.
- In zsh a glob that matches nothing stops the whole command: `rm -rf a b*` then deletes nothing, not even `a`. Use `setopt nullglob` or `find`.
- The first write-log version passed its own smoke test and still had 3 data-loss bugs. They were found only by tests that crash the store at random points and compare with a reference. New storage code is not done until the model test and `magpie-stress crash` cover it.
- Real text has U+2028/U+2029. They are legal inside JSON strings, but Node's `readline` splits lines on them, so a harness reads half a span. `bench/real/convert.mjs` writes them as `\u2028` escapes.
- `ps` RSS counts file cache from mmap. For memory limits use `phys_footprint` (see `bench/scale/src/main.rs` `rss_now`). The same holds for `peak_rss_mb` in the scale result files (`ru_maxrss`): it is not the engine's own memory.
- A ticket comment said what a profile showed before the profile file was read. The file did not exist (the run ended before the profiler started). Read the output first, then write about it.
- "A dropped store does not wait for its merges" was taken as harmless. It was not: Tantivy frees a dropped index writer's lock at once but still runs its queued tasks, so a merge ended after the drop and deleted files that the next store in the same process had just opened (F24). A flaky test is a bug report: find the cause before you call it noise.
- A helper reported a load 30x slower on real data; on a quiet machine it was not slower at all. Times from a busy machine are not even good for comparisons between two runs.
- A test script step was `run && mv result ...; git checkout old-result`. The step's status was that of `git checkout`, so two failed crash runs showed as PASS. Only the missing result files gave it away. Take the status from the test command itself, and read the result file before you write "pass".
- Two helpers each wrote a rule for the same thing (the preview of a trace's output). After they were made one rule, the crash test failed on every kill: its reference still had the old rule. When a rule changes, search every reference copy of it: `crates/core/tests/model.rs`, `stress/src/main.rs`, `bench/SPEC.md`, the package READMEs.
- A helper reported a test that failed 1 time in 40 and guessed the cause. The guess was close but not the cause. Make the error print its reason, catch one failure, then widen the race with a switch until the old code fails often (F43).
- Our ClickHouse test made its text index without word positions, and we called its phrase time (86 ms) a result. The option that keeps positions was in the version we ran. Before you compare with another engine, read its docs for the index option that fits the query, and write the setting in the result file.
- A brief said the made-up text has few repeats. It was 72% repeats. Measure the data before you explain a size with it.
- A data set's card gave wrong counts (LMCache: 787 sessions on the card, 767 in the files). Count the rows before you write a number.
- A doc blamed battery power for a slower 100 M load, from one number (the one-core generator was slower on battery). On AC power the same loads were slower still; the cause was in the code (F21). Before you blame the machine, check the thing you blame on the same runs you explain.
- A ticket said that Thai text was "one long token". It was 12 pieces, cut at the tone marks. Print the tokens before you write what the tokenizer does.
- The model test's generator could make two query shapes (an `or` next to another field in a span condition; saved sums with a time range below the top of a tree), but made them too rarely: two planted bugs passed. A generator that can make a shape is not proof that it does. Plant the bug and see the test fail.
- Two merge rules gave the same counts in a measurement. The cause was a third thing (the merge limit after a reopen). When two variants give the same numbers, check that the switch works before you write about them.
- A smoke test said "the segment is not written again" and still passed with the rule turned off: its segments were too small to count as finished. Plant the bug to see the test fail.
- In zsh, `cmd 2>&1 >/dev/null | grep x` sends stdout to the pipe too (multios): 200 MB of text went into the tool output. Write to files: `( cmd > /dev/null ) 2> err.txt`.
- A load with a mask policy showed 0% more time on three data sets. The masking still costs CPU: it runs on the caller's thread, and the writer thread was the slow one. A wall time of a pipeline with two threads shows only the cost on the slower one (F55).
- A count of the steps of a search left out the look-ups of a term in a word list. The count said 2.0 to 3.6 times today's work for a word; the clock said 2.4 to 18 times (F51). A count predicts a time only when it holds every kind of work: time one case before you trust it.
- `git checkout <file>` was used to take back one edit. It took back every edit of the session in that file. Take one edit back with the editor.
- Two branches each added tests at the end of one file. Git put the last lines they share (`Ok(())` and `}`) after the conflict block, and "keep both sides" left the first test open. After a conflict, run `cargo check --workspace --all-targets` before the long test script.

## Rule 2: timed runs need a quiet machine

- Run timed benchmarks one at a time, with nothing else running: no builds, no tests, no other agents.
- On macOS every commit and every `Durability::Disk` write does a full disk flush (`F_FULLFSYNC`). It slows every other writer on the machine. A test suite that runs in parallel makes write numbers wrong by 4x or more.
- Subagents may build and run small tests in parallel. They must not run timed benchmarks. The main session runs those after the agents finish.
- Check the power first: `pmset -g batt` must say `AC Power`. On battery the one-core scale generator was 32% slower (F18, F21). The loads and queries were not slower on battery, but runs from two sessions on this laptop still differ by 10 to 20%: compare only runs made back to back in one session (F21).

## Layout

```
crates/core/        magpiedb (the Rust crate): the engine (lib). tests/smoke.rs, tests/model.rs; src/mask.rs + tests/mask.rs: masking of private data before the write log (D77); src/cut.rs: the cut of a long text into pieces, the one copy of the rules (D84); tests/pieces.rs: the file format of pieces, schema 10 (D80 to D82), and the cut with every piece own behind a test switch (ANU-72 build step 2, D84 to D88, F58)
bindings/node/      magpiedb (npm): napi-rs binding of the engine. README.md, index.d.ts, test/
bindings/python/    magpiedb (PyPI, `import magpiedb`): pyo3 + maturin binding of the engine, one abi3 wheel for CPython 3.9+. README.md, python/magpiedb/__init__.pyi, tests/
bindings/mastra/    magpiedb-mastra (private, never published): Mastra observability store (spans, traces) on the Node package. README.md: mapping, Mastra test counts, gaps
crates/server/      magpie-server: OTLP in (HTTP, gRPC), JSON query API out. README.md has the API and the GenAI mapping
crates/s3/          magpie-s3: the library `magpie_s3` (writer with uploads, lease and cleanup; reader with a block cache) that `magpie-server --s3` uses, and the old prototype commands. docs/S3.md; F44
bench/SPEC.md       the benchmark contract: 8 queries with known answers
bench/gen.mjs       makes data/<profile>/spans.ndjson + truth.json (data/ is not in git)
bench/real/         makes data/real-swe-smith, data/real-wildchat, and data/real-lmcache + data/real-lmcache-new (LMCache agentic traces: each model call with its whole message list, and the same runs with new messages only) from public data sets (real text)
bench/magpie/       the 8 queries through the Rust crate; also the "live" scenario
bench/node/run.mjs  the 8 queries through the Node package (checks only, writes nothing to results/)
bench/python/run.py the 8 queries through the Python package (checks only, writes nothing to results/)
bench/scale/        scale test: data generated in process, answers checked
bench/import/       the proof of `magpie-server import`: shuffle, import, 8 checks, every span equal, files per moment, peak memory; F40
bench/tenants/      what many tenants cost in one process (one store each, or one shared store); F25
bench/<engine>/     one harness per other engine (needs Docker for the servers)
bench/report.mjs    results/*.json -> results/TABLES.md
stress/             crash, concurrency, updates, big spans, soak
results/            raw result files. Never edit by hand.
testdata/           query-examples.json: queries with answers that the Node package and the server both run (the JSON contract, D24)
docs/               QUICKSTART.md (every command on it was run: run them again when a route or an answer changes), PRODUCT.md, PLAN.md, FINDINGS.md, MARKET.md, DESIGN-PIECES.md (the design for "store and index a repeated piece once", ANU-72: its build step 1, the file format of schema 10, is in the store (F56); nothing is cut yet; its sizes are from the bench; the counting programs are in `bench/pieces-estimate/`); market/: the research reports behind MARKET.md (1 to 4: trace products; 5: the databases we compete with); img/: the two system design pictures and the script that draws them
```

## Commands that work (checked 2026-11-29)

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk   # this Mac only: default SDK is newer than the linker
cargo test --release -p magpiedb -- --test-threads=4   # unit + smoke + model test (about 1.5 min; 81 s on 2026-11-29)
node bench/gen.mjs dev|small|heavy                  # 3 MB | 1.1 GB | 4.8 GB
node bench/extra.mjs dev|small|heavy                # extra.ndjson + truth-extra.json for Q12..Q23 (run.sh makes them if missing); base files never change (D28)
node bench/extra-verify.mjs dev|small|heavy         # brute-force check of truth-extra.json; exit 1 on a difference
node bench/real/convert.mjs swe-smith|wildchat <parquet files>   # 1.2 GB | 0.9 GB; download steps in bench/real/README.md
node bench/real/convert.mjs lmcache data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet   # 2.53 GB + 0.18 GB; give the files in order; download steps and sha256 in bench/real/README.md
node --max-old-space-size=8192 bench/real/check-lmcache.mjs data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet   # both data sets against the raw rows; exit 1 on a difference
bench/magpie/run.sh <dev|small|heavy> <lz4|zstd|zstd-cluster|zstd-t4> [live]
cargo run --release -p magpie-stress -- <crash|concurrent|updates|latency|memory|bigspan|bigtrace|export|soak|ingest-max|profile>
#   crash takes --durability none|os|disk and --n <kills>
cargo run --release -p magpie-scale -- run --spans N --span-bytes B   # see bench/scale/README.md for disk needs
cargo run --release -p magpie-scale -- pages --name N --out F          # on a store kept with --keep: trace pages 1, 10, 100, 1,000 from their cursors
cargo run --release -p magpie-scale -- segments --name N --out F       # on a kept store (or --store DIR): how well the segments follow time (counts, no times)
cargo run --release -p magpie-scale -- scores --name N --scores 20000 --out F   # on a kept store: writes scores and checks 6 sums of scores (CHANGES the store)
cargo run --release -p magpie-scale -- retention --name N --keep-share 0.5 --out F   # on a kept store: drops its older half ([--steps K] [--rewrite-dead]); CHANGES the store
CONTAINS_STORE=<store> CONTAINS_NEEDLES=a,b cargo test --release -p magpiedb --lib contains::tests::counts -- --ignored --nocapture   # what a `contains` search reads: words that match, span list bytes (CONTAINS_TEXTS="a b|c d" for texts of several pieces; CONTAINS_TIMES=1 adds times)
bench/import/run.sh <dev|small|heavy> [MB]            # proof of the import (F40): counts, bytes and memory, no times; RESULTS=<absolute dir> for runs that are not results
target/release/magpie-server import --dir <new store> --format magpie|otlp|langsmith [--memory-mb N] <files or ->   # old traces from files, in time order
cargo run --release -p magpie-stress -- bigtrace-work --tag NAME   # counts of the writer's work per batch of one big trace -> results/bigtrace-work-NAME.json (no times)
cargo run --release -p magpie-stress -- crash --durability disk --n 20 --big-from 2 --tag x-big-disk   # the crash test with every trace taken as a big one
CACHE_LAYOUT=facts cargo test --release -p magpiedb --lib cache_memory -- --ignored --nocapture       # memory of the cache for one trace of 100,000 spans (list: the old layout)
DISK_STORE=<store> [DISK_DATA=<spans.ndjson>] [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::parts -- --ignored --nocapture   # bytes of a store by kind of file, index and field
DISK_STORE=<store> DISK_TRIES=8:1000000,3:16384 [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::recompress -- --ignored --nocapture   # the stored spans at other levels and block sizes, and what a read unpacks
DISK_STORE=<store> DISK_WORK=<new folder> cargo test --release -p magpiedb --lib disk::reindex -- --ignored --nocapture   # what word positions cost
target/release/magpie-bench repeats <spans.ndjson> <out.json> [full-history]   # how much of the text is a repeat (messages, lines, chunks)
MASK=bench/magpie/mask-10-rules.json bench/magpie/run.sh <profile> <variant> [live]   # the same run with a mask policy in the loads (ANU-46): store and result file get "-mask" in the name, the result holds the counts per rule; the answers must still pass
printf 'mail bob@example.com\n' | target/release/magpie-server mask-test --mask <policy.json>   # try a mask policy: masked text on stdout, counts on stderr, nothing stored
bench/magpie/run.sh <profile> zstd<level>-b<block bytes>   # a load with given doc store settings. zstd9-b1048576 is the default of the core (D74); the variant `zstd` is zstd 3 with 16 KB blocks, the default until F50
bench/magpie/pieces.sh <data set> [full-history]     # ANU-72: a throw-away index with pieces: real bytes, checked answers, counted search work -> results/pieces-real-*.json (no times)
node bench/magpie/pieces-table.mjs > results/pieces-real-TABLES.md   # the table of those files
node bench/magpie/pieces-scrub.mjs results/pieces-real-real-*.json results/pieces-variant-real-*.json   # ALWAYS before a commit: the needles of a real data set are real text; this writes them as a hash
DISK_STORE=<store> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::page -- --ignored --nocapture   # what a page of 50 rows with previews reads: stored spans, summaries, MB to unpack
cargo run --release -p magpie-scale -- run --spans N --span-bytes B --zstd-level 3 --block-bytes 16384   # a scale run with other doc store settings (here: the old default; the scale results before F50 have it)
target/release/magpie-bench pieces <spans.ndjson> <work dir> <out.json> keep no-count && target/release/magpie-bench pieces-time <work dir> <out.json> [join=piece|scan]   # ANU-72: timed searches with pieces against today (quiet machine, AC power); the work dir holds real text: delete it
node bench/magpie/pieces-time-table.mjs > results/pieces-time-TABLES.md   # the table of those files (`... pieces-time-table.mjs 1c > results/pieces-time-1c-TABLES.md` for step 1c)
DATA=<abs data dir> bench/magpie/pieces1c.sh <data set> [full-history]   # ANU-72 step 1c: bytes, counted steps, checked answers for W and R (no times) -> results/pieces-1c-*.json; table: node bench/magpie/pieces-table1c.mjs
RUNS=all bench/magpie/pieces1c-time.sh <data set> [full-history]   # its timed run (quiet machine, AC power): the search of step 1b, W, W with the filter
DATA=<abs data dir> bench/magpie/pieces1d.sh <data set> [full-history]   # ANU-72 step 1d (new pieces stay in their span, repeats are pointers): bytes, texts read back, counted steps -> results/pieces-1d-*.json; table: node bench/magpie/pieces-table1d.mjs
bench/magpie/pieces1d-time.sh <data set> [full-history]   # its timed run -> results/pieces-time-1d-*.json; table: node bench/magpie/pieces-time-table.mjs 1d
DATA=<abs data dir> bench/magpie/pieces1e.sh <data set> [full-history]   # ANU-72 step 1e (step 1d with stitches at the seams, the phrase search in one pass): bytes, checked answers, counted work -> results/pieces-1e-*.json; STITCH=<positions>; table: node bench/magpie/pieces-table1e.mjs
DATA=<abs data dir> results/pieces-time-1e-run.sh   # its timed run on all seven data sets (30 min; quiet machine, AC power) -> results/pieces-time-1e-*.json and -TABLES.md; one data set: bench/magpie/pieces1e-time.sh <data set>
MASK=bench/magpie/mask-10-rules.json RESULTS=<abs dir> bench/magpie/run.sh <profile> zstd9-b1048576 [live]   # a load with a mask policy (ANU-46); read `mask` in the result file before you compare
python3 results/anu72-step2/plant.py "$PWD" /tmp/planted.json   # ANU-72 build steps 1 and 2: plants 38 bugs one at a time (25 of step 2, 13 of step 1 again), runs the tests, puts each file back (ONLY=8,15 for some of them); 62 min on 2026-12-01. Nothing else may build in the checkout while it runs. The script of step 1 (results/anu72-step1/plant.py) does not fit the code any more
cargo test --release -p magpiedb --test model model_cut -- --nocapture   # the model test with long texts that the store cuts (ANU-72 build step 2): prints how many long texts it made and how many queries over a cut it asked; fails under a floor
MAGPIE_TESTING_CUT_TEXTS=1 cargo test --release -p magpiedb -- --test-threads=4   # the whole core suite with the test switch on: every store cuts its texts of 256 bytes or more (a second run, not in place of the run with the switch off)
CUT=1 RESULTS=<abs dir> bench/magpie/run.sh <profile> zstd9-b1048576 [live]   # a load with the test switch on: store and result file get "-cut" in the name, the result says `"cut_texts": true`; the answers must still pass
cargo run --release -p magpie-stress -- crash --cut --durability disk --n 20 --tag anu72-step2-disk   # the crash test with the switch on and long texts (only `crash` takes --cut); the result says how many texts were cut
python3 results/anu72-step2/bytes.py > results/anu72-step2/bytes.json   # the bytes of a store that cuts against one that does not (F58): reads the reports of `disk::parts` next to it (parts-<data set>-off.json, -cut.json)
results/anu72-step2/timed.sh <this checkout> <a checkout of main at 7e3904b> [<a checkout of 010ccec>]   # the timed runs of build step 2 (quiet machine, AC power, about 2 hours): the switch off against main, then on against off. NOT run when it was written
DISK_STORE=<store> DISK_DATA=<spans.ndjson> DISK_OUT=<file> cargo test --release -p magpiedb --lib disk::parts -- --ignored --nocapture && python3 results/anu72-step1/bytes.py   # the bytes of schema 10 against schema 9 (F56): bytes.py reads the four reports next to it
node bench/report.mjs > results/TABLES.md
(cd bindings/node && npm ci && npm run build && npm test)   # Node package (checked 2026-11-29)
node bench/node/run.mjs dev                         # the 8 checks through the Node package; exits 1 on a wrong answer
(cd bindings/python && uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" && .venv/bin/maturin develop --release --uv && .venv/bin/python -m unittest discover -s tests)   # Python package (checked 2026-11-29)
bindings/python/.venv/bin/python bench/python/run.py dev   # the 8 checks through the Python package; exits 1 on a wrong answer
(cd bindings/python && .venv/bin/maturin build --release -o dist && .venv/bin/maturin sdist -o dist)   # wheel magpiedb-*.whl and source package (checked 2026-11-29)
(cd bindings/mastra && npm install && npm test && MASTRA_SRC=/tmp/mastra-src npm run test:mastra)   # needs bindings/node built and a Mastra checkout (checked 2026-11-29)
cargo test --release -p magpie-server                     # GenAI mapping, OTLP HTTP/gRPC, query API
cargo build --release -p magpie-server && (cd crates/server/e2e && npm ci && npm test)   # real OTel JS SDK -> server (tenants, API keys, TLS) -> HTTP API; needs the openssl command and Node 24
target/release/magpie-server keygen --tenant acme --rights read,write >> keys.jsonl     # a new API key: the file line on stdout, the key once on stderr
```

S3 tests against a local MinIO: `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3` (checked 2026-11-30; without `MINIO_BIN` each test prints SKIPPED, which is not a pass). `crates/server/tests/s3-planted.sh <out>` plants 12 bugs (feature `planted-bugs`; never in a normal build). The prototype commands: `docs/S3.md` section 4 (checked 2026-11-29). dl.min.io no longer serves MinIO binaries (410 Gone, the project is archived). Use the Homebrew bottle without installing it: `brew fetch --force-bottle minio`, then extract `bin/minio`. Its bucket PUT can fail just after `/minio/health/ready` says ready: retry it.

`bench/magpie/run.sh` exits with 1 when an answer is wrong. Not live, it also runs Q12..Q23 after the extra load (not for the `real-*` profiles: they have no extra data). `RESULTS=<absolute dir>` writes the result file there instead of `results/` (for runs that are not results).

`bench/gen.mjs` takes its words from `/usr/share/dict/words`. The data is the same on every run on one machine, but not across systems with another word list (macOS and Linux differ). The answers in `truth.json` always match the data made with them. All files in `results/` are from the macOS word list. On Debian or Ubuntu: `apt-get install wamerican`.

## Core facts that are easy to get wrong

- One store = one directory = one writer process. A second writer is refused. Read-only opens are fine.
- An open writer store holds 21 threads and about 7 MB before any write, whatever the `Options`. macOS stops a process at 6,144 threads: the 293rd open store failed, and then commits of open stores failed too (F25). Never open stores without a limit (the server's tenant router has `--max-open-tenants`).
- Tenants (D30): one store per tenant in the server, lower-case ids only (macOS file names ignore case). `--tenants-dir` starts only with `--auth keys` (the tenant comes from the API key) or `--auth trusted-header` (the server trusts `x-magpie-tenant`: only behind a proxy or Collector that authenticates the caller) (D34).
- Server auth (D34, `crates/server/src/auth.rs`): every new HTTP route goes into `ROUTES` with its right (a query: read; anything that changes data: write). With keys, an unlisted route answers 500 and does not run. The middleware overwrites `x-magpie-tenant` with the key's tenant; handlers keep reading that header. Never log a key.
- Workspace builds have rustls with two crypto providers (ring, and aws-lc-rs from magpie-s3). `tls::load` installs ring as the default; without that, rustls panics at the first handshake. A rustls client refuses a server certificate that is a CA: tests sign a `CA:FALSE` certificate with a test CA (`openssl` command).
- A store is TWO Tantivy indexes with one schema: spans in the store folder, and `traces/` with the trace summaries, the scores, the saved-sum rows and one commit record. Told apart by `doc_type` (span 0, summary 1, score 2, commit record 3, saved-sum row 4, session row 5).
- Each store commit commits `traces/` first, then the spans. The commit record says what the traces commit changed; if the process stops between the two, `open` takes that commit back in `traces/` (`Writer::repair`). Test: `crash_between_the_two_commits` (a child process aborts in that window).
- The writer keeps one summary per trace and one saved-sum row per (hour, kind, model), both rebuilt at each commit from the spans it touched. If you change how spans are written, the model test must still show "summary == summary computed from the live spans" and exact sums after every commit.
- The traces index also has one session row per session id (D31, `session.rs`). At each commit the writer rebuilds the row of every session that a touched trace was in before or is in after: the summaries in the last commit, minus the touched traces (by trace number), plus their new summaries. The commit record names them for `repair`. A trace's session before a commit is the one of the summary made at the last commit (`Facts::last`), or of the summary made from its committed facts when the trace is not in the cache. If you change how summaries are written, the model test must still show "session row == row computed from the live traces".
- Every trace has a number (`trace_num`, on spans and summaries), given by the writer. Joins in `find_traces` compare numbers through a bit set, not id strings. A span and its trace's summary must always carry the same number.
- A read-only store never uses Tantivy's `OnCommitWithDelay` reload: it goes through `Follow`/`Pinned` (D26), which take both indexes at one `wal_seq`. After a writer stops between its two commits, read-only opens fail (after 10 s) until a writer opens the store and repairs it.
- `Store::on_commit` runs inside Tantivy's commit: keep the hook short, never call the store from it, never panic. Copy or open the files in the hook: a merge can delete them soon after.
- Both indexes are opened through `IndexDir` (`crates/core/src/dir.rs`), never `Index::open_in_dir` or `MmapDirectory` directly. It flushes the drive once per commit point instead of once per file (macOS `F_FULLFSYNC`); that made commits 3 to 4x faster.
- A writer deletes leftover segment files of an unfinished commit when it opens (`remove_unfinished`). Without it, a later commit can fail with "file already exists" after a crash.
- `write` appends and does not look for an old version. `upsert` replaces by trace id + span id.
- `Store::aggregate_query(&AggregateQuery)` runs percentiles, sort and limit. The old 3-argument `aggregate` ignores them: every package must call `aggregate_query` (the Python package once did not; the shared examples caught it).
- Percentile `p` is kept in ten-thousandths of a percent and ranks are integer math: never compute ranks in floats (99.9 x 1000 / 100 lands above 999). With many small groups (group by trace) the sketch uses more memory than exact.
- `thenBy` in an aggregate works only with a time bucket in `groupBy` (D43). `sort` and `limit` then rank the series, not the rows. The rule is in `aggregate_query` and in `State::series` of `tests/model.rs`: change them together.
- A group by attribute has no column. The collector only marks the matching spans; `GroupSumSeg::by_attribute` makes the groups at the end of a segment from the terms of the path. The tags column has many values per span: `SegKey::each` gives every value once.
- A new `GroupBy` or `StrField` variant also goes into `rollup_plan`, `group_keys` in `tests/model.rs`, the `.d.ts`, the `.pyi` and the three READMEs. A sum that does not fit 64 bits is an error also in a row that `limit` cuts.
- `cargo test --release -p magpiedb --test model model_small -- --nocapture` prints how often each aggregate shape was checked; the test fails when a shape is below 1%.
- A new truth key in `bench/extra.mjs` must not call `rnd()`, or `extra.ndjson` changes. Check its sha256 before and after.
- Lists page by cursor (D32): `search_query`, `find_traces` and `find_sessions` share `count_and_page` and `TopByTime` in `query.rs`. A cursor is the sort key of the last row, not a snapshot. `testdata/query-examples.json` holds cursor strings as text: a change of the cursor encoding (`Pos`) changes that file. Span ties sort by span id, then trace id.
- The list collector (`TopByTimeSeg::collect`) must reject a document on its time before it reads an id column: almost every match loses on time alone. Reading the ids first cost 20% of the newest-spans list and the mix (F27).
- The read calls `trace_spans`, `get_span`, `export` and `export_scores` are in `crates/core/src/export.rs` (D44, D45). A stored span has its fields in `to_doc` order: the reader of the parent id (`ParentOf`) needs the parent id before the texts.
- A test for deleted spans must delete in the last commit and assert that `Store::segments` shows `deleted_docs > 0`. With an early delete, a merge removes the dead spans and the test proves nothing.
- A `\u2028` typed in a tool command can arrive as the raw character. Write `\u{2028}` in Rust and JS and `\N{LINE SEPARATOR}` in Python, then scan the changed files for the raw character.
- `n / 1e9` does not always load back as `n` nano-dollars above 2^51: the export writes the number that does.
- Previews of a trace (trace lists and session rows) come from the trace summary (D71): the first 200 characters (`KEPT_PREVIEW_CHARS`) of the input and the output. The rule that picks the span is in `trace::Running` only; the copies are `text_sources` in `tests/model.rs`, `expect_texts` in `stress/src/main.rs`, and `sources` in `tests/previews.rs`. Change them together, then plant the bugs of `results/planted-bugs-anu71.jsonl` again. The benchmark's Q13 and Q23 answers (`bench/SPEC.md`) depend on it.
- The traces index always has doc store blocks of 16,384 bytes and zstd 3 (`doc_store(opts, i)` in `store.rs`, D72). Never give it the span index's block size: a list of traces would unpack big blocks again.
- `Facts::forget_texts` relies on the new spans being the tail of `slots`.
- `testing::PREVIEW_READS` is per thread: call the list on the test thread.
- `model_small` run with only one or two other model tests can fail its 1% shape rule: run it alone or with the whole file.
- A top-50 helper in `bench/extra.mjs` that compared with the last row pushed gave a wrong truth; `extra-verify.mjs` caught it. Run it after every change of `extra.mjs`.
- A query struct made with `..Default::default()` in Rust has `limit: 0` (only the count). The default of 50 is the JSON default (`DEFAULT_LIMIT`), not the Rust one.
- A filter is a tree (D38): `and`, `or`, `not` in `Filter` and `TraceFilter`. `or: Some(vec![])` matches nothing; `None` is not set. If you add a field to `Filter`, also add it to `sums_answer` and `summary_fact` in `query.rs`, to the reference `matches` in `tests/model.rs`, and to the `.d.ts` and `.pyi`.
- In a span condition of a trace query, only `or` alone can use the saved facts (one per branch). `and` and `not` must hold on ONE span: they are a join. "A span that is not a tool call" is not "no tool call"; the second is `filter.not.anySpan`.
- A range of a trace total always has a lower end (`total_range`): Tantivy reads a range with no end at all as "every document", which would match traces with no duration and documents that are not summaries.
- Every query that `resolve` builds for the traces index must match summaries only. `not` takes from `of_type(DOC_TRACE)`, never from `AllQuery`: that index also has scores, saved-sum rows, session rows and the commit record.
- `root` in a trace query is the span that the summary names, not "a span with no parent". `root_join` needs id strings only for traces that do not have exactly one span with no parent.
- The saved sums answer a filter tree only when every filter in it has `kind` and `model` only, with a time range at most at the top. A saved row has no time, so a time range lower in the tree must read the spans.
- serde reads a struct from a JSON list by position: `"not": []` is the empty filter, so it matches nothing. This holds for every query struct.
- The JSON shape of every query type is in `crates/core/src/query.rs` and `session.rs` (serde attributes). A change there changes Node, the server and Python. `testdata/query-examples.json` is run by `cargo test -p magpie-server`, the Node tests and the Python tests: run all three.
- `Span` and `Score` refuse unknown JSON fields, and the write log stores them as JSON. Renaming or removing a field makes old log records unreadable, and `open` then refuses the store (D25). Add fields with `#[serde(default)]`; never rename one without a migration.
- Term dictionary is FST (Tantivy default). Do not turn on the `quickwit` feature: it switches to sstable, which was 10 to 20x slower on warm text queries (FINDINGS F15, F16).
- A change to the schema or tokenizer changes the file format: bump `SCHEMA_VERSION` in `crates/core/src/span.rs`.
- Writes go: caller -> write log (`wal.rs`) -> queue -> one writer thread -> index. `commit()` waits for that thread. There is no `rollback`.
- The data of `bench/gen.mjs` (dev, small, heavy) has its traces at random times in file order: loading it is an import in random time order, and then every segment covers the whole time range (F28). For anything about time order (retention, time filters, merges) use the scale generator, which makes spans in time order like live traffic. `Store::segments` and `magpie-scale segments` show each segment's time range.
- Both indexes merge with our own rule (`merge.rs`, `CappedMerges`), never Tantivy's `LogMergePolicy`: its merges have no size limit (one `traces/` segment once held 86% of the summaries, F21, D23) and it ignores time. Our rule merges only neighbours in time, so no two segments cover the same time (D35). Lists that stop early (D36) and cheap retention depend on that. Before you change the rule, run `magpie-scale segments` on a 10 M store: "segments that cover one moment" must stay 1.0. Three versions were needed (F29): a merge rule is not done until that report and a back-to-back timed run say so.
- Tantivy gives a merge rule only the segments that no running merge holds. Without the others, the segments on both sides of a running merge look like neighbours. Our rule reads all committed segments (`committed_of`) and treats the missing ones as walls.
- Lists sorted by time (`top_by_time` in `query.rs`) visit segments from the best time on and stop early (D36). They trust the time range in each segment's column header, and they skip a segment whose time column is empty: every span, summary and session row must carry its time field.
- A drop (`Store::drop_before`, D40) is a commit of its own, and its commit record holds only the cutoff. Never put other work in that commit: `repair` finishes a half-done drop from the cutoff alone (`finish_drop`).
- Everything made from spans must be handled in `Writer::drop_inner`, and in the two references: `State::drop_before` in `tests/model.rs` and `Op::Drop` in `stress/src/main.rs`.
- The drop finds its traces as "summaries that start before the cutoff". That holds only while a summary's start is its earliest live span. The cutoff is a whole hour because the saved sums are per hour: if the row size changes, the cutoff rule changes too.
- The retention timer sends the drop through the callers' queue. The writer thread must never hold a sender of its own: the thread ends when the queue closes.
- The merge limit comes from the span sizes in the commit payload (D42), never from the spans written since the open. A store drops only while it is open: the server opens every tenant store once per hour for this.
- A segment that crosses the retention cutoff keeps its dead documents (D41). The cutoff for that rule (`retire_before`) is in memory only.
- A delete (`Store::delete_traces`, `store/delete.rs`, D46) is a commit of its own, and its commit record holds only `delete: true`. Never put other work in that commit: `finish_delete` removes every span whose trace has no summary.
- Everything made from spans must be handled in `Writer::delete_inner`, and in the two references: `State::delete_traces` in `tests/model.rs` and `Op::DeleteTraces` in `stress/src/main.rs`. Validate a delete before it goes into the log: a record that fails on replay stops `open`.
- `purge_deleted` (D47) uses `IndexWriter::merge` on one segment. Tantivy does not check that a segment is already in a merge: the second merge to end fails, which is not fatal. The purge handles it with a second round.
- A finished span segment stays finished until a third of it is dead (`Seg::open`, D56). The traces index (`Cap::Share`) counts live documents only. If you change either: run `magpie-scale delete --user user_0` on a 10 M store and `bench/magpie/run.sh small zstd live`, and read the segment counts.
- `meta.json` on disk is behind Tantivy's list of segments for a moment after each merge (the list changes first, the file is saved after). Code that reads `searchable_segment_metas` and then acts on a segment must wait for the updater thread first (`Writer::settle`), or it sees a segment that is gone (F43). `testing::META_SAVE_PAUSE_MS` makes the gap wide for a test.
- The purge's groups come from `CappedMerges::purge_plan`, which runs the rule's own code. Never write a second ordering. Round 2 is each segment alone: the proof in `Store::purge_deleted` needs that.
- Two neighbours alone do not merge; a pair merges only when a third one waits behind it.
- A test secret with a repeat inside it is not stored as it is by LZ4, so a raw search of the files does not find it. Use fixed letters with no four letters twice, and search for the middle (`unique`, `holding` in `tests/delete.rs`). Never make a secret from the process id: 13.6% of the ids gave a repeat, and the test failed by chance (F41).
- `magpie-stress crash --tag X` replaces the durability in the name of the result file: use `--tag x-disk` and `--tag x-os`.
- Never drop an `IndexWriter` without `wait_merging_threads` if the folder can be opened again in this process: Tantivy frees the lock at once and still runs queued tasks (the end of a merge writes `meta.json` and deletes files). The writer thread waits on `close` and on drop (F24).
- Every new `IndexWriter` must go through `new_index_writer` in `store.rs`. It uses up one operation number to avoid a Tantivy 0.27 bug that brings back deleted documents (FINDINGS F17, bug 6). Do not create an index writer any other way.
- The write log is JSON. `serde_json` needs the `float_roundtrip` feature or numbers change by one bit on recovery. Do not remove it.
- With `commit_interval: None` the store still commits on its own when `max_queued_bytes` are waiting. That count is span text plus 512 bytes per span (`FACT_BYTES`), not the 4 KB per span of the write queue: with 4 KB, bulk loads of 1 KB spans committed five times too often (F21, D22).
- Attribute keys are split at dots (`expand_dots`): OTel's flat `gen_ai.tool.name` and a nested `{"gen_ai": {"tool": {"name": ..}}}` both match the path `gen_ai.tool.name`.
- JSON text in `input`/`output` is fine: a word right after a JSON escape (`\nRefund`) is indexed as written and without the escape letter, at the same position.
- The tokenizer (`tokenizer.rs`, D37) has three kinds of characters: Han and kana (one word each), pair scripts (`is_pair`: Thai, Lao, Khmer, Burmese, Korean syllables; pairs of characters that overlap), and all others (runs of letters, digits and the marks after them). `tests/model.rs` has a copy of the rules; `bench/real/convert.mjs` has a short copy for its needles (Latin words between spaces). Change them together, and bump `SCHEMA_VERSION`.
- A words query is split at white space, and each part is a phrase of its own (D39): `e-mail` is `e` next to `mail`, a run of Thai or Chinese characters is that run. The rule is in `Store::build` (`query.rs`) and in `matches` of `tests/model.rs`: change them together.
- `contains` and `prefix` (`contains.rs`, D48) are Tantivy's `RegexQuery` (one piece) and `RegexPhraseQuery` (several) on patterns made from the tokenizer's words. They walk the term dictionary of every segment: the cost is per segment. Do not add an n-gram field for this without a new decision.
- Several pieces may match at most 16,384 words per segment (`MAX_WORDS`). The error comes from Tantivy while the query runs; `From<TantivyError>` in `lib.rs` maps it to `InvalidQuery` by the start of its message. If the Tantivy version changes, the test `inside_a_word_limit` must still pass.
- The rule of `contains` is in `contains::query` and in `phrase_in` of `tests/model.rs`: change them together.
- A planted bug that the model test catches can be caught by luck. After any change of the generator, plant the bugs again. Each rule needs a kind of its own that is made often (`INSIDE_KINDS`, test `inside_text_kinds`).
- `inputTokens` and `outputTokens` hold their parts (D49). Never add `cacheReadTokens`, `cacheWriteTokens` or `reasoningTokens` to a total.
- The usage columns of a span are written only when the value is above 0 (the time and the costs: when set). A percentile of the three token parts takes "no value" as 0 (`Metric::none_is_zero`); a time or a cost never.
- The cost is settled in `Store::add` before the log record (`Span::settle_cost`, D51). Replay never computes a cost.
- A saved-sum row has 10 sums (`rollup::values`). A new sum goes into `values`, `SPAN_COLS`, `f::RU_MORE` and `Metric::saved`.
- The reference copies of the usage rules: `settle_cost` and `summarize` in `tests/model.rs`, `expect_ref` and `usage` in `stress/src/main.rs`.
- A text query names its fields once, in the loop of `Store::build`. A second place that named `input` and `output` made `contains` on `errorText` search the input (F39).
- In `testdata/query-examples.json`, cases after the `write` case see 5 more spans. Put new cases that do not need them above it.
- In answers, the usage fields are left out when 0 or not set: clients read them with a default.
- An import must write with one indexing thread: with more, every file covers the same time (D53).
- Tantivy keeps every delete in memory while a merge runs. Many `upsert`s of stored spans cost memory; an `upsert` of a span of a trace that is new in this commit asks for no delete (`PendingTrace::new`, D55).
- `.gitignore` has `data/`: a folder named `data` anywhere is not committed (test samples are in `tests/samples/`).
- `magpie-stress crash` overwrites `results/stress-crash-os.json` and `-disk.json`: copy them to a name of your own, then `git checkout` the two files.
- A score on a session has no `trace_id` field. A segment of the traces index can have no trace id column: never `expect` it.
- A new `Score` field goes into `normalized`, `score_to_doc`, `score_from_doc`, the key (if it tells two scores apart), `score_key` in `tests/model.rs`, `Op::Scores` in `stress/src/main.rs`, the `.d.ts`, the `.pyi`.
- `write_scores` normalizes before the log record: a record never holds a NaN.
- Sums of scores (D57, D58): the rule is in `score_agg.rs` and in `State::score_groups` of `tests/model.rs`. Change them together. The trace side is a join at query time: never copy trace fields onto a score.
- The cascade of session scores is in `delete_inner` and in `commit_inner` (drop only). The references are `State::delete_traces`, `State::drop_before`, `Model::empty_sessions`.
- Masking of private data (D77, `crates/core/src/mask.rs`) runs in ONE place: `Store::add` and `Store::write_scores`, before `self.record(..)` makes the log record. Never mask later, and never add a write path that does not go through these two: the log, both indexes, the summaries, the previews and the exports must only ever see masked text. Replay never masks (the records are masked), so a store opens with any policy or none.
- What is masked: `input`, `output`, `error`, string values in `attributes` and `events`, and a score's `label` and `comment`. What is not: ids, `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers, a score's `name`, `source`, `authorId`, `evalId`. A new text field of `Span` or `Score` must be put on one of the two lists: in `Mask::span` or `Mask::score`, in `ids_names_and_labels_are_not_masked` (`tests/mask.rs`), and in the docs (`crates/server/README.md` "Masking", the Node and Python READMEs, `index.d.ts`, the `.pyi`).
- The built-in mask rules have one reference: the table `TABLE` in the tests of `mask.rs` (text in, masked text out; a text that must not change is there with itself). Change a rule and its rows together, and the table of `crates/server/README.md`. A built-in regex has `BEFORE` in front of it and no `\b` at its start: `\b` does not see the `n` of a JSON `\n` as an escape, and a key right after one was then missed.
- A mask check may only refuse matches of a bounded length (the search goes on one character after a refused match). A rule with a check and an unbounded match makes the search quadratic on text made for it.
- All mask rules match on the ORIGINAL text (`Mask::masked`): never run one rule on the output of another. After a change there, plant the bugs of `results/planted-bugs-anu46.jsonl` again.
- The mask counts go up only after `submit` took the write (`Mask::count`): a refused batch counts nothing. They are in memory only and start at 0 at each open (in the server: also when a tenant's store was closed and opened again).
- A test that reads every file of an open store must skip a file that is gone at the read: Tantivy removes temporary files (`.managed.json.*.tmp`) at any time.
- A `\u0040` typed in a tool command arrives as `@` (as with `\u2028`, above): build such a text with `chr(92)` in Python, or write the file with the editor tool, then grep the file for it.
- `magpie_s3::Bucket` has its own tokio runtime: never call it from async code (use `spawn_blocking`).
- MinIO takes a folder in its data dir as a bucket: `mkdir <data>/<bucket>` before start, no request needed.
- A PUT that a killed process had sent can still land in MinIO after the kill. Do not read "what was uploaded" from the bucket right after `kill -9`; read it from the next writer's start.
- A status route must report what the store has loaded, not what was just read from the bucket (the reader said "manifest N" a few ms before its store showed it).
- A local read-only store answers writes with 503 (`store_that_cannot_write_gets_503`). Do not change how `Error::ReadOnly` maps. A read-only server on a bucket answers 405.
- A test must not need a write rate: other agents' disk flushes make writes 5 times slower. Wait for a count of writes.
- Segment delete files (`<segment>.<opstamp>.del`) can repeat across two writers that start from one commit. Never key an object or a cache block by file name alone (D62).
- A store folder filled from outside needs Tantivy's `.managed.json`, or files of merged-away segments stay until the next open.
- A `meta.json` holds the schema (about 24 KB), so each manifest is large for what it does.
- The rules of a trace summary are in `trace::Running` only (D67). `tests/model.rs` has its own copy (`summarize`). Change them together.
- A trace with 256 spans or more (`BIG_TRACE_SPANS`) has a table of span places and a running summary in the writer (`Facts` in `store.rs`). The running summary must always be the summary of exactly the spans in the list. Spans leave it by span id, all spans of one id at once.
- Sums in `Running` are 128 bits. A sum cut at the 64-bit maximum cannot give a span back.
- `testing::BIG_TRACE_SPANS` and `testing::PANIC_IN_WRITER` are per thread: a store takes them from the thread that opens it. The model tests set big traces from 1, 6 or 256 spans by seed; `magpie-stress --big-from N` does it for the crash test.
- The planted bugs of ANU-64 are in `results/planted-bugs-anu64.jsonl`. After a change of `Facts`, `Running` or the model generator, plant them again. `model_big_traces` fails when the generator makes a shape fewer than 12 times.
- A panic of the writer thread marks the store as failed and wakes the callers (D68). Never let a caller wait on something only the writer thread can give without a look at `Shared::failed`.
- The memory reading at the end of a `magpie-stress` run (`footprint_mb`) moved from 53 to 79 MB for the same run. Do not compare runs with it: the peak follows the pace of the run (merges).
- The cache of span facts holds about 450 bytes per span (`cache_memory` test), not 200.
- The doc store settings are not part of the file format (D69). A writer applies `compression` and `docstore_block_bytes` at each open. A merge with no deletes copies whole blocks, so old data keeps its block size.
- The reader's block cache is bounded in bytes (`doc_cache_blocks`, D70). If the default block size changes, read that function.
- The default doc store settings of the span index are zstd 9 and blocks of 1 MB (D74, F50). A read of one stored span unpacks its whole block: a whole trace takes 0.3 to 0.5 ms, a page of 50 search results with previews 2.9 to 6.2 ms (one stored span per row). Lists of traces and sessions read no stored span (D71). Never add a read of a stored span to a list without a count of the blocks it unpacks.
- In `bench/magpie` the variant `zstd` means zstd 3 with 16 KB blocks, not the default: a result file named `magpie-zstd-*` is not a result of the default settings. The default is `zstd9-b1048576`.
- In an AND of two queries Tantivy does not ask the second query for a segment where the first has no document. A count of the work of a query must be made per segment, or the two sides do not compare (F51, `results/pieces-1b-TABLES.md`).
- `INDEXED` on a number field turns fieldnorms on: 1 byte per document per field.
- Zstd for column dictionaries is on already (Tantivy default feature `columnar-zstd-compression`).
- The `heavy` text repeats inside a trace (72% at 1 KB chunks). In `real-swe-smith` a model call holds only the new messages.
- `real-lmcache` is the data set where a model call holds its whole message list as recorded (96% of its text is a repeat); `real-lmcache-new` is the same runs with new messages only. The same spans are in both: results on them are not two independent measurements. The data set selects long runs, so do not read its repeat share as the average trace (F47).
- In the LMCache data the reply text is not a field: it is the assistant message in a later call's input. 2,548 of 24,880 calls have no output, and every root span output is empty. Its dates are made up and its file is not in time order.
- `convert.mjs` writes one or more data sets per run through `sink`/`emit`. After a change there, run the two old modes and compare the md5 of their four files with the ones on disk.
- A result file must never hold text of a real data set (a needle, a sample row, a preview): real chats and real agent runs are in `real-wildchat`, `real-swe-smith` and `real-lmcache`. Write a hash and the counts. Check new result files before the first commit: a commit that was pushed cannot be taken back.
- `magpiedb::internals` (`#[doc(hidden)]`) gives the bench the store's tokenizer and schema (`analyzer`, `WordTokenizer`, `schema()`, `SpanDocs`). It is not an API: nothing outside this repo may use it.
- A merge of segments keeps the order of the values of a number column (Tantivy columnar 0.27, tested in F48). The recipes of the pieces design depend on it.
- `Store::segments()` lists both indexes; `segment_count()` is the span index only.
- `char::is_alphanumeric` is false for 1,163 of the 2,543 combining marks of Unicode 17 (Thai tone marks, the Indic virama). Never use it alone to find the end of a word. `MARKS` in `tokenizer.rs` holds the rest; `UNICODE_DATA=<UnicodeData.txt> cargo test --release -p magpiedb --lib marks_table -- --ignored` checks the table.
- A test word for a script without spaces must come from inside a run of text. A word between two spaces passes with a broken tokenizer (it happened in `query-examples.json`).
- Schema 10 (ANU-72 build step 1, D80 to D82, F56) is the file format of pieces. In every store of the product its 11 fields of pieces (`f::PIECE_COLUMNS`, `PIECE_ENDS`, `R_PIECE`, `PIECE_WORDS` in `span.rs`; the last 11 of the schema) are empty, no text is cut, and `Options::pieces` changes nothing. `Fields` has handles for the eight that build step 2 fills (`p`, `o`, `r`, `r_end`: input, output), none yet for `r_piece` and the words fields.
- Build step 2 (F58, D84 to D88): with the test switch `testing::CUT_TEXTS` a store cuts each `input` and `output` of 256 bytes or more into pieces, every piece the span's own: one value of the text field for each piece, `o_in` / `o_out`, the end bytes (`r_in_end`, `r_out_end`), and the numbers (`p_in`, `r_in`, ...). No pointer: the store is not smaller, it is a little larger. The switch is per thread and a store takes it at `open` (set it before `Store::open`, and set it back before you open a control store). Its start value is the environment variable `MAGPIE_TESTING_CUT_TEXTS=1`, read in that one place. Never use the switch outside a test or a measurement, and never tie it to `Options::pieces`.
- The cut is made on the caller's thread (`prepare_spans`, `Fields::to_doc` with a `Cutter`); the piece numbers come from the writer thread (`Writer::apply`, `Fields::number_pieces`), like the trace number. An `upsert` gives the new version new numbers (the rule "the same numbers again" comes with the pointers, build step 3).
- The cut rules have ONE copy: `crates/core/src/cut.rs` (rules 1, 3, 4 of the design). The bench takes it from `magpiedb::internals` and has only rule 2, the table, R and the seams of its own. The three planted bugs of the cutter have no `PIECES_PLANT` switch any more: `results/anu72-step2/plant.py` plants them in `cut.rs` and also runs `cargo test -p magpie-bench cut_rules`.
- `span::schema()` is the schema of a store, and `internals::store_schema()` gives it to the bench. The bench (`bench/magpie/src/pieces/index.rs`) puts its own fields after it and takes the store's field where it has the same one (`r_in`, `o_in`, `r_piece`, ...); a name twice is a panic in Tantivy (`SchemaBuilder::add_field`). For step 1c the bench changes the options of `w_in` and `w_out` in their place. A work folder of the bench that was built before this (`keep`) must be built again: the field numbers moved.
- The cutter is a hash of the last 32 bytes. A test text made from a few fixed parts has few different runs of 32 bytes, so few places for a cut: 24 KB of 13 parts gave 8 pieces. Put made-up words (`w<number>`) into a text that a test wants cut often (`mixed` in `tests/pieces.rs`, `Gen::cut_text` in `tests/model.rs`).
- A piece is 256 bytes or more, so the first 200 characters of an ASCII text are in its first value: a test of a preview over two values needs characters of 3 bytes and an early cut (`han_with_an_early_cut` in `tests/pieces.rs`).
- A PIECE that ends with a word too long to index has the end mark in the index; the whole text has it only at its own end. A compare of the index of a cut text with the index of the whole text must leave the mark out (`the_index_of_a_cut_text_is_the_index_of_the_whole_text`).
- A test that checks what the cutter wrote must not take the number it expects from the cutter: planted bug 6 of step 2 (an end position one too high) passed `the_columns_say_what_the_document_has` until the test tokenized each stored value alone. `model_cut` cannot see a wrong value of `p_in`, `o_in` or `r_in`: nothing reads these columns before build step 3, so the columns test is what holds them.
- `magpie-bench pieces` takes one more needle (Q12) when the data folder has `truth-extra.json`, and `bench/magpie/run.sh` makes that file. Compare two runs of the bench only on the same data folder: a run before and a run after the first `run.sh` differed in 46 numbers, and the code was not the cause.
- An assert that prints two long texts puts megabytes into the tool output. Show a few bytes around the first difference (`same_reads` in `tests/pieces.rs`).
- In `tests/model.rs` the cut is in seeds of its own (`model_cut`, `Cfg::cut`). With `cut` off the generator must take the same random numbers as before: a change there moves every old case, and then every old planted bug must be planted again.
- `magpie-stress crash` checks its store with a word count (`marker`, one for each span of `span()`). A new long text of the stress tool must not hold that word (`long`), or the model fails at every position and the result looks like lost writes.
- Two analyzers (`tokenizer.rs`). `field_analyzer()` is the one registered under `magpie`, for `error`, `input`, `output`: the words of the plain one at the same positions, each 0 positions long, plus two marks that are words of the index: U+0002 at the position of a last word that is too long to index, and U+0003 (4,096 positions long, `GAP`) for an empty value. `analyzer()` is the plain one: queries (`tokenize` in `query.rs`), the cutter of a later step, the reference copies in `tests/model.rs` and `bench/real/convert.mjs`. For a text with one value the index has the words and positions of the plain one (test `one_value_has_the_positions_of_the_plain_analyzer`), so those copies did not change.
- A value with no word in it (signs only) still moves the next value of its field one position on: Tantivy adds 1 after every value (`index_text`, `POSITION_GAP`), and a value with no token has no end to glue to (test `values_follow_each_other`). A piece of a cut text must never be such a value.
- Never tokenize a query with `Index::tokenizer_for_field`: a query that ends with a word of 256 bytes or more would get the end mark as its last word.
- A word list of `input`, `output` or `error` can hold the end mark. Code that walks the word lists (`contains.rs` counts, `disk.rs`) sees it as a word. No text query can name a mark: a query word comes from the plain analyzer.
- A text that is empty has no value (`Fields::to_doc`). Never `add_text` an empty `input` or `output`: an empty value is a gap of 4,096 positions between two runs of pieces. `has_input` and `has_output` say what the span has.
- Every read of `input` or `output` from a stored document goes through `Fields::text` (all values, one after the other, then the end bytes) or `Fields::text_start` (the first n characters: it copies only the values that hold them). Never `get_first` for these two fields, and never join all values for a preview. `a_cut_text_reads_back_everywhere` (`tests/pieces.rs`) compares every read call with a store that cut nothing; a read of the first value only fails it (planted bugs 17 and 18 of step 2; in step 1 the second one could not be caught).
- A phrase of 4,096 positions or more is refused in `Store::build` (`MAX_PHRASE_POSITIONS`, D82): `phrase`, `contains`, `prefix`, each part between spaces of `words`, also for `errorText`. The limit counts positions (the last minus the first plus 1), not words. `testdata/query-examples.json` has three cases for it.
- `next_piece` (D81) is in the payload of every commit: three calls of `payload(..)` in `store.rs` (the two commits of `commit_inner`, and `finish_spans` for a half-done drop or delete). `open` reads it from the span index (`span_sizes`). It stays 0 in a store that cuts no text; with the test switch on each piece takes a number (`tests/pieces.rs` computes the numbers it expects with the store's cutter, `internals::Cutter`).
- `open` applies the write log again and commits: after a crash, the commit of the replayed writes is on disk when `open` returns.
- `tests/scores.rs` (`old_scores_stay_valid`) has the schema version as text. Change it with `SCHEMA_VERSION`.
- The planted bugs of ANU-72 build steps 1 and 2 are in `results/planted-bugs-anu72-step2.jsonl` (38: the script `results/anu72-step2/plant.py`; the file of step 1 is the record of that step). After a change of `cut.rs`, of `field_analyzer`, of the text code of `Store::build`, of the texts in `to_doc`, of `Fields::text` or `text_start`, of `number_pieces`, of the commit payload, or of `Gen::cut_text` and `Gen::cut_needles` in the model test: plant them again.
- A ratio of two medians of 7 warm runs moves by 5 to 15% from round to round for a query under 1 ms (F56, timed part). Before you call a query "5% slower", run five back-to-back rounds and read the best run of each round too.
- The phrase search of pieces (F57, D83) is in the bench only (`bench/magpie/src/pieces/one.rs`). It needs the stitches (`x_in`, `x_out`), which are not in schema 10.
- Tantivy version is pinned (`=0.27.0`). Check its source in `~/.cargo/registry/src/*/tantivy-0.27.0` before you assume how an API behaves.

## How to work

1. Pick or create the Linear ticket. First call `whoami` on the Linear tool and check the workspace is "Anurag Ojha". Never write to another workspace.
2. Make the change. Add or extend a test that fails without it.
3. Run `cargo test --release -p magpiedb` and `bench/magpie/run.sh dev zstd` (and `... dev zstd live` if writes changed).
4. If behaviour or numbers changed: update `docs/FINDINGS.md` (a new F section, never rewrite old results), `docs/PLAN.md` for decisions, `docs/PRODUCT.md` for status.
5. Commit with a message that says what and why. Push the branch. Merge to `main` by fast-forward when the tests pass. Never force-push. Never commit secrets, `data/`, `target/`, or stores.
6. Update the Linear ticket. When a part of the product changes status (built, published, planned), also change its box in `docs/img/architecture.py`, run it, and put the new pictures and status in the Linear project description (PNG copies: the command is in the script). Anurag reads the project page to know where the product is, so keep its words simple.

## Keep the machine safe

- Check free disk before a big run. The scale harness refuses to start without room and stops itself; keep those guards.
- Delete test stores when done (`bench/*/index`, `bench/scale/work`, `stress/work`, `bench/*/.data`).
- Docker Desktop holds about 8 GB of RAM. It is only needed for the other-engine harnesses. Quit it when not in use.
