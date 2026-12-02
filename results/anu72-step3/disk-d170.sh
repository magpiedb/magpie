#!/bin/zsh
# D170 (F69): the store bytes of the seven data sets with pieces ON, on the code of the faster plan, by part
# (disk::parts), against the files of change 3b-2 (disk-parts-3b2-<set>-on.json): the store must not get bigger.
# And for two sets the export against a load with pieces off (disk::same_export). No times.
# Results: results/anu72-step3/disk-parts-d170-<set>-on.json, same-export-d170-<set>.json.
# Usage: disk-d170.sh <set> ...
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
TMPD=${TMPD:-/tmp/magpie-disk-d170}
mkdir -p "$TMPD/index"
cargo build --release -p magpie-bench 2>&1 | tail -1
cargo test --release -p magpiedb --lib --no-run 2>&1 | tail -1
LIB=$(ls -t target/release/deps/magpiedb-*(.x) | head -1)
# Copies: a build in the checkout while this runs must not change the binaries under it.
cp target/release/magpie-bench "$TMPD/magpie-bench"; cp "$LIB" "$TMPD/magpiedb-tests"
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
for P in "$@"; do
  for MODE in on off; do
    [ $MODE = off ] && [ $P != real-lmcache ] && [ $P != small ] && continue
    S=$TMPD/index/$P-$MODE; rm -rf "$S"
    [ $MODE = on ] && export MAGPIE_BENCH_PIECES=1 || export MAGPIE_BENCH_PIECES=0
    "$BIN" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-$MODE-ingest.txt" 2>&1; rc=$?
    log "ingest $P $MODE rc=$rc"
    if [ $MODE = on ]; then
      DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$REPO/results/anu72-step3/disk-parts-d170-$P-on.json "$LIB" disk::parts --ignored --exact > "$TMPD/$P-parts.txt" 2>&1
      log "parts $P rc=$?"
    fi
  done
  if [ -d "$TMPD/index/$P-off" ]; then
    DISK_STORE=$TMPD/index/$P-on DISK_CONTROL=$TMPD/index/$P-off DISK_OUT=$REPO/results/anu72-step3/same-export-d170-$P.json "$LIB" disk::same_export --ignored --exact > "$TMPD/$P-export.txt" 2>&1
    log "same_export $P rc=$?"
  fi
  rm -rf "$TMPD/index/$P-on" "$TMPD/index/$P-off"
done
log "DONE $*"
