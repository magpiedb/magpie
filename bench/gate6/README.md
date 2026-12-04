# bench/gate6: the gate 6 window (pieces off against on)

The rules: `docs/gate6/acceptance.md` (human) and `rules.json` (machine). The evidence and the packet of a window: `docs/gate6/evidence.md`. The runner: `run.py` (stdlib Python). The manifest's shape: `manifest.schema.json`. Tests: `python3 -I bench/gate6/test_run.py`.

## 1. Before the window (any time, builders may run)

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
export CARGO_TARGET_DIR=/tmp/magpie-gate6-target            # a target folder no one else builds into
cargo build --release -p magpie-bench -p magpie-scale -p magpie-stress -p magpie-server
cargo test --release -p magpiedb --no-run --message-format=json > /tmp/magpie-gate6-test-build.jsonl
G6_RUN=$(mktemp -d /tmp/magpie-gate6-run.XXXXXX)
python3 -I bench/gate6/run.py prepare --bin-dir "$CARGO_TARGET_DIR/release" --data-root "$PWD/data" --work "$G6_RUN" \
  --variant zstd9-b1048576 --load-rounds 3 --query-rounds 5 --query-repeats 7 --seed 1 --manifest "$G6_RUN/manifest.json"
python3 -I bench/gate6/run.py verify --manifest "$G6_RUN/manifest.json" --test-build-json /tmp/magpie-gate6-test-build.jsonl
```

Heavy jobs on this Mac start through `~/magpie-work-notes/slot.sh` (at most 4 at once, load under 24): wrap the two cargo lines above in it. The runner wraps its own heavy steps of `prepare`, `verify` and dry runs (`--slot`, default that file); never the window's.

`prepare` hashes the binaries (and refuses a `pieces-default` build), every input file, `run.py` and `rules.json`, makes the private case files, and writes the read-only manifest with every exact command. `verify` loads each data set once per side (untimed), checks Q1-Q8 against the truth, makes the oracles from the off store and checks the on store against them; with `--test-build-json` it also runs the prepared test executables (`--test-threads=2`).

## 2. The window (quiet machine: nothing else runs)

```sh
python3 -I bench/gate6/run.py preflight --manifest "$G6_RUN/manifest.json"   # exit 1 = not quiet; read its problems
python3 -I bench/gate6/run.py sentinel  --manifest "$G6_RUN/manifest.json"   # row A; stop here if known losses persist
python3 -I bench/gate6/run.py measure   --manifest "$G6_RUN/manifest.json"   # rows B-J, resumable: run it again after a stop
python3 -I bench/gate6/run.py report    --manifest "$G6_RUN/manifest.json" --out "$G6_RUN/report.md"
```

One line for the whole window, after `prepare` and `verify`:

```sh
M=$G6_RUN/manifest.json; G6="python3 -I bench/gate6/run.py"; $G6 preflight --manifest "$M" && $G6 sentinel --manifest "$M" && $G6 measure --manifest "$M"; $G6 report --manifest "$M" --out "$G6_RUN/report.md"
```

Length (design 4.4, an **estimate**, not measured): 4 to 8 hours booked; about 2.3 to 7.3 hours of runs before setup; raw loads 22 to 50 minutes for three pairs of seven data sets. The report keeps the real time of every pair for the next estimate.

- `sentinel` and `measure` refuse to start without AC power, the manifest's free disk, a 1-minute load of at most 2.0, and no other build, test, benchmark, store process or Docker VM (exit 4, the record in `logs/`). Between pairs they check power and processes again and stop when one fails. They never stop another process.
- A pair is complete when both sides ran; then its checkpoint is written. After a stop, `measure` again: complete pairs are kept, a half pair runs again. `--redo <pair>` runs one again; `--only BCDJ-small,EFG,H,I` limits the groups.
- A wrong answer, an option mismatch or a changed binary stops the window at once. `--keep-going` passes other failed steps (never these).
- Nothing in the window builds or makes data.

## 3. Where things are

```
$G6_RUN/manifest.json (+ .sha256)   the frozen plan, read-only
$G6_RUN/private/                    PRIVATE case files (words and ids of the data): never copy out
$G6_RUN/oracles/                    the answers of the off store (hashes and counts)
$G6_RUN/trials/<pair>/<side>/       each step's output, state and result files (real-* stderr may quote data)
$G6_RUN/checkpoints/<pair>.json     both sides: exit codes, wall time, peak footprint, problems
$G6_RUN/logs/                       pre-flight records, run.log
```

## 4. A dry run of the harness (untimed, tiny, allowed on a busy machine)

```sh
~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh "$CARGO_TARGET_DIR/release"   # one heavy job; every row on copies of `dev`, 2 rounds; the report says DRY and NOT PASS
```

## 5. Harness switches this runner uses

- `magpie-bench`: `MAGPIE_BENCH_PIECES=0|1` (anything else stops it); `ingest` with `MAGPIE_BENCH_REOPEN_AT=<n>` (a restart in the middle of a bulk load); `query` refuses a side that is not the store's; the `g6-*` commands (`bench/magpie/src/gate6.rs`).
- `bench/import/run.sh`: `FAIR_PREBUILT=1`, `GATE6_BIN`, `GATE6_DATA`, `GATE6_WORK` (a new folder), `GATE6_VARIANT`, `GATE6_HTTP_PORT`, `GATE6_GRPC_PORT`; result field `timing`.
- `magpie-scale`: `--pieces` on every writer open (`run`, `delete`, `retention`, `scores`, `touch`); `flags.pieces`, `pieces`, `writer_counts` in the results.
- `magpie-stress`: `--workload plain|long-texts|repeated-history` apart from `--pieces`; `bigtrace --pieces`; `--work-dir <new folder>`, `--out <file>`; `bigtrace --sizes a,b --span-mb m` for dry runs only.
