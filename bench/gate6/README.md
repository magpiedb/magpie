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

`prepare` hashes the binaries (and refuses a test-feature build), every input file, every script the window runs, the rules, makes the private case files (the 27 kinds of `real_search.rs` and the gate 6 kinds, from the real cut) and writes the read-only manifest with every exact command and its protocol (acceptance, or diagnostic with the reasons). `verify` loads each data set once per side (untimed), checks Q1-Q8 against the truth where it exists, makes the oracles from the off store (every case's answers, every page of every case, the reads, the export digest) and checks the on store against them; with `--test-build-json` it also runs the prepared test executables (`--test-threads=2`).

## 2. The window (quiet machine: nothing else runs)

```sh
python3 -I bench/gate6/run.py preflight --manifest "$G6_RUN/manifest.json"   # exit 4 = not quiet (or a heavy-job slot held); read its problems
python3 -I bench/gate6/run.py sentinel  --manifest "$G6_RUN/manifest.json"   # row A; exit 5 = a loss: stop, fix, then a new run
python3 -I bench/gate6/run.py measure   --manifest "$G6_RUN/manifest.json"   # rows B-J; refuses without a passed sentinel; resumable
python3 -I bench/gate6/run.py report    --manifest "$G6_RUN/manifest.json" --out "$G6_RUN/report.md"
```

One line for the whole window, after `prepare` and `verify`:

```sh
M=$G6_RUN/manifest.json; G6="python3 -I bench/gate6/run.py"; $G6 preflight --manifest "$M" && $G6 sentinel --manifest "$M" && $G6 measure --manifest "$M"; $G6 report --manifest "$M" --out "$G6_RUN/report.md"
```

Then, for a row whose rule is OPEN (its rounds straddle the line), in the same window: `$G6 extend --manifest "$M" --stem <row, e.g. C2-real-wildchat-> --rounds 2`, `$G6 measure --manifest "$M"`, `$G6 report ...` again. At the end: `$G6 cleanup --manifest "$M"` (removes the kept stores; every log and result stays).

Length (design 4.4, an **estimate**, not measured): 4 to 8 hours booked; about 2.3 to 7.3 hours of runs before setup; raw loads 22 to 50 minutes for three pairs of seven data sets. The report keeps the real time of every pair for the next estimate.

- `sentinel` and `measure` refuse to start without AC power, the manifest's free disk, a 1-minute load of at most 2.0, and with any other build, test, benchmark, data tool, store process, Docker VM or process over 30% CPU (exit 4, the record in `logs/`). Busy means what a process does, not its parent: an idle Claude or Codex session and its waiting shells are not busy; a busy process below a session is named with it. In the window they hold slots 1-64 of `~/magpie-work-notes/slots` (no other helper starts a heavy job): each by an atomic `mkdir`; any slot folder that exists, also a stale one, refuses the start (never taken over, never removed). Each timed step is checked before its start, every 5 s and after its end, and the process lists of before and after are compared: a busy process, a new process that is not the runner's own or Apple's, a slot of the runner lost or another slot made invalidates the pair and stops the window. They never stop another process.
- `measure` and `report` compute the sentinel decision again from row A's verified attempts; `checkpoints/sentinel.json` is a record only.
- A pair runs as an attempt; its record and then its pointer are written when both sides ran. After a stop, `measure` again: complete pairs are kept, an interrupted attempt runs again as a new attempt. A complete pair is never run again (more samples: `extend`). `--only BCDJ-small,EFG,H,I,X` limits the groups (X: the extensions).
- A wrong answer, an unchecked concurrent call, an option mismatch, changed cases, a busy machine or a changed binary, script, case file or input (checked before each side and before a pair's record is written; the inputs' full hash also at the end of each stage) stops the window at once. `--keep-going` passes other failed steps (never these).
- Nothing in the window builds or makes data.

## 3. Where things are

```
$G6_RUN/manifest.json (+ .sha256)      the frozen plan, read-only
$G6_RUN/private/                       PRIVATE case files (words and ids of the data): never copy out
$G6_RUN/oracles/                       the answers of the off store (hashes and counts), every page of every case
$G6_RUN/trials/<pair>/a<N>/<side>/     each step's output and /usr/bin/time record (real-* stderr may quote data); stores/ until the pair ends
$G6_RUN/results/<pair>/a<N>/<side>/    the result files of the attempt
$G6_RUN/checkpoints/<pair>/a<N>.json   the record of an attempt (sha256 of every result file); <pair>.json: the pointer
$G6_RUN/checkpoints/sentinel.json      the sentinel decision
$G6_RUN/extensions/                    added rounds (append-only)
$G6_RUN/logs/                          pre-flight records, machine stops, run.log
```

## 4. A dry run of the harness (untimed, tiny, allowed on a busy machine)

```sh
~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh "$CARGO_TARGET_DIR/release"   # one heavy job; every row on copies of `dev`, 2 rounds; the report says DRY and NOT PASS
```

## 5. Harness switches this runner uses

- `magpie-bench`: `MAGPIE_BENCH_PIECES=0|1`, and `PIECES` of the run scripts (anything else stops the run: a typo must not time an "on" side with the option off); `ingest` with `MAGPIE_BENCH_REOPEN_AT=<n>` (a restart in the middle of a bulk load); `reimport` with `MAGPIE_BENCH_DIGEST=1` (the export digest of each pass); `query` refuses a side that is not the store's; the `g6-*` commands (`bench/magpie/src/gate6.rs`: cases, kinds, walk, reads, digest, upserts, readers).
- `bench/import/run.sh`: `FAIR_PREBUILT=1`, `GATE6_BIN`, `GATE6_DATA`, `GATE6_WORK` (a new folder), `GATE6_LOGS` (its timer logs are kept), `GATE6_VARIANT`, `GATE6_HTTP_PORT`, `GATE6_GRPC_PORT`; result field `timing`.
- `magpie-scale`: `--pieces` on every writer open (`run`, `delete`, `retention`, `scores`, `touch`); `flags.pieces`, `pieces`, `writer_counts` in the results.
- `magpie-stress`: `--workload plain|long-texts|repeated-history` apart from `--pieces`; `bigtrace --pieces`; `--work-dir <new folder>`, `--out <file>`; `bigtrace --sizes a,b --span-mb m` for dry runs only.
