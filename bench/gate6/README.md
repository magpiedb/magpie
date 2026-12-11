# bench/gate6: the gate 6 window (pieces off against on; row K: pieces off against the code before gate 6)

The rules: `docs/gate6/acceptance.md` (human) and `rules.json` (machine). The evidence and the packet of a window: `docs/gate6/evidence.md`. The runner: `run.py` (stdlib Python). The manifest's shape: `manifest.schema.json`. Tests: `python3 -I bench/gate6/test_run.py`; the planted bugs of the runner: `python3 -I bench/gate6/planted.py [<i>/<n>]` (first it runs the tests on an unchanged copy: they must pass, or it exits 2).

## 1. Before the window (any time, builders may run)

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
export CARGO_TARGET_DIR=/tmp/magpie-gate6-target            # a target folder no one else builds into
cargo build --release -p magpie-bench -p magpie-scale -p magpie-stress -p magpie-server
cargo test --release -p magpiedb --no-run --message-format=json > /tmp/magpie-gate6-test-build.jsonl
# the base build of row K: main before gate 6, in its OWN checkout and its OWN target folder (never the one above)
G6_BASE=<a new folder outside this checkout>
git worktree add --detach "$G6_BASE" 60ff0c8858a3d0032b5e68db0f9453e2ee34ec2f
(cd "$G6_BASE" && CARGO_TARGET_DIR="$G6_BASE/target" cargo build --release -p magpie-bench -p magpie-scale -p magpie-stress -p magpie-server)
G6_RUN=$(mktemp -d /tmp/magpie-gate6-run.XXXXXX)
python3 -I bench/gate6/run.py prepare --bin-dir "$CARGO_TARGET_DIR/release" --data-root "$PWD/data" --work "$G6_RUN" \
  --variant zstd9-b1048576 --load-rounds 3 --query-rounds 5 --query-repeats 7 --seed 1 --manifest "$G6_RUN/manifest.json" \
  --base-bin-dir "$G6_BASE/target/release" --base-checkout "$G6_BASE" --default-rounds 5
python3 -I bench/gate6/run.py verify --manifest "$G6_RUN/manifest.json" --test-build-json /tmp/magpie-gate6-test-build.jsonl
```

**Keep the base checkout until the window is done.** The base `magpie-bench` runs `<its checkout>/bench/fair-disk.mjs` (a path compiled into it): `prepare` hashes that script and the four base binaries, and every pair of row K checks them again. `prepare` refuses a base that is this checkout, base binaries equal to `--bin-dir`'s, and a bench binary that was not built from its checkout. Another base commit than the one above, a base checkout with changes, or fewer than 5 rounds make the run DIAGNOSTIC. Without `--base-bin-dir` (always with `--base-checkout`) there is no row K: its row is BLOCKED.

Heavy jobs on this Mac start through `~/magpie-work-notes/slot.sh` (at most 4 at once, load under 24): wrap the two cargo lines above in it. The runner wraps its own heavy steps of `prepare`, `verify` and dry runs (`--slot`, default that file); never the window's.

`prepare` hashes the binaries (and refuses a test-feature build), every input file, every script the window runs, the rules, makes the private case files (the 27 kinds of `real_search.rs` and the gate 6 kinds, from the real cut) and writes the read-only manifest with every exact command and its protocol (acceptance, or diagnostic with the reasons). `verify` loads each data set once per side (untimed), checks Q1-Q8 against the truth where it exists, makes the oracles from the off store (every case's answers, every page of every case, the reads, the export digest) and checks the on store against them; with a base build it also loads each data set with the base build (its Q1-Q8 against the truth, the export digest of its store against the oracle); with `--test-build-json` it also runs the prepared test executables (`--test-threads=2`).

## 2. The window (quiet machine: nothing else runs)

```sh
python3 -I bench/gate6/run.py preflight --manifest "$G6_RUN/manifest.json"   # exit 4 = not quiet (or a heavy-job slot held); read its problems
python3 -I bench/gate6/run.py sentinel  --manifest "$G6_RUN/manifest.json"   # row A; exit 5 = a loss: stop, fix, then a new run
python3 -I bench/gate6/run.py measure   --manifest "$G6_RUN/manifest.json"   # rows B-K; refuses without a passed sentinel; resumable
python3 -I bench/gate6/run.py report    --manifest "$G6_RUN/manifest.json" --out "$G6_RUN/report.md"
```

One line for the whole window, after `prepare` and `verify`:

```sh
M=$G6_RUN/manifest.json; G6="python3 -I bench/gate6/run.py"; $G6 preflight --manifest "$M" && $G6 sentinel --manifest "$M" && $G6 measure --manifest "$M"; $G6 report --manifest "$M" --out "$G6_RUN/report.md"
```

Row K alone (pieces off on both sides, so it needs no sentinel; `verify` must have passed): `$G6 preflight --manifest "$M" && $G6 measure --manifest "$M" --only K; $G6 report --manifest "$M" --out "$G6_RUN/report.md"`. In row K the side `base-off` is the base build and the side `off` is this build, both with `MAGPIE_BENCH_PIECES=0`; they run in turns (round 1 the base first, round 2 this build first). Each round loads every data set (K1), runs Q1-Q8 on the kept store of its own side and, on `small` and `heavy`, the extra load and Q12-Q23 on a clone (K2), and runs `live` on `small` (K3). Only commands that the base binary has run in a timed step; the export digest of each store is made by this build, read-only, on both sides. The rule is `G6-DEFAULT`: this build at most 1.05 times the base in every round.

Then, for a row whose rule is OPEN (its rounds straddle the line), in the same window: `$G6 extend --manifest "$M" --stem <row, e.g. C2-real-wildchat-> --rounds 2`, `$G6 measure --manifest "$M"`, `$G6 report ...` again. At the end: `$G6 cleanup --manifest "$M"` (removes the kept stores; every log and result stays).

Length (design 4.4, an **estimate**, not measured): 4 to 8 hours booked; about 2.3 to 7.3 hours of runs before setup; raw loads 22 to 50 minutes for three pairs of seven data sets. The report keeps the real time of every pair for the next estimate.

- `sentinel` and `measure` refuse to start without AC power, the manifest's free disk, a 1-minute load of at most 2.0, and with any other build, test, benchmark, data tool, store process, Docker VM or process over 30% CPU (exit 4, the record in `logs/`). Busy means what a process does, not its parent: an idle Claude or Codex session and its waiting shells are not busy; a busy process below a session is named with it. In the window they hold slots 1-64 of `~/magpie-work-notes/slots` (no other helper starts a heavy job): each by an atomic `mkdir`; any slot folder that exists, also a stale one, refuses the start (never taken over, never removed). Each timed step is checked before its start, every 5 s and after its end, and the process lists of before and after are compared: a busy process, a new process that is not the runner's own or Apple's, a slot of the runner lost or another slot made invalidates the pair and stops the window. They never stop another process.
- `measure` and `report` compute the sentinel decision again from row A's verified attempts; `checkpoints/sentinel.json` is a record only.
- A pair runs as an attempt; its record and then its pointer are written when both sides ran. After a stop, `measure` again: complete pairs are kept, an interrupted attempt runs again as a new attempt. A complete pair is never run again (more samples: `extend`). `--only BCDJ-small,EFG,H,I,K,X,K-X` limits the groups (`K`: every group of row K, or one as `K-small`, `K-live`; `X`: the extensions of rows B to J; `K-X`: the extensions of row K).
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
~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh "$CARGO_TARGET_DIR/release" "$G6_BASE/target/release" "$G6_BASE"   # the same with row K (the base build)
GATE6_ONLY=K ~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh "$CARGO_TARGET_DIR/release" "$G6_BASE/target/release" "$G6_BASE"   # row K alone: no sentinel
```

`GATE6_DRY_PARENT=<folder>`: where the dry run makes its work folder (default: `/tmp`). `GATE6_TEST_BUILD_JSON=<the file of cargo test --no-run above>`: its `verify` also runs the test executables and the allocator recorder (on the `dev` copies named `small` and `real-lmcache`). The dry run gives F3 and F4 the W values that show their premises on its inputs (F3 512 KiB on `dev`; F4 128 KiB on the bigtrace of 300 and 1,000 spans: at 64 KiB and 16 KiB the trace makes no pointer and the bigtrace fails, `results/gate6-small-w/f4-bigtrace.json`): another W than the protocol's is a deviation, so it is DIAGNOSTIC anyway. The verdict words of a dry run mean nothing: tiny data, a busy machine.

## 5. Harness switches this runner uses

- `magpie-bench`: `MAGPIE_BENCH_PIECES=0|1`, and `PIECES` of the run scripts (anything else stops the run: a typo must not time an "on" side with the option off); `ingest` with `MAGPIE_BENCH_REOPEN_AT=<n>` (a restart in the middle of a bulk load); `reimport` with `MAGPIE_BENCH_DIGEST=1` (the export digest of each pass); `query` refuses a side that is not the store's; the `g6-*` commands (`bench/magpie/src/gate6.rs`: cases, kinds, walk, reads, digest, upserts, readers; `g6-readers` also the first call after a merge: the writer deletes the tiny trace and purges, G6-D-NEW-2). `MAGPIE_BENCH_WRITER_BYTES=<bytes>` (row F3 only, G6-D-NEW-3): the W of every store the process opens, through the hidden hook `testing::WRITER_BYTES` (never a user option, D357); the state file then has `writer_bytes` and the store's own W in `budget.w.limit`, and the runner refuses a store of any other row with it. Row F4 sets the same hook through `magpie-stress bigtrace --writer-bytes <bytes>` (the result has `writer_bytes`, and every write its ledger; the runner checks each `budget.w.limit`). The values: F3 1 MiB (the live load of `small`: the working set does not fit, each trace does), F4 8 MiB (the one trace of `bigtrace --workload repeated-history`: it alone outgrows W, at both sizes); how they were chosen and the counts: G6-D-NEW-3 in `docs/PLAN.md`, `results/gate6-small-w/` (`run.sh` makes `counts.json` again, `f4-bigtrace.sh` makes `f4-bigtrace.json`). A premise that reads a count the result does not have is NOT MET with the name of the count (never a 0).
- The ledger (G6-BUDGET, G6-D-NEW-1): every result of `magpie-bench`, `magpie-scale` and `magpie-stress` has `budget` (`testing::ledger`, schema `magpie-budget-ledger/1`) for each store it opened: W, its word cache and reload sublimit (limit, reserved, high water, granted, refusals by reason, late, forced; on W the eleven counts, and `tables`: the largest tables of one trace, and the largest when its table stopped), R and S (limit, reserved, high water, refusals). The report reads every ledger of every side of this build, shows per row the highest high water of each account and the steps' peaks, and decides G6-BUDGET (the ledger check that can fail: nothing late or forced in W, words, reload; a high water over its limit cannot be seen, as an account refuses that grant; "no uncharged gap" is proven only by the recorder of `verify`) with `verify`'s test files and recorder runs (`oracles/verify.json`: `tests`, `recorder`; the recorder's own files stay in `private/recorder/<data set>/`: its load writes a sample of words of the data).
- `bench/import/run.sh`: `FAIR_PREBUILT=1`, `GATE6_BIN`, `GATE6_DATA`, `GATE6_WORK` (a new folder), `GATE6_LOGS` (its timer logs are kept), `GATE6_VARIANT`, `GATE6_HTTP_PORT`, `GATE6_GRPC_PORT`; result field `timing`.
- `magpie-scale`: `--pieces` on every writer open (`run`, `delete`, `retention`, `scores`, `touch`); `flags.pieces`, `pieces`, `writer_counts` in the results.
- `magpie-stress`: `--workload plain|long-texts|repeated-history` apart from `--pieces`; `bigtrace --pieces`; `--work-dir <new folder>`, `--out <file>`; `bigtrace --sizes a,b --span-mb m` for dry runs only.
