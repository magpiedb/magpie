#!/bin/zsh
# ANU-72 gate 3c: the counts of docs/DESIGN-PIECES.md 4.3, before (the code of 3b-2: no text is kept) and after
# (gate 3c), with pieces on. COUNTS AND BYTES ONLY: other builders share this machine, so every time field of the
# tools is left out of the files kept here (`keep` below). Runs, for each of the two checkouts:
#   live      magpie-bench live on `small` (each span upserted two times, the start and the end version)
#   restart   the same with a close and a reopen after half of the upserts (MAGPIE_BENCH_REOPEN_AT)
#   reimport  magpie-bench reimport on `small` (every span upserted in time order, a reopen, every span again)
#   updates   magpie-stress updates --pieces (120 s at 2,000 upserts a second, Durability::Os). The files kept are of a
#             second run of the two (the first runs failed on the tool's count of the word `result`, fixed in 19ef0ae;
#             every span compared equal in them): /tmp/updates-again.sh, the same command
#   soak      magpie-stress soak --pieces (120 s, Durability::Os): writes only, no upsert
# and after the loads: the export of the live store with pieces (after) against a live store with pieces off
# (disk::same_export), and the answers of the live store (magpie-bench query, one run of each query).
# Usage: counts-3c.sh <before checkout> <after checkout> <out dir>   (both built: magpie-bench, magpie-stress; the after
# checkout also `cargo test --release -p magpiedb --lib --no-run`, for disk::same_export)
set -u
BEFORE=$1 AFTER=$2 OUT=$3
mkdir -p "$OUT"
TMPD=${TMPD:-/tmp/magpie-counts-3c}
mkdir -p "$TMPD"
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
V=zstd9-b1048576
DATA=$AFTER/data/small
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
# keep <in.json> <out.json>: the counts and bytes of a result, no time.
keep() {
  python3 -I - "$1" "$2" <<'PY'
import json, re, sys
d = json.load(open(sys.argv[1]))
def strip(x):
    if isinstance(x, dict):
        return {k: strip(v) for k, v in x.items() if not re.search(r"seconds|secs|_ms|ms_|per_s|per_sec|commit_ms|latency|lat_|samples|windows|t_s|rss|footprint|peak|scores|^note$|_s$|time_grows", k)}
    if isinstance(x, list):
        return [strip(v) for v in x]
    return x
json.dump(strip(d), open(sys.argv[2], "w"), indent=1, sort_keys=True)
PY
}
for TAG in before after; do
  W=${(P)${(U)TAG}}
  BIN=$W/target/release
  export MAGPIE_BENCH_PIECES=1
  S=$TMPD/index/live-$TAG
  log "START live $TAG"
  "$BIN/magpie-bench" live "$DATA" "$S" $V > "$TMPD/live-$TAG.txt" 2>&1; log "live $TAG rc=$?"
  keep "$S.ingest.json" "$OUT/live-small-$TAG.json"
  [ $TAG = before ] && rm -rf "$S"
  R=$TMPD/index/restart-$TAG
  MAGPIE_BENCH_REOPEN_AT=809982 "$BIN/magpie-bench" live "$DATA" "$R" $V > "$TMPD/restart-$TAG.txt" 2>&1; log "restart $TAG rc=$?"
  keep "$R.ingest.json" "$OUT/live-restart-small-$TAG.json"
  rm -rf "$R"
  I=$TMPD/index/reimport-$TAG
  "$BIN/magpie-bench" reimport "$DATA" "$I" $V > "$TMPD/reimport-$TAG.txt" 2>&1; log "reimport $TAG rc=$?"
  keep "$I.reimport.json" "$OUT/reimport-small-$TAG.json"
  rm -rf "$I"
  for RUN in updates soak; do
    (cd $W && STRESS_DURABILITY=os "$BIN/magpie-stress" $RUN --pieces --secs 120 $([ $RUN = updates ] && echo --tag updates-3c) > "$TMPD/$RUN-$TAG.txt" 2>&1); log "$RUN $TAG rc=$?"
    F=$W/results/stress-$([ $RUN = updates ] && echo updates-3c || echo soak).json
    keep "$F" "$OUT/stress-$RUN-$TAG.json"
  done
done
# The export with pieces against pieces off, and the answers, on the live store of gate 3c.
export MAGPIE_BENCH_PIECES=0
"$AFTER/target/release/magpie-bench" live "$DATA" "$TMPD/index/live-off" $V > "$TMPD/live-off.txt" 2>&1; log "live off rc=$?"
keep "$TMPD/index/live-off.ingest.json" "$OUT/live-small-off.json"
LIB=$(ls -t $AFTER/target/release/deps/magpiedb-*(.x) | head -1)
DISK_STORE=$TMPD/index/live-after DISK_CONTROL=$TMPD/index/live-off DISK_OUT=$OUT/same-export-live-small.json "$LIB" disk::same_export --ignored --exact > "$TMPD/export.txt" 2>&1; log "same_export rc=$?"
export MAGPIE_BENCH_PIECES=1 MAGPIE_BENCH_RUNS=1
"$AFTER/target/release/magpie-bench" query "$DATA" "$TMPD/index/live-after" $V small "$TMPD/live-after-answers.json" > "$TMPD/answers.txt" 2>&1; rc=$?
log "answers rc=$rc"
python3 -I - "$TMPD/live-after-answers.json" "$OUT/live-small-after-answers.json" "$rc" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
checks = {k: v.get("ok") for k, v in r["queries"].items() if isinstance(v, dict) and "ok" in v}
json.dump({"rc": int(sys.argv[3]), "checks": checks, "wrong": [k for k, v in checks.items() if v is not True]}, open(sys.argv[2], "w"), indent=1, sort_keys=True)
PY
rm -rf "$TMPD/index"
log "DONE"
