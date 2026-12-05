#!/bin/zsh
# ANU-72 gate 4 (F70): the fast search on the seven data sets, pieces on against off. Phase `load`: each data set
# loaded twice by magpie-bench (zstd9-b1048576), with MAGPIE_BENCH_PIECES=0 and =1, into $TMPD/index (kept for the
# next phase). Phase `search`: crates/core/tests/real_search.rs (ignored) on each pair: the answers of the two stores,
# how often a segment fell back to the scan by kind, what D tested, and the direction of the time (rough clocks of a
# machine that may be busy: NOT timed results). Results: results/anu72-step3/search-gate4-<set>.json (never a text).
# Phase `clean`: deletes the stores.
# Usage: search-gate4.sh load|search|clean <set> ...
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
TMPD=${TMPD:-/tmp/magpie-search-gate4}
mkdir -p "$TMPD/index"
PHASE=$1; shift
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
if [ $PHASE = load ]; then
  cp target/release/magpie-bench "$TMPD/magpie-bench"
  for P in "$@"; do
    for MODE in off on; do
      S=$TMPD/index/$P-$MODE
      rm -rf "$S"
      [ $MODE = on ] && export MAGPIE_BENCH_PIECES=1 || export MAGPIE_BENCH_PIECES=0
      log "START load $P $MODE"
      "$TMPD/magpie-bench" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-$MODE-ingest.txt" 2>&1; rc=$?
      log "load $P $MODE rc=$rc"
    done
  done
elif [ $PHASE = search ]; then
  TEST=$(ls -t target/release/deps/real_search-*(.x) | head -1)
  cp "$TEST" "$TMPD/real-search"
  for P in "$@"; do
    log "START search $P"
    SEARCH_ON=$TMPD/index/$P-on SEARCH_OFF=$TMPD/index/$P-off SEARCH_OUT=$REPO/results/anu72-step3/search-gate4-$P.json SEARCH_N=${SEARCH_N:-12} \
      "$TMPD/real-search" search --ignored --exact --nocapture > "$TMPD/$P-search.txt" 2>&1; rc=$?
    log "search $P rc=$rc"
  done
else
  for P in "$@"; do rm -rf "$TMPD/index/$P-on" "$TMPD/index/$P-off"; done
  log "clean $*"
fi
