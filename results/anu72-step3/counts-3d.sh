#!/bin/zsh
# ANU-72 gate 3d (F79): the counts of a second import and of a restart, before (main at 36b4888: gate 3c, no load) and
# after (gate 3d), with pieces on. Counts and bytes in the files kept here; every time field is left out of them
# (`keep`). The seconds of each pass of `reimport` and of each import are printed to $TMPD/times.txt: DIRECTION ONLY,
# other builders share this machine. Runs, for each of the two checkouts:
#   reimport  magpie-bench reimport on `small` (every span upserted in time order, a reopen, every span again)
#   restart   magpie-bench live on `small` with a close and a reopen after half of the upserts
#   import    PIECES=1 bench/import/run.sh small (the server's import with --pieces, the same file imported a second
#             time into the same store; exports against the pieces-off direct load; the trace hours after each import)
# Usage: counts-3d.sh <before checkout> <after checkout> <out dir>   (both built: magpie-bench, magpie-server, magpie-scale)
set -u
BEFORE=$1 AFTER=$2 OUT=$3
mkdir -p "$OUT"
TMPD=${TMPD:-/tmp/magpie-counts-3d}
mkdir -p "$TMPD"
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
V=zstd9-b1048576
DATA=$AFTER/data/small
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
keep() {
  python3 -I - "$1" "$2" <<'PY'
import json, re, sys
d = json.load(open(sys.argv[1]))
def strip(x):
    if isinstance(x, dict):
        return {k: strip(v) for k, v in x.items() if not re.search(r"seconds|secs|_ms|ms_|per_s|per_sec|commit_ms|latency|lat_|samples|windows|^t_s$|rss|footprint|peak|scores|^note$|_s$|time_grows|elapsed", k)}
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
  I=$TMPD/index/reimport-$TAG
  log "START reimport $TAG"
  "$BIN/magpie-bench" reimport "$DATA" "$I" $V > "$TMPD/reimport-$TAG.txt" 2>&1; log "reimport $TAG rc=$?"
  python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(sys.argv[2], "reimport seconds by pass:", [round(p["seconds"],1) for p in d["passes"]])' "$I.reimport.json" "$TAG" >> "$TMPD/times.txt"
  keep "$I.reimport.json" "$OUT/reimport-small-$TAG.json"
  rm -rf "$I"
  R=$TMPD/index/restart-$TAG
  MAGPIE_BENCH_REOPEN_AT=809982 "$BIN/magpie-bench" live "$DATA" "$R" $V > "$TMPD/restart-$TAG.txt" 2>&1; log "restart $TAG rc=$?"
  keep "$R.ingest.json" "$OUT/live-restart-small-$TAG.json"
  rm -rf "$R"
  (cd $W && KEEP=1 PIECES=1 MAGPIE_BENCH_RUNS=1 RESULTS=$TMPD/import-$TAG bench/import/run.sh small > "$TMPD/import-$TAG.txt" 2>&1); log "import $TAG rc=$?"
  for L in import import-again; do echo "$TAG $L: $(grep -m1 ' real ' $W/bench/import/index/$L.log)" >> "$TMPD/times.txt"; done
  rm -rf "$W/bench/import/index"
  keep "$TMPD/import-$TAG/import-pieces-small.json" "$OUT/import-pieces-small-$TAG.json"
done
rm -rf "$TMPD/index"
log "DONE"
