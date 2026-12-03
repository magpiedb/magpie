#!/bin/zsh
# F74 (ANU-72): the id word lists and Experiment B, offline, bytes and counts only (another builder runs here: no
# times). For each data set: a load (pieces on, schema 12, the default doc store) -> disk::parts -> disk::idlists ->
# disk::shared_w -> the store deleted. Usage: run.sh small real-wildchat [real-swe-smith]
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/magpie-f74}; mkdir -p "$TMPD/index"
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests; R=$REPO/results/f74
log() { echo "$(date +%T) $*" >> "$TMPD/log.txt"; }
for P in "$@"; do
  S=$TMPD/index/$P-on; rm -rf "$S" "$S.ingest.json"
  MAGPIE_BENCH_PIECES=1 "$BIN" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-ingest.txt" 2>&1; rc=$?
  log "ingest $P rc=$rc"; [ $rc = 0 ] || continue
  DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$R/parts-$P-on.json "$LIB" disk::parts --ignored --exact > "$TMPD/$P-parts.txt" 2>&1
  log "parts $P rc=$?"
  DISK_STORE=$S DISK_OUT=$R/idlists-$P-on.json "$LIB" disk::idlists --ignored --exact > "$TMPD/$P-idlists.txt" 2>&1
  log "idlists $P rc=$?"
  DISK_STORE=$S DISK_OUT=$R/shared-w-$P-on.json "$LIB" disk::shared_w --ignored --exact > "$TMPD/$P-shared-w.txt" 2>&1
  log "shared_w $P rc=$?"
  rm -rf "$S"
done
log "DONE $*"
