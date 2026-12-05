#!/usr/bin/env bash
# F-docstore, D-ds-1: the quiet-window A/B of the doc store levels. The bulk-load WALL time of (spans, traces) zstd
# level pairs on `small` and `real-wildchat`, with pieces on, in rounds that alternate the pairs. The rule of the
# decision (Anurag, 2026-12-04): the highest pair whose bulk-load wall time stays within about +10% of 9/3 (the levels
# before D-ds-1) on both data sets.
#
#   bench/magpie/docstore-ab.sh <new out folder> [rounds]          (default: 3 rounds)
#
# A QUIET machine on AC power only (AGENTS.md rule 2): no build, no test, no other agent, no slot job. The script
# stops when the power is not AC, and writes the 1-minute load and the count of compiler processes before each load.
# About 50 minutes a round with the defaults. Environment (all optional):
#   PAIRS="9/3 15/15 18/19 19/19"   <spans level>/<traces level>
#   PROFILES="small real-wildchat"
#   PIECES=1                         MAGPIE_BENCH_PIECES of the loads (1: as the bytes of F-docstore)
#   PURGE=0                          the default: no purge (sudo needs a password on this Mac), said in the log.
#                                    PURGE=1: `sudo -n purge` (the file cache of macOS) before each load; needs sudo
#                                    with no password for `purge` (checked at the start).
#   DATA=<folder with the data sets> default: data/ of this checkout
#   REV=<commit>                     the tree the binaries are built from (default HEAD)
#   BINS=<folder>                    no build: the binaries magpie-bench-s<S>-t<T> of that folder, run from this tree
#                                    (for the test of this script, bench/magpie/harness-test.sh, with stub binaries)
#
# What it does:
#   1. One copy of the committed tree (`git archive HEAD`) in <out>/src, and one binary of magpie-bench for each
#      pair of PAIRS: the one constant DOC_STORE_LEVELS of the copy (crates/core/src/store.rs) set to the pair
#      (checked), built with its own target folder in <out>. The loads also name the spans level in the bench variant
#      `zstd<spans>-b1048576`. The checkout itself is not changed and not built.
#   2. Rounds: in round r the pairs start at place r of PAIRS (the order turns each round). For each profile and pair:
#      purge, then `magpie-bench ingest` under /usr/bin/time -l (`ingest_seconds` of <store>.ingest.json is the wall
#      time of the bench: open, writes, commits, close with its merges), then `bench/fair-disk.mjs rest` (W, A, L at
#      rest), then <name>.files.json (the bytes of the live files by index and kind, checked to add up to L), then
#      Q1..Q8 once (MAGPIE_BENCH_RUNS=1, not timed: a time counts only with right answers), then the store is deleted
#      (its path, nothing else). Its records go to <out>/runs/.
#      A load whose answers are wrong, missing or unreadable, or whose result names other doc store levels than its
#      pair (docstore-ab.py `answers`), is a FAIL (Rule 1): its records go to <out>/failed/, the summary gives that
#      pair no time, and the run stops with exit 6.
#   3. <out>/summary.json and a table (docstore-ab.py `summary`): per profile and pair the median and the best
#      `ingest_seconds` over the rounds, the ratio of the medians to 9/3, L. Only a pair with every round right has
#      a time; the script exits 7 (and never says ALL DONE) unless every pair is right.
set -u
OUT=${1:?a new output folder}
ROUNDS=${2:-3}
PAIRS=(${PAIRS:-9/3 15/15 18/19 19/19})
PROFILES=(${PROFILES:-small real-wildchat})
PIECES=${PIECES:-1}
PURGE=${PURGE:-0}
REPO=$(cd "$(dirname "$0")/../.." && pwd)
DATA=${DATA:-$REPO/data}
REV=${REV:-HEAD}
BINS=${BINS:-}
TOOL=$REPO/bench/magpie/docstore-ab.py   # the checks: of this checkout, also for the binaries of another REV
[ -e "$OUT" ] && { echo "$OUT exists: give a new folder" >&2; exit 2; }
for p in "${PROFILES[@]}"; do [ -f "$DATA/$p/spans.ndjson" ] || { echo "no $DATA/$p/spans.ndjson" >&2; exit 2; }; done
if [ "$PURGE" = 1 ] && ! sudo -n purge 2>/dev/null; then
  echo "PURGE=1 needs 'sudo -n purge' to work (sudo with no password for purge), or PURGE=0" >&2; exit 2
fi
mkdir -p "$OUT"/{bin,runs,answers,stores} || exit 2
OUT=$(cd "$OUT" && pwd)
LOG=$OUT/run.log
say() { echo "$(date +%T) $*" | tee -a "$LOG"; }
export SDKROOT=${SDKROOT:-/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk} CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
say "start: $(git -C "$REPO" rev-parse "$REV" 2>/dev/null || echo "no git"), rounds $ROUNDS, pairs ${PAIRS[*]}, profiles ${PROFILES[*]}, pieces $PIECES, purge $PURGE${BINS:+, prebuilt binaries of $BINS}"

# 1. The builds, before any timed step (none with BINS).
if [ -n "$BINS" ]; then
  SRC=$REPO
  for pair in "${PAIRS[@]}"; do cp "$BINS/magpie-bench-s${pair%/*}-t${pair#*/}" "$OUT/bin/" || exit 3; done
else
SRC=$OUT/src
mkdir -p "$OUT/src" && git -C "$REPO" archive "$REV" | tar -x -C "$OUT/src" || exit 3
for pair in "${PAIRS[@]}"; do
  s=${pair%/*}; t=${pair#*/}
  perl -0pi -e "s/const DOC_STORE_LEVELS: \(i32, i32\) = \(\d+, \d+\);/const DOC_STORE_LEVELS: (i32, i32) = ($s, $t);/" "$OUT/src/crates/core/src/store.rs"
  grep -q "^const DOC_STORE_LEVELS: (i32, i32) = ($s, $t);$" "$OUT/src/crates/core/src/store.rs" || { say "STOP: the pair $pair is not in the copy"; exit 3; }
  (cd "$OUT/src" && CARGO_TARGET_DIR="$OUT/target" cargo build --release -p magpie-bench) > "$OUT/build-s$s-t$t.log" 2>&1 || { say "STOP: build of $pair failed ($OUT/build-s$s-t$t.log)"; exit 3; }
  cp "$OUT/target/release/magpie-bench" "$OUT/bin/magpie-bench-s$s-t$t"
  say "built $pair: sha256 $(shasum -a 256 "$OUT/bin/magpie-bench-s$s-t$t" | cut -d' ' -f1)"
done
rm -rf "$OUT/target"
fi

# 2. The rounds.
n=${#PAIRS[@]}
for ((r = 1; r <= ROUNDS; r++)); do
  for p in "${PROFILES[@]}"; do
    for ((k = 0; k < n; k++)); do
      pair=${PAIRS[$(((k + r - 1) % n))]}; s=${pair%/*}; t=${pair#*/}
      pmset -g batt | grep -q "AC Power" || { say "STOP: not on AC power"; exit 9; }
      name=$p-s$s-t$t-r$r; store=$OUT/stores/$name
      if [ "$PURGE" = 1 ] && ! sudo -n purge; then say "STOP: purge failed"; exit 5; fi
      say "LOAD $name load=$(sysctl -n vm.loadavg | awk '{print $2}') compilers=$(pgrep -f 'rustc|cargo' | wc -l | tr -d ' ')"
      (cd "$SRC/bench/magpie" && MAGPIE_BENCH_PIECES=$PIECES /usr/bin/time -l "$OUT/bin/magpie-bench-s$s-t$t" ingest "$DATA/$p" "$store" "zstd$s-b1048576") \
        > "$OUT/runs/$name.ingest.out" 2> "$OUT/runs/$name.time.txt"
      rc=$?; say "END $name rc=$rc"
      [ $rc = 0 ] || { say "STOP: the load failed"; exit 4; }
      node "$SRC/bench/fair-disk.mjs" rest "$store.ingest.json" > "$OUT/runs/$name.rest.log" 2>&1 || { say "STOP: rest failed"; exit 4; }
      # The bytes of the live files (the ones both meta.json name) by index and kind; their sum must be L.
      python3 "$TOOL" files "$store.ingest.json" > "$OUT/runs/$name.files.json" 2>> "$LOG" || { say "STOP: the live files do not add up to L"; exit 4; }
      (cd "$SRC/bench/magpie" && MAGPIE_BENCH_PIECES=$PIECES MAGPIE_BENCH_RUNS=1 "$OUT/bin/magpie-bench-s$s-t$t" query "$DATA/$p" "$store" "zstd$s-b1048576" "$p" "$OUT/answers/$name.json") \
        > "$OUT/runs/$name.query.log" 2>&1
      qrc=$?
      why=$(python3 "$TOOL" answers "$OUT/answers/$name.json" "$s" "$t" 2>&1); arc=$?
      if [ $qrc != 0 ] || [ $arc != 0 ]; then
        # Rule 1: a wrong answer is a FAIL, not a time. The records of this load go to failed/ (not a result), the
        # summary gives its pair no time, and the run stops with an exit code that is not 0.
        say "FAIL $name: query rc=$qrc; ${why:-the query failed}: no time for $pair"
        mkdir -p "$OUT/failed"
        for f in ingest.out time.txt rest.log files.json query.log; do [ -e "$OUT/runs/$name.$f" ] && mv "$OUT/runs/$name.$f" "$OUT/failed/"; done
        [ -e "$OUT/answers/$name.json" ] && mv "$OUT/answers/$name.json" "$OUT/failed/$name.answers.json"
        mv "$store.ingest.json" "$OUT/failed/$name.ingest.json"; rm -rf "$store"
        python3 "$TOOL" summary "$OUT" "${PAIRS[*]}" "${PROFILES[*]}" "$ROUNDS" | tee -a "$LOG"
        say "STOP: a wrong answer (summary.json has no time for $pair)"
        exit 6
      fi
      say "ANSWERS $name right"
      mv "$store.ingest.json" "$OUT/runs/$name.ingest.json" && rm -rf "$store" || { say "STOP: the store could not be put away"; exit 4; }
    done
  done
done

# 3. The table: every pair right in every round, or exit 7 (and no ALL DONE).
python3 "$TOOL" summary "$OUT" "${PAIRS[*]}" "${PROFILES[*]}" "$ROUNDS" | tee -a "$LOG"
[ "${PIPESTATUS[0]}" = 0 ] || { say "STOP: the summary failed, or a pair is not right in every round"; exit 7; }
say "ALL DONE"
