#!/bin/zsh
# ANU-72 change 3b-2: the store bytes of the seven data sets, pieces off against on, from a real store (no times: the
# loads run on a busy machine; the main session times them). For each data set and each mode:
#   ingest (magpie-bench, the default doc store zstd9-b1048576) -> disk::parts right after the load ->
#   the checked answers (Q1..Q8; small and heavy also the extra load and Q12..Q23) -> with pieces on, the export
#   compared line for line with the export of the store with pieces off (disk::same_export).
# Results (bytes, counts, verdicts; never a text): results/anu72-step3/disk-parts-3b2-<set>-<off|on>.json,
# same-export-3b2-<set>.json, and the summary rows in measure-3b2.jsonl. The bench files (with times) stay in $TMPD.
# Usage: measure-3b2.sh <set> ...   (sets: real-lmcache-new real-wildchat real-swe-smith small real-swe-smith-full-history real-lmcache heavy)
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
TMPD=${TMPD:-/tmp/magpie-measure-3b2}
mkdir -p "$TMPD"
BIN=$REPO/target/release/magpie-bench
cargo build --release -p magpie-bench 2>&1 | tail -1
cargo test --release -p magpiedb --lib --no-run 2>&1 | tail -1
LIB=$(ls -t target/release/deps/magpiedb-*(.x) | head -1)
# Copies: a build in the checkout while this runs must not change the binaries under it.
cp "$BIN" "$TMPD/magpie-bench"; cp "$LIB" "$TMPD/magpiedb-tests"
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests
CODE=$(git rev-parse --short HEAD)
V=zstd9-b1048576
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
for P in "$@"; do
  DATA=$REPO/data/$P
  for MODE in off on; do
    S=$TMPD/index/$P-$MODE
    rm -rf "$S"; mkdir -p "$TMPD/index"
    [ $MODE = on ] && export MAGPIE_BENCH_PIECES=1 || export MAGPIE_BENCH_PIECES=0
    log "START $P $MODE"
    "$BIN" ingest "$DATA" "$S" $V > "$TMPD/$P-$MODE-ingest.txt" 2>&1; rc=$?
    log "ingest $P $MODE rc=$rc"
    [ $rc = 0 ] || { echo "{\"set\":\"$P\",\"mode\":\"$MODE\",\"code\":\"$CODE\",\"ingest_rc\":$rc}" >> results/anu72-step3/measure-3b2.jsonl; continue; }
    DISK_STORE=$S DISK_DATA=$DATA/spans.ndjson DISK_OUT=$REPO/results/anu72-step3/disk-parts-3b2-$P-$MODE.json "$LIB" disk::parts --ignored --exact > "$TMPD/$P-$MODE-parts.txt" 2>&1; rc_parts=$?
    log "parts $P $MODE rc=$rc_parts"
    rc_q=skip; rc_x=skip
    if [ -f "$DATA/truth.json" ]; then
      [ -f "$DATA/q4-ref.ndjson" ] || (cd bench/magpie && node ../q4-ref.mjs "$P" > /dev/null)
      "$BIN" query "$DATA" "$S" $V "$P" "$TMPD/$P-$MODE-result.json" > "$TMPD/$P-$MODE-query.txt" 2>&1; rc_q=$?
      log "query $P $MODE rc=$rc_q"
      if [ -f "$DATA/extra.ndjson" ]; then
        "$BIN" extra "$DATA" "$S" $V > "$TMPD/$P-$MODE-extra.txt" 2>&1 && "$BIN" query-extra "$DATA" "$S" $V "$P" "$TMPD/$P-$MODE-result.json" >> "$TMPD/$P-$MODE-query.txt" 2>&1; rc_x=$?
        log "extra $P $MODE rc=$rc_x"
      fi
    fi
    python3 - "$P" "$MODE" "$CODE" "$S" "$TMPD/$P-$MODE-result.json" "$rc_q" "$rc_x" "$rc_parts" >> results/anu72-step3/measure-3b2.jsonl <<'PY'
import json, sys, os
p, mode, code, store, result, rc_q, rc_x, rc_parts = sys.argv[1:]
ing = json.load(open(store + ".ingest.json")) if os.path.exists(store.rstrip("/") + ".ingest.json") else json.load(open(os.path.splitext(store)[0] + ".ingest.json"))
row = {"set": p, "mode": mode, "code": code, "spans": ing["spans"], "raw_bytes": ing["raw_bytes"], "disk_bytes_after_ingest": ing["disk_bytes"],
       "disk_per_raw": ing["disk_bytes"] / ing["raw_bytes"], "pieces": ing["pieces"], "writer_counts": ing.get("writer_counts"),
       "parts_rc": int(rc_parts), "query_rc": rc_q, "extra_rc": rc_x}
if os.path.exists(result):
    r = json.load(open(result))
    row["checks"] = {k: v.get("ok") for k, v in r["queries"].items() if isinstance(v, dict) and "ok" in v}
    row["checks_wrong"] = [k for k, v in row["checks"].items() if v is not True]
print(json.dumps(row))
PY
  done
  if [ -d "$TMPD/index/$P-on" ] && [ -d "$TMPD/index/$P-off" ]; then
    DISK_STORE=$TMPD/index/$P-on DISK_CONTROL=$TMPD/index/$P-off DISK_OUT=$REPO/results/anu72-step3/same-export-3b2-$P.json "$LIB" disk::same_export --ignored --exact > "$TMPD/$P-export.txt" 2>&1; rc=$?
    log "same_export $P rc=$rc"
  fi
  rm -rf "$TMPD/index/$P-on" "$TMPD/index/$P-off"
done
log "DONE $*"
