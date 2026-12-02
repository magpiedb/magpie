#!/bin/zsh
# ANU-72 change 3b-2 (D157): what reads of a store with pointers cost on the real data sets, in counts and bytes
# (no times): get_span, pages of 50 rows with previews, and the peak bytes of the scan search for one count
# (crates/core/tests/real_reads.rs). For each data set: a load with pieces on (magpie-bench, zstd9-b1048576), the
# measure on the store opened read-only, the store deleted. Results: results/anu72-step3/reads-3b2-<set>.json
# (never a text: a query by its kind and length only).
# Usage: reads-3b2.sh <set> ...
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
TMPD=${TMPD:-/tmp/magpie-reads-3b2}
mkdir -p "$TMPD/index"
cargo build --release -p magpie-bench 2>&1 | tail -1
cargo test --release -p magpiedb --test real_reads --no-run 2>&1 | tail -1
TEST=$(ls -t target/release/deps/real_reads-*(.x) | head -1)
# Copies: a build in the checkout while this runs must not change the binaries under it.
cp target/release/magpie-bench "$TMPD/magpie-bench"; cp "$TEST" "$TMPD/real-reads"
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
for P in "$@"; do
  S=$TMPD/index/$P-on
  rm -rf "$S"
  log "START $P"
  MAGPIE_BENCH_PIECES=1 "$TMPD/magpie-bench" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-ingest.txt" 2>&1; rc=$?
  log "ingest $P rc=$rc"
  if [ $rc = 0 ]; then
    READS_STORE=$S READS_OUT=$REPO/results/anu72-step3/reads-3b2-$P.json "$TMPD/real-reads" reads --ignored --exact > "$TMPD/$P-reads.txt" 2>&1; rc=$?
    log "reads $P rc=$rc"
  fi
  rm -rf "$S"
done
log "DONE $*"
