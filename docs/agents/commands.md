# Commands that work (checked 2026-11-29)

Every command exactly as it was in the root `AGENTS.md`, grouped by area. S3 tests: `crates/s3/AGENTS.md`. Notes on `bench/magpie/run.sh` and `bench/gen.mjs`: `bench/AGENTS.md`.

## Setup and core tests

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk   # this Mac only: default SDK is newer than the linker
cargo test --release -p magpiedb -- --test-threads=4   # unit + smoke + model test (about 1.5 min; 81 s on 2026-11-29)
cargo test --release -p magpiedb --test model model_cut -- --nocapture   # the model test with stores that make pointers (Options::pieces, ANU-72 change 3b-2): prints the long texts and shapes it made, the counts of the pointer writer and what the invariant checks saw; fails under a floor
cargo test --release -p magpiedb --test trace_memory   # the bytes that get_trace allocates with pieces on against off, on seven traces (D611); TRACE_SPANS=100000 and `-- --nocapture` print the table of F159
cargo test --release -p magpiedb --test write_memory -- --include-ignored --test-threads=1 --nocapture   # the memory of the write path (ANU-77, F178): error text counts for the commit, the open after a hard stop does not grow with the log (its child lets no merge start and asserts that none did, F180); the ignored test (64 MiB as input and as error, about a minute) compares the memory of the two
results/anu77-write-memory/run.sh before|after   # the same tests, their children's counted peaks and phys_footprint into results/anu77-write-memory/<label>-*.txt (also with MallocLargeCache=0)
results/anu77-open-merges/run.sh <label> <n>   # Linux: the open test of write_memory n times under taskset on 4, 2 and 1 CPUs, its peaks, merge starts and commits into results/anu77-open-merges/<label>-cpu<k>.txt (F180; the labels and their diffs are at the top of the script)
cargo test --release -p magpiedb --test pointers -- --test-threads=4   # the pointer writer against a control store with pieces off (design 12.2): I1 to I3 after every commit, every read, every search kind
cargo test --release -p magpiedb --test load_memory -- --include-ignored --nocapture   # the memory of a bulk load (D608), after a change of a load. A plain `cargo test` leaves it out: it takes minutes of 4 CPUs, over 1.2 GB of memory and several GB of stores. CI runs it in the job `core_load_memory`. LOAD_MEMORY_PART=2/3 runs a third of it
cargo test --release -p magpiedb --features pieces-off-default -- --test-threads=4   # the suite in the other mode: a build with this test feature has `Options::default().pieces` false, so no store of a test makes pointers unless the test says so (for a package: `--features magpiedb/pieces-off-default`). NEVER in a release. Pieces are on by default since D710; before, the feature was `pieces-default` and did the opposite. (The test switch `MAGPIE_TESTING_CUT_TEXTS` and the variable `MAGPIE_TESTING_SCAN_SEARCH` are gone since change 3b-2: the option cuts; the scan switch is set by a test only)
.github/release-check.sh --manifests <built .node, .so, .dylib or .whl> ...   # refuses a library built with the test feature; `--self-test` proves it with two release builds of the Node binding
cargo test --release -p magpiedb --lib packed:: -- --test-threads=4   # the packed index files (schema 14, D-s2-1): every range of files of 0 to 7 blocks, every damage refused, the cache budget
cargo test --release -p magpiedb --test packed -- --test-threads=4   # every .idx/.pos of a store read by an independent reader of the layout; answers through every open; damage; schema 12 refused; replay; a merge of a tool
python3 results/stage2/plant.py <scratch worktree of the branch> <out.jsonl>   # the planted bugs of stage 2, one at a time, each with a rebuild (its own target folder in the scratch worktree)
python3 results/stage2/bytes.py <label>=<store folder> ... > out.json   # file lengths per index and kind; for packed files also the logical length and the raw/zstd blocks (bytes and counts only)
MAGPIE_FIXTURES_OUT=/tmp/stores cargo test --release -p magpiedb --test fixtures make_the_fixtures -- --ignored --exact   # the release fixtures (D255) into a NEW folder; then replace testdata/stores with it. A RELEASE STEP: at the release tag, make them, commit them, never change them after; before release 1 only when SCHEMA_VERSION changes, with a decision in docs/PLAN.md
cargo test --release -p magpiedb --test release_0_1_0   # a store of the published 0.1.0, killed in a write, opens here with the 361 answers that 0.1.0 gave (D567). Keep `testdata/stores/v0.1.0-*` when the fixtures above are made again
.github/package-check.sh   # the published crate refuses its test features (D340): makes the package as `cargo publish` would, builds a program against it with no feature (must run, no test switch) and with each test feature (must stop at the `compile_error!` of src/lib.rs). The test features work in the repository only (`crates/core/build.rs`, which is not in the package); every command here is the same. Builds in target/package-check (PACKAGE_CHECK_TARGET=<folder> for another)
.github/lint.sh   # the CI job `lint`: no compiler warning, and no clippy finding that can be a bug (the groups `correctness` and `suspicious`). `cargo fmt` does nothing here (rustfmt.toml): the code is laid out by hand
crates/tantivy/upstream.sh test   # the tests of Tantivy on our copy (debug: two of them look for a debug check), the fail points, and our own tests of the changes
crates/tantivy/upstream.sh diff   # every line of ours against tantivy 0.27.0 of crates.io
cargo test --release -p magpiedb --test repeats   # texts that start with an earlier text: the same index bytes as without, with the tokenizer of the store (ANU-140)
python3 results/anu140-less-work/plant/plant.py <a COPY of the repository>   # the planted bugs of ANU-140: each must say "found": true
```

## The whole suite, on GitHub

The laptop runs the tests of your change. The whole suite of `magpiedb` takes 24 min there in the middle of 92 kept logs of December 2026, and up to 92 min next to other jobs (`results/compute-2026-12-27/laptop-suites/`).

```sh
gh workflow run ci.yml --ref <pushed branch> -f only=linux   # every Linux job (about 11 min); a pull request starts the same jobs by itself
gh workflow run ci.yml --ref <pushed branch> -f only=core   # the tests of magpiedb on Linux, with `Options::pieces` on and off, and nothing else
gh workflow run ci.yml --ref <pushed branch> -f only=macos   # the macOS jobs alone: before the merge of every change of `crates/core` or `crates/tantivy`, on the commit that you merge
```

## Server

```sh
cargo test --release -p magpie-server                     # GenAI mapping, OTLP HTTP/gRPC, query API
cargo build --release -p magpie-server && (cd crates/server/e2e && npm ci && npm test)   # real OTel JS SDK -> server (tenants, API keys, TLS) -> HTTP API; needs the openssl command and Node 24
target/release/magpie-server keygen --tenant acme --rights read,write --keys-file keys.jsonl   # a new API key: its line into the file, the key once on stdout
target/release/magpie-server import --dir <new store> --format magpie|otlp|langsmith [--memory-mb N] <files or ->   # old traces from files, in time order
```

## Packages

```sh
(cd bindings/node && npm ci && npm run build && npm test)   # Node package (checked 2026-11-29)
node bench/node/run.mjs dev                         # the 8 checks through the Node package; exits 1 on a wrong answer
(cd bindings/python && uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" && .venv/bin/maturin develop --release --uv && .venv/bin/python -m unittest discover -s tests)   # Python package (checked 2026-11-29)
bindings/python/.venv/bin/python bench/python/run.py dev   # the 8 checks through the Python package; exits 1 on a wrong answer
(cd bindings/python && .venv/bin/maturin build --release -o dist && .venv/bin/maturin sdist -o dist)   # wheel magpiedb-*.whl and source package (checked 2026-11-29)
jq -c '.spans[], .scores[]' testdata/query-examples.json > testdata/sample.jsonl   # after a change of the spans or scores of query-examples.json: the sample that the docs load (docs-site/queries/overview.mdx)
```

## The web viewer (web/viewer, D-ui-1)

```sh
pnpm --dir web/viewer install                       # once (pnpm 10): its own package and lockfile (web/viewer/pnpm-lock.yaml); the root package.json is the benchmark's and is not installed
PATH=$HOME/.nvm/versions/node/v24.11.0/bin:$PATH pnpm --dir web/viewer build   # with Node 24 (CI's; package.json engines): the .gz copies come from Node's own zlib, whose bytes change between Node versions (25 gave other bytes)
pnpm --dir web/viewer build                         # THE command after any change in web/viewer/: types, Vite build into crates/server/viewer/, and the stamp crates/server/viewer.stamp. Commit all three; `cargo test -p magpie-server` fails on an old build (tests/ui.rs, D-ui-2)
pnpm --dir web/viewer test                          # Vitest: text only (the whole app against HTML values), the search syntax, the marks, the tree, the timeline, the formats
pnpm --dir web/viewer typecheck                     # tsc (TypeScript 7)
pnpm --dir web/viewer check                         # exit 1 when the stamp does not match the sources and the build
pnpm --dir web/viewer dev                           # Vite on :5173, the API of a server on 127.0.0.1:4318 (vite.config.ts)
cargo build --release -p magpie-server && node bench/gen.mjs dev && (cd crates/server/e2e && npm ci && npx playwright install chromium firefox webkit && node viewer.mjs [--browsers chromium,firefox,webkit] [--shots <dir>])   # the viewer in Chromium, Firefox and WebKit on the demo data, light, dark and --auth keys, and every compressed copy; --shots writes the screenshots (Chromium). On macOS 26 Playwright's WebKit gets DOM clicks: its mouse input is broken there (viewer.mjs `click`)
```

## Release (docs/RELEASE.md; never publish: only Anurag does)

```sh
cargo publish --dry-run -p magpiedb-tantivy -p magpiedb   # the two crates as crates.io gets them, our copy of Tantivy first: builds from the packages, stops before the upload
node bindings/node/scripts/pack.mjs <folder with the 4 built .node files and binding.js> <out>   # the 5 npm tarballs; exit 1 when a binary is missing or has a test feature
(cd <new folder> && npm init -y && npm install <out>/magpiedb-0.1.0.tgz <out>/magpiedb-<platform>-0.1.0.tgz && node <repo>/bindings/node/scripts/smoke.mjs)   # a packed or published package, installed as a user does
(cd bindings/python && maturin sdist -o <out> && maturin build --release -o <out>) && twine check --strict <out>/*   # the PyPI files (maturin and twine in a temp venv)
<new venv>/bin/python -I bindings/python/scripts/smoke.py   # an installed wheel, sdist or PyPI package: open, write, search; exit 1 on a wrong answer
node bindings/node/scripts/publish.mjs <folder with the 5 tarballs> [--dry-run]   # ONLY Anurag, at a release: platform packages first, stop at the first failure, main package only when the registry has all four (tests: bindings/node/test/publish.test.mjs, a stub npm)
.github/release-ref.sh --self-test   # python-release uploads only from refs/tags/v<version of the package>: the cases
.github/server-release.sh --self-test   # the publish gate of server-release (archives, SHA256SUMS, tag, CPU, glibc 2.17, macOS 11.0, strip, test feature): the cases
.github/server-release.sh build macos-arm64 | tail -1   # the release binary of one platform (linux-*: cargo zigbuild, glibc 2.17; zig and cargo-zigbuild on the PATH)
.github/server-release.sh pack macos-arm64 <binary> <out> && .github/server-release.sh test <out>/magpie-server-0.1.0-macos-arm64.tar.gz   # the archive, then unpack it in a new folder and run it (start, write, find, viewer, stop, restart)
docker build --build-arg BINARY=release -t magpie-server:test . && .github/server-release.sh image-test magpie-server:test   # the image from dist/docker/linux-<arch>/magpie-server; or plain `docker build` from the sources
```

## Bench data

```sh
node bench/gen.mjs dev|small|heavy                  # 3 MB | 1.1 GB | 4.8 GB
scripts/demo.sh [--data small | --real wildchat] [--no-open] [--port 4318]   # a demo: build, import, start, open the viewer; Ctrl-C deletes the store
scripts/send-trace.sh [--url http://127.0.0.1:4318] [--count N] [--fail]    # made-up agent runs over OTLP/HTTP; exit 1 when a run is not accepted
node bench/extra.mjs dev|small|heavy                # extra.ndjson + truth-extra.json for Q12..Q23 (run.sh makes them if missing); base files never change (D28)
node bench/extra-verify.mjs dev|small|heavy         # brute-force check of truth-extra.json; exit 1 on a difference
node bench/real/convert.mjs swe-smith|wildchat <parquet files>   # 1.2 GB | 0.9 GB; download steps in bench/real/README.md
node bench/real/convert.mjs lmcache data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet   # 2.53 GB + 0.18 GB; give the files in order; download steps and sha256 in bench/real/README.md
node --max-old-space-size=8192 bench/real/check-lmcache.mjs data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet   # both data sets against the raw rows; exit 1 on a difference
```

## Bench runs

```sh
bench/magpie/run.sh <dev|small|heavy> <lz4|zstd|zstd-cluster|zstd-t4> [live]
bench/magpie/run.sh <profile> zstd<level>-b<block bytes>   # a load with given doc store settings. zstd9-b1048576 is the default of the core (D74); the variant `zstd` is zstd 3 with 16 KB blocks, the default until F50
bench/magpie/run.sh <profile> zstd<level>-b<block bytes>-one   # the same, then after each load (ingest, live, extra) both indexes are merged into one segment, as F71's `disk::merge_one` (D212, F72): its time is `one_segment.merge_seconds`, not in `ingest_seconds`; a timing option, not a rule of the store
PIECES=1 RESULTS=<abs dir> bench/magpie/run.sh <profile> zstd9-b1048576 [live]   # a load with Options::pieces: store and result file get "-pieces" in the name, the result says `"pieces": true` and has the counts of the writer (`writer_counts`); the answers must still pass. CUT=1 is gone and refused
node bench/report.mjs   # the old laptop tables of results/*.json, to paste below the header of results/TABLES-old-laptop.md; never write it to results/TABLES.md (the fair race on AWS, F105)
node bench/fair-summary.mjs results m7gd.4xlarge-2026-12-05   # the tables of the AWS race (results/TABLES.md, SUMMARY.md of that folder)
bench/run-fair.sh <dev|small|heavy> [all|nodocker|docker]   # the fair re-run of every engine (ANU-70), one at a time, AC power checked; results in results/fair/; exit 1 on a wrong answer; see bench/FAIR-RUN.md
# the old runners run-all.sh, run-round2.sh, run-round3.sh: removed, last in 52c9417 (moved from bench/AGENTS.md)
RESULTS=$PWD/results/fair node bench/report.mjs <profile>   # the table of the fair re-run
```

## Masking

```sh
MASK=bench/magpie/mask-10-rules.json bench/magpie/run.sh <profile> <variant> [live]   # the same run with a mask policy in the loads (ANU-46): store and result file get "-mask" in the name, the result holds the counts per rule; the answers must still pass
MASK=bench/magpie/mask-10-rules.json RESULTS=<abs dir> bench/magpie/run.sh <profile> zstd9-b1048576 [live]   # a load with a mask policy (ANU-46); read `mask` in the result file before you compare
printf 'mail bob@example.com\n' | target/release/magpie-server mask-test --mask <policy.json>   # try a mask policy: masked text on stdout, counts on stderr, nothing stored
python3 scripts/why-example.py target/release/magpie-server   # "why?" (ANU-135) on 600 made-up runs: checks the first fact, the 400 and the MCP tool, prints the answer
cargo run --release -p magpie-bench --example touch_stored -- append|live|again   # what a commit on stored traces costs, by its parts (F187; quiet machine)
cargo run --release -p magpie-bench --example why -- --store <dir> --groups <tsv: trace id, tab, A or B> --check --no-text   # "why?" on a store; --check: a slow reader counts each fact again; --shuffles N: random groups; --times N: the clock (quiet machine)
```

## Scale

```sh
cargo run --release -p magpie-scale -- run --spans N --span-bytes B   # see bench/scale/README.md for disk needs
cargo run --release -p magpie-scale -- pages --name N --out F          # on a store kept with --keep: trace pages 1, 10, 100, 1,000 from their cursors
cargo run --release -p magpie-scale -- segments --name N --out F       # on a kept store (or --store DIR): how well the segments follow time (counts, no times)
cargo run --release -p magpie-scale -- scores --name N --scores 20000 --out F   # on a kept store: writes scores and checks 6 sums of scores (CHANGES the store)
cargo run --release -p magpie-scale -- touch --name N --every 100 [--rebuild] --out F   # on a COPY of a kept store: the oldest span of one trace in 100 by a plain upsert, or with its trace hour rebuilt (the test hook), then the segments report (ANU-72 change 3a-2; counts, no times; CHANGES the store)
cargo run --release -p magpie-scale -- retention --name N --keep-share 0.5 --out F   # on a kept store: drops its older half ([--steps K] [--rewrite-dead]); CHANGES the store
cargo run --release -p magpie-scale -- run --spans N --span-bytes B --zstd-level 3 --block-bytes 16384   # a scale run with other doc store settings (here: the old default; the scale results before F50 have it)
```

## Import

```sh
bench/import/run.sh <dev|small|heavy> [MB]            # proof of the import (F40): counts, bytes and memory, no times; RESULTS=<absolute dir> for runs that are not results
```

## Stress

```sh
cargo run --release -p magpie-stress -- <crash|concurrent|updates|latency|memory|bigspan|bigtrace|export|soak|ingest-max|profile>
#   crash takes --durability none|os|disk and --n <kills>
cargo run --release -p magpie-stress -- bigtrace-work --tag NAME   # counts of the writer's work per batch of one big trace -> results/bigtrace-work-NAME.json (no times)
cargo run --release -p magpie-stress -- crash --durability disk --n 20 --big-from 2 --tag x-big-disk   # the crash test with every trace taken as a big one
cargo run --release -p magpie-stress -- crash --pieces --durability disk --n 20 --tag NAME   # the crash test with Options::pieces and long texts with repeats (the children get --pieces); the result says how many texts were cut. `--cut` is gone and refused
cargo run --release -p magpie-stress -- crash --rebuild 7 --pieces --durability disk --n 20 --tag NAME   # the crash test with forced rebuilds (1: every span marks its hour; another number: a seed) and kill points inside a rebuild (ANU-72 change 3a-2)
cargo run --release -p magpie-stress -- crash --sink --durability disk --n 20 --work-dir /tmp/NAME --out results/NAME.json   # the crash test with a log sink (ANU-122): odd kills replace the store's log by the sink's copy (strict_log), even kills reopen the normal way with the same copy; after each kill a restore from the first backup and the copy must equal the store; os or disk only
cargo run --release -p magpie-stress -- upgrade-crash --durability disk --n 20 --work-dir /tmp/NEW --out /tmp/NAME.json   # the crash test with a rebuild of the whole store in place after each kill (ANU-118 gate R; also --pieces): the rebuild is killed at a random time or ends; the result counts both (`rebuilds_of_the_whole_store`)
cargo test --release -p magpiedb --test upgrade -- --test-threads=4   # the rebuild in place, finalize, undo (ANU-118 gate R); again with MAGPIE_TESTING_GEN_LAYOUT=1 and =2
python3 results/anu118/plant.py R <a scratch worktree of the branch> <out.jsonl>   # the planted bugs of ANU-118 (L, R, N or C; ONLY=3,5; CHECK=1: only a look that the code of every bug is in its file once)
# Upgrade in place, gate N (ANU-118): the normal build is format 15 and upgrades a store of format 14 by a relink. The test format 16 is the test feature `test-next-format` (a rebuild), ALWAYS in its own target folder.
cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test fixtures --test fixtures_more --test upgrade -- --test-threads=4   # every fixture of format 14 upgraded to 16 by a rebuild (Auto, the call, undo, finalize), the door with Never
cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format -- --test-threads=4   # the whole core suite with format 16
# The tight pack, gate 3 (ANU-157): packs are in every build since the format step, so a pack test needs no feature (crates/core/docs/agent-pack-docs.md).
cargo test --release -p magpiedb --test pack_docs -- --test-threads=4 --nocapture   # every reader of a packed span against a control store; PACK_DOCS_SEEDS=24..400 for more seeds
results/pack-gate3/bytes.sh <a scratch folder>   # packs off: the same input written by origin/main and by this tree, the files compared
python3 results/pack-gate3/plant.py <a scratch folder>   # the planted bugs of gate 3, in a worktree of HEAD (CHECK=1: only a look that every bug has its one place)
# The tight pack, gate 5 (ANU-157): the job and the publish (crates/core/docs/agent-pack-job.md).
cargo test --release -p magpiedb --test pack_job --test pack_job_check --test pack_job_stops --test pack_job_race --test pack_job_edges --test pack_job_memory -- --test-threads=4 --nocapture   # the table of 6.2, the touched rule, the check, a stop at each step, the races with the thread; PACK_RACE_SEEDS=12..100 for more seeds
cargo test --release -p magpiedb --test model model_packs -- --nocapture   # the model test with pack jobs between its commits
cargo test --release -p magpiedb --lib a_ready_segment   # the guard of the old delete (5.4), in bulk.rs
python3 results/pack-gate5/plant.py <a scratch folder>   # the planted bugs of gate 5, in a worktree of HEAD (CHECK=1: only a look that every bug has its one place)
# The tight pack, gate 8 (ANU-157): packs made again, the purge, a drop of whole packs (crates/core/docs/agent-pack-purge.md).
cargo test --release -p magpiedb --test pack_purge --test pack_purge_stops --test pack_purge_race -- --test-threads=4 --nocapture   # the planted text in no file after a purge (every part of every file is unpacked), a drop, the rule of a third, an older tokenizer, a stop at each of 17 steps, the races with the thread; PACK_RACE_SEEDS=12..100 for more seeds
cargo test --release -p magpiedb --test pack_again -- --nocapture   # one pack file made again with no store; MAGPIE_PACK_AGAIN_SEEDS=2000 for more seeds
python3 results/pack-gate8/plant.py <a scratch folder>   # the planted bugs of gate 8, in a worktree of HEAD (CHECK=1: only a look that every bug has its one place)
MAGPIE_MODEL_KEEP=/tmp/NEW cargo test --release -p magpiedb --test model model_two_builds -- --nocapture   # the model test of two builds, step 1: the normal build (format 15) keeps 48 stores (24 cases, each as a kill leaves it and closed)
MAGPIE_MODEL_OLD=/tmp/NEW cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test model model_two_builds -- --nocapture   # step 2: the build of format 16 upgrades each store in place and checks it against the reference of its own run of the same case
cargo build --release -p magpie-stress && cp target/release/magpie-stress /tmp/stress-old   # the stress tool of the normal build (format 15), for --old-bin
cargo run --release -p magpie-stress --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format -- upgrade-crash --old-bin /tmp/stress-old --durability os --n 20 --work-dir /tmp/NEW --out /tmp/NAME.json   # the crash test of two builds: the old binary writes and is killed, this one upgrades (killed at a random time), checks, and takes the upgrade back; also --pieces, --durability disk
# Upgrade in place, gate C (ANU-118): the command and the server through the real binary. Both builds run every test: the normal build upgrades a fixture of format 14 by a relink, the build with the test format by a rebuild.
cargo test --release -p magpie-server --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format --test upgrade -- --test-threads=2   # `magpie-server upgrade`, `--upgrade auto`, tenants, a kill at each step, by a rebuild to format 16 (the fixtures of format 14 are the old stores)
cargo test --release -p magpie-server --test upgrade -- --test-threads=2   # the normal build: the same tests, with the relink from format 14 to 15
MAGPIE_OLD_SERVER=<magpie-server of 0.4.0> scripts/upgrade-from-release.sh target/release/magpie-server   # the released 0.4.0 makes the store; the new build upgrades it, with a kill after each step
cargo build --release -p magpie-server --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format && scripts/upgrade-from-release.sh target/test-feature-test-next-format/release/magpie-server   # the same with the test format: a rebuild. Without MAGPIE_OLD_SERVER the script downloads the PUBLISHED magpie-server 0.4.0 with gh and checks its SHA-256
python3 results/anu118/plant.py C <a scratch worktree of the branch> <out.jsonl>   # the planted bugs of gate C
MAGPIE_OLD_BIN=<magpie-server of 0.4.0> MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3 -- upgrade   # gate S: a store in a bucket; the old side is a released server of format 14 (0.4.0; any release from 0.2.1 on: `gh release download v0.4.0 -R magpiedb/magpie`, check its SHA-256), the new side the normal build (format 15, a relink). S3_UPGRADE_KILLS=300: the long kill run
MAGPIE_OLD_BIN=<magpie-server of 0.4.0> MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format --test s3 -- upgrade   # the same with the test format as the new side (16, a rebuild)
MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --features test-pack-thread --test s3 -- pack_   # gate 9b of the tight pack: a store with packs in a bucket. The server reads MAGPIE_TEST_PACK_EVERY only with its feature `test-pack-thread`
cargo test --release -p magpie-s3 --lib packs_tests   # its pack tests with a bucket in memory: no MinIO. They run in every build
MINIO_BIN=<minio> python3 results/anu118-finish/plant.py <out.jsonl>   # the planted bugs of the last 12 points and of gate S, on Linux, in a scratch worktree (ONLY=3,5; CHECK=1)
results/anu118-finish/scripts/final.sh   # gate M: the measured upgrades, on the machine of bench/ec2/fair.sh (results/anu118-finish/README.md)
# The five more fixtures of format 14 are made by the code of the tag v0.1.0 (never by a later build): a worktree at the tag,
# `crates/core/tests/more_maker/` copied into it, and a file `crates/core/tests/make_more.rs` with `mod folder; mod more_maker;`, a test
# `more_child` that calls `more_maker::child()` and an ignored test `make_more_fixtures` that calls `more_maker::make(<MAGPIE_FIXTURES_OUT>)`:
MAGPIE_FIXTURES_OUT=/tmp/NEW cargo test --release -p magpiedb --test make_more -- --ignored --exact make_more_fixtures   # in that worktree, with its own target folder; then the folders go to testdata/stores/ and their hashes to SHA256SUMS
cargo run --release -p magpie-stress -- bigtrace-work --tag NAME --rebuild   # one rebuild of one hour of 10,000 and 100,000 spans, counted -> results/bigtrace-work-NAME.json
cargo test --release -p magpiedb --test rebuild   # the rebuild of a trace hour against a control store (ANU-72 change 3a-2); `-- --ignored` runs the one test that waits for ANU-82 (it fails today)
python3 results/disk-full/plant.py <a scratch worktree of the branch> <out.jsonl>   # the planted bugs of the full disk (F98; ONLY=3,5; CHECK=1: no build and no run, only a look that the code of every bug is still in its file once; it takes a slot of ~/magpie-work-notes/slot.sh for each of its cargo steps, so do NOT start it through the wrapper): `tests/disk_space.rs` and the unit tests of space.rs and merge.rs, and `crates/server/tests/disk_full.rs` (macOS: they make APFS disk images with hdiutil); 3 to 8 minutes for each bug
results/disk-full/fail-first.sh <a scratch worktree of the branch, clean> <out file>   # F98: the three server tests with no new flag on the code before the fix (22e20b3)
cargo test --release -p magpiedb --test disk_space -- --test-threads=2 --nocapture a_finished_merge_must_give_back_its_room scores_must_count_their_text_and_pending_commit the_reopen_reserve_must_keep_the_default_cap the_room_of_a_write_is_never_less_than_its_record   # F98, the review of 99dd8a2: in a scratch worktree at 99dd8a2 with the test file of the branch, all four fail (results/disk-full/before-the-review-fixes.txt)
python3 results/disk-full/probe.py target/release/magpie-server [flags]   # not a test: the server binary on a 40 MB disk image that fills (the steps of the user review); it ends its server and detaches its image
python3 results/d322/plant.py <a scratch worktree of the branch> <out.jsonl>   # the planted bugs of D322 (a delete whose query is refused; ONLY=3,5): the tests of tests/refused_delete.rs, the case model_refused_deletes, tests/compat.rs, and for one bug the crash test; about 8 minutes for each bug; never in the checkout you work in
results/d322/fail-first.sh <a scratch worktree of the branch, clean> <out dir>   # D322: the tests of the real word limit on the engine of main at 40d2831 (5 of 7 fail there), and the store that main leaves after the bug, opened by this build
python3 results/anu72-step3/plant-3a2.py <a copy of the repo> <out.json>   # the planted bugs of change 3a-2 (ONLY=3,14; RUNS=model_rebuild); about 3 minutes for each bug; never in the checkout you work in
python3 results/anu128/plant.py [bug names]   # the planted bugs of H7 (LogSink::ready_at, ANU-128): each changes crates/core/src/sink.rs, builds and runs the H7 tests of tests/log_sink.rs, and puts the file back (also on an error); outputs in results/anu128/planted/; about 1 minute for each bug. It edits the checkout it runs in: run it in a scratch worktree, or with nothing else building there
python3 results/anu72-step3/plant-3b1.py <a copy of the repo> <out.json>   # the planted bugs of change 3b-1 (reads through owners, the scan over pointers; ONLY=3,5); one to three minutes for each bug (runs: tests/owners.rs, the filtered export, the page of 50 rows); never in the checkout you work in
OWNERS_OUT=$PWD/results/anu72-step3/owners-3b1-counts.json cargo test --release -p magpiedb --lib owners::tests::counts_of_the_shape_of_real_lmcache -- --ignored --nocapture   # change 3b-1: stored documents read, column visits, owner reads and blocks unpacked of get_span and the page of 50, on a store laid out by hand in the shape of real-lmcache and its control (counts, a few seconds)
```

## Store inspection

```sh
CONTAINS_STORE=<store> CONTAINS_NEEDLES=a,b cargo test --release -p magpiedb --lib contains::tests::counts -- --ignored --nocapture   # what a `contains` search reads: words that match, span list bytes (CONTAINS_TEXTS="a b|c d" for texts of several pieces; CONTAINS_TIMES=1 adds times)
CACHE_LAYOUT=facts cargo test --release -p magpiedb --lib cache_memory -- --ignored --nocapture       # memory of the cache for one trace of 100,000 spans (list: the old layout)
DISK_STORE=<store> [DISK_DATA=<spans.ndjson>] [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::parts -- --ignored --nocapture   # bytes of a store by kind of file, index and field
DISK_STORE=<store> DISK_TRIES=8:1000000,3:16384 [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::recompress -- --ignored --nocapture   # the stored spans at other levels and block sizes, and what a read unpacks
DISK_STORE=<store> DISK_WORK=<new folder> cargo test --release -p magpiedb --lib disk::reindex -- --ignored --nocapture   # what word positions cost
DISK_STORE=<store> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::page -- --ignored --nocapture   # what a page of 50 rows with previews reads: stored spans, summaries, MB to unpack
target/release/magpie-bench repeats <spans.ndjson> <out.json> [full-history]   # how much of the text is a repeat (messages, lines, chunks)
```

## Pieces (ANU-72)

```sh
bench/magpie/pieces.sh <data set> [full-history]     # ANU-72: a throw-away index with pieces: real bytes, checked answers, counted search work -> results/pieces-real-*.json (no times)
node bench/magpie/pieces-table.mjs > results/pieces-real-TABLES.md   # the table of those files
node bench/magpie/pieces-scrub.mjs results/pieces-real-real-*.json results/pieces-variant-real-*.json   # ALWAYS before a commit: the needles of a real data set are real text; this writes them as a hash
target/release/magpie-bench pieces <spans.ndjson> <work dir> <out.json> keep no-count && target/release/magpie-bench pieces-time <work dir> <out.json> [join=piece|scan]   # ANU-72: timed searches with pieces against today (quiet machine, AC power); the work dir holds real text: delete it
node bench/magpie/pieces-time-table.mjs > results/pieces-time-TABLES.md   # the table of those files (`... pieces-time-table.mjs 1c > results/pieces-time-1c-TABLES.md` for step 1c)
DATA=<abs data dir> bench/magpie/pieces1c.sh <data set> [full-history]   # ANU-72 step 1c: bytes, counted steps, checked answers for W and R (no times) -> results/pieces-1c-*.json; table: node bench/magpie/pieces-table1c.mjs
RUNS=all bench/magpie/pieces1c-time.sh <data set> [full-history]   # its timed run (quiet machine, AC power): the search of step 1b, W, W with the filter
DATA=<abs data dir> bench/magpie/pieces1d.sh <data set> [full-history]   # ANU-72 step 1d (new pieces stay in their span, repeats are pointers): bytes, texts read back, counted steps -> results/pieces-1d-*.json; table: node bench/magpie/pieces-table1d.mjs
bench/magpie/pieces1d-time.sh <data set> [full-history]   # its timed run -> results/pieces-time-1d-*.json; table: node bench/magpie/pieces-time-table.mjs 1d
DATA=<abs data dir> bench/magpie/pieces1e.sh <data set> [full-history]   # ANU-72 step 1e (step 1d with stitches at the seams, the phrase search in one pass): bytes, checked answers, counted work -> results/pieces-1e-*.json; STITCH=<positions>; table: node bench/magpie/pieces-table1e.mjs
DATA=<abs data dir> results/pieces-time-1e-run.sh   # its timed run on all seven data sets (30 min; quiet machine, AC power) -> results/pieces-time-1e-*.json and -TABLES.md; one data set: bench/magpie/pieces1e-time.sh <data set>
python3 results/anu72-step2/plant.py "$PWD" /tmp/planted.json   # ANU-72 build steps 1 and 2: plants 38 bugs one at a time (25 of step 2, 13 of step 1 again), runs the tests, puts each file back (ONLY=8,15 for some of them); 62 min on 2026-12-01. Nothing else may build in the checkout while it runs. The script of step 1 (results/anu72-step1/plant.py) does not fit the code any more
python3 results/anu72-step3/plant.py "$PWD" /tmp/planted3.json   # ANU-72 build step 3, gates 1 and 2: plants 25 bugs one at a time, runs the unit tests, tests/pieces.rs and model_cut for each, puts each file back (ONLY=4,13 for some). Nothing else may build in the checkout while it runs
python3 results/anu72-step3/plant-3a1.py "$PWD" /tmp/planted3a1.json   # ANU-72 build step 3, change 3a-1 (references, the mark, the spool): plants 67 bugs one at a time (numbered to 68: 60 is gone with its code) (one bug can be several edits; 29 to 38 are of the first review, 39 to 50 of the second, 51 to 61 of the third, which run tests/depth.rs; 61 runs two test files of the server; 62 to 68 of the fourth, where 66 runs tests/depth.rs in a debug build), runs the unit tests of wal.rs and json.rs, tests/references.rs, model_small and model_json for each (the tests of the server for a bug in the server), puts each file back (ONLY=3,14 for some). Nothing else may build in the checkout while it runs
cargo test --release -p magpiedb --features serde_json/arbitrary_precision --test build_check -- --nocapture   # a build that reads JSON in another way: no store may open (D105). Every other test of the crate fails in that build: this file only
results/anu72-step3/timed-3a1.sh <checkout of the branch> <checkout of main at 4adb084>   # the timed run of change 3a-1 (the loads of small and heavy with the cut switch off and on, the import with the spool): a quiet machine on AC power only, about 2.5 hours; read its head first
python3 results/anu80/plant.py "$PWD" /tmp/planted-anu80.jsonl   # ANU-80 (the bytes of a record of the write log in blocks of at most 1 MiB): plants 16 bugs one at a time and runs the unit tests of wal.rs, tests/record_memory.rs, tests/references.rs and two seeds of the model test with small blocks (a build with the test feature `test-record-blocks`); nothing else may build in the checkout; about 1.5 minutes for each bug
MAGPIE_TESTING_RECORD_BLOCK=64 cargo test --release -p magpiedb --features test-record-blocks -- --test-threads=4   # the whole core suite with the bytes of every log record in blocks of 64 bytes (ANU-80): a second run, after a change of `wal::Bytes`, `Wal::encode` or `Wal::append`. The variable works only with the test feature `test-record-blocks` (an ordinary build ignores it; `.github/release-check.sh` refuses a library built with the feature). With the feature and no variable, two seeds in five of the model test have small blocks
MAGPIE_TESTING_RECORD_BLOCK=64 cargo run --release -p magpie-stress --features magpiedb/test-record-blocks --target-dir target/test-feature-test-record-blocks -- crash --durability os --n 20   # the crash test with the bytes of a log record in blocks of 64 bytes (ANU-80); also with `--durability disk`. Without the feature the variable does nothing, and the crash test has no record of two blocks (`results/anu80/crash-planted.txt`)
results/anu80/timed.sh <checkout of the branch> <checkout of main at 4adb084>   # the timed run of ANU-80 (the loads of small and heavy with a write log, and with the cut on and no log; the load seconds and the peak memory in one table): a quiet machine on AC power only, about 1 hour; read its head first
results/anu80/timed-check.sh   # the check that results/anu80/timed.sh fails closed (a stub `cargo`, fake checkouts: no load, no build, a few seconds): run it after a change of timed.sh or report.py
python3 results/anu72-step2/bytes.py > results/anu72-step2/bytes.json   # the bytes of a store that cuts against one that does not (F58): reads the reports of `disk::parts` next to it (parts-<data set>-off.json, -cut.json)
results/anu72-step2/timed.sh <this checkout> <a checkout of main at 7e3904b> [<a checkout of 010ccec>]   # the timed runs of build step 2 (quiet machine, AC power, about 2 hours): the switch off against main, then on against off. NOT run when it was written
DISK_STORE=<store> DISK_DATA=<spans.ndjson> DISK_OUT=<file> cargo test --release -p magpiedb --lib disk::parts -- --ignored --nocapture && python3 results/anu72-step1/bytes.py   # the bytes of schema 10 against schema 9 (F56): bytes.py reads the four reports next to it
cargo test --release -p magpiedb --no-fail-fast --test gate6_alloc --test gate6_load --test gate6_scan --test gate6_writer -- --test-threads=2   # gate 6: the byte budgets of pieces (W, its reload sublimit, the scan workspace S), each test file with a recorder of every block of the process
cargo test --release -p magpiedb --test gate6_writer -- --ignored --nocapture --test-threads=1 f69_   # the two memory shapes of F69 with pieces on and off (2 x 240 MB and 2 x 60 MB of text): the writer thread without documents against W, the documents and the other threads printed
GATE6_REAL=<data/set>:<on|off>:<new store>:<result.json> cargo test --release -p magpiedb --test gate6_writer -- --ignored --nocapture --test-threads=1 real_load   # a real load under the recorder: W's high water, `late`, the counts (no time). Then both sides compared: GATE6_REAL_COMPARE=<store on>:<store off>:<sample file>:<result.json> ... real_compare (24 queries and the export). The sample file holds REAL words: never in the repo
GATE6_STORES=small=<store>,real-lmcache=<store> GATE6_SCAN_OUT=<out.json> cargo test --release -p magpiedb --test gate6_scan -- --ignored --nocapture the_real_stores   # the streaming scan against the reference scan on real stores with pieces: the same documents, the bytes each holds (counts only)
MAGPIE_G6_DATA=<data/set> cargo test --release -p magpiedb --test gate6_load real_data -- --ignored --nocapture   # a second import of a real data set (every trace loads): each load inside its reservation, the export equal to pieces off
results/gate6-small-w/run.sh <bin dir> <data root> <out.json>   # the W of the gate 6 rows F3 and F4 (G6-D26): untimed loads of `small` (live) and `heavy` (bulk) with pieces at the constant and smaller W (`MAGPIE_BENCH_WRITER_BYTES`), counts only; a heavy job (about 20 min): in a slot
python3 -I results/gate6/plant.py <writer|load|scan|join> <scratch worktree> <out.jsonl>   # the planted bugs of gate 6 on the integrated code, one at a time, each with a rebuild (CHECK=1: only a look that the code of every bug is in its file once; ONLY=g1,j3; NO_BASE=1; NO_SLOT=1). CARGO_TARGET_DIR: a folder of that scratch worktree alone
python3 -I bench/gate6/test_run.py && python3 -I bench/gate6/planted.py   # the tests of the runner of the gate 6 window and the runner's own planted bugs (no timed run; planted.py is a heavy job: run it in a slot; `planted.py 1/3`, `2/3`, `3/3`: in three slots; `--only <text>`: the bugs with this text in their name; exit 2: the tests fail on an unchanged copy, so nothing is proved)
git worktree add --detach <base dir> 60ff0c8858a3d0032b5e68db0f9453e2ee34ec2f && (cd <base dir> && CARGO_TARGET_DIR=<base dir>/target cargo build --release -p magpie-bench -p magpie-scale -p magpie-stress -p magpie-server)   # the base build of row K of the gate 6 window (main before gate 6): its own checkout and its own target folder; keep the checkout until the window is done (the base bench runs its own bench/fair-disk.mjs)
bench/gate6/dry-run.sh <bin dir> [<base bin dir> <base checkout>]   # a dry run of the gate 6 window on copies of `dev` (untimed, 2 rounds, a heavy job: in a slot); with the base build also row K; `GATE6_ONLY=K`: row K alone, no sentinel; `GATE6_DRY_PARENT=<folder>`: where its work folder is made; `GATE6_TEST_BUILD_JSON=<cargo test --release -p magpiedb --no-run --message-format=json output>`: its verify also runs the test executables and the three recorder tests above on the `dev` copies (G6-BUDGET)
```

## The tight pack (ANU-157)

```sh
cargo test --release -p magpiedb --test pack_read -- --nocapture   # gate 1, the reader of one pack file: the crafted files, the normal packs against the second reader, changed bits, cuts, the allocator; prints its counts
cargo test -p magpiedb --test pack_read && cargo test -p magpiedb --lib pack::   # the same in a debug build, where a sum over 64 bits is a panic
PACK_READ_SAYS=1 cargo test --release -p magpiedb --test pack_read each_rule -- --nocapture   # the words of each refusal, its bytes, and if the open refused it
python3.14 testdata/packs/make.py   # makes the files of testdata/packs/ again with testdata/packs/writer.py (Python 3.14: `uv python install 3.14`); a new zstd can change their bytes
python3 results/pack-gate1/plant.py   # plants 63 bugs in the reader, one at a time (about 35 minutes): results/pack-gate1/planted.json
cargo test --release -p magpiedb --test pack_write -- --nocapture   # gate 2, the writer and the check before a publish: made-up stores, every limit, the 21 wrong writers, the bytes of the trial
cargo test --release -p magpiedb --test pack_read_write -- --nocapture   # the join: files of the writer read by the reader (160 seeds), the check and the reader on every case file, the wrong writers with the reader
PACK_JOIN_SEEDS=160..3000 cargo test --release -p magpiedb --test pack_read_write every_file -- --nocapture   # other seeds (about a minute for 2,840)
python3 results/pack-join/plant.py   # plants the bugs of the join, one at a time (about 40 minutes): results/pack-join/planted.json
cargo run --release -p magpiedb --example pack-check -- <file>   # the check for one pack file (its top says the arguments)
cargo test --release -p magpiedb --test upgrade_relink --test fixtures_more --test pack_dead_text --test pack_off   # the format step of 0.5.0: the relink of a store of 0.4.0, the old text after a pack job, off by default
```
