#!/bin/zsh
# F73 (ANU-72): for each data set, pieces on, the default doc store (zstd9-b1048576), schema 12 (main 8d535bf):
# load -> disk::parts -> disk::keys -> dict_levels.py on the REAL blocks of the span index -> delete the store.
# Bytes, counts, speeds (direction only: another builder runs on this machine). Usage: run.sh small real-wildchat
# Fewer arms: DICT_LEVELS=6,9 DICT_SIZES=262144,1048576 run.sh real-swe-smith (dict_levels.py reads them).
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/magpie-dict-levels}
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests; PY=${PY:-/tmp/magpie-dict-venv/bin/python}
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
for P in "$@"; do
  S=$TMPD/index/$P-on; W=$TMPD/work-$P
  rm -rf "$S" "$S.ingest.json" "$W"; mkdir -p "$TMPD/index"
  MAGPIE_BENCH_PIECES=1 "$BIN" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-ingest.txt" 2>&1; rc=$?
  log "ingest $P rc=$rc"; [ $rc = 0 ] || continue
  DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$REPO/results/dict-levels/parts-$P-on.json "$LIB" disk::parts --ignored --exact > "$TMPD/$P-parts.txt" 2>&1; rc=$?
  log "parts $P rc=$rc"; [ $rc = 0 ] || continue
  DISK_STORE=$S DISK_WORK=$W "$LIB" disk::keys --ignored --exact > "$TMPD/$P-keys.txt" 2>&1; rc=$?
  log "keys $P rc=$rc"; [ $rc = 0 ] || continue
  "$PY" -I results/dict-levels/dict_levels.py "$S" "$W" "$REPO/results/dict-levels/parts-$P-on.json" "$REPO/results/dict-levels/levels-$P-on.json" "$P-on" > "$TMPD/$P-levels.txt" 2>&1; rc=$?
  log "levels $P rc=$rc"
  rm -rf "$S" "$W"
done
log "DONE $*"
