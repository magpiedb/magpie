#!/bin/sh
# Gate 5 step 2: is a `contains` or `prefix` of several pieces on a store with pieces OFF slower on this branch than on
# main? FOR THE MAIN SESSION ONLY: a quiet machine (AGENTS.md rule 2: AC power, no build, no test, no other agent),
# both builds timed back to back in one session.
#
# The code says no: a store with pieces off has no recipe, so `ScanWeight::answer` gives every segment to Tantivy's
# own query before the count (scan.rs); `tests/limit.rs` `a_contains_walks_each_word_list_once` shows its walks are
# Tantivy's alone (no count, no kept words). This run measures it.
#
# Each build loads its own store of `small` (40d2831 and this branch are both schema 13 since the merge of main, but
# each build loads its own so that nothing else differs), pieces off, then `contains::tests::counts` runs each text as contains, prefix and phrase, 7 times each, and
# prints the median ms of a count and of a list of the 50 newest, with each answer (the answers must be the same in
# both builds: compare the lines).
#
# usage: results/anu72-step3/gate5/time-pieces-off.sh <this branch's commit> [data folder]   (from the repo root)
set -eu
BRANCH=${1:?the commit of t3/gate-5}
DATA=${2:-$(pwd)/data}
MAIN=40d2831
pmset -g batt | head -1 | grep -q "AC Power" || { echo "not on AC power" >&2; exit 2; }
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
TEXTS="ion of|ing to|tion of the|e a|rror: no|the s|in the c|def get_"
for REV in $MAIN $BRANCH; do
  W=/tmp/time-gate5-$REV
  [ -d "$W" ] || git worktree add --detach "$W" "$REV"
  (cd "$W" && cargo build --release -p magpie-bench && cargo test --release -p magpiedb --lib --no-run)
  rm -rf "$W-store"
  (cd "$W" && MAGPIE_BENCH_PIECES=0 target/release/magpie-bench ingest "$DATA/small" "$W-store" zstd9-b1048576)
done
for REV in $MAIN $BRANCH $MAIN $BRANCH; do
  W=/tmp/time-gate5-$REV
  echo "== $REV"
  (cd "$W" && CONTAINS_STORE="$W-store" CONTAINS_TEXTS="$TEXTS" CONTAINS_TIMES=1 cargo test --release -p magpiedb --lib contains::tests::counts -- --ignored --nocapture 2>&1 | grep -v "^\s*Running\|^running\|Finished\|^test result\|^$")
done
echo "Then: git worktree remove --force /tmp/time-gate5-$MAIN /tmp/time-gate5-$BRANCH; rm -rf /tmp/time-gate5-*-store"
