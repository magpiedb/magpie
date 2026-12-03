#!/bin/zsh
# Step 0 of docs/DESIGN-TEXTSTORE.md (revision 2): one complete layout per data set, offline, bytes only. For each set:
# load (pieces on, schema 12, the default doc store) -> disk::parts -> the store's bytes at three boundaries ->
# disk::split (the span index split in two; the moved values in a work file) -> step0.py -> delete the store and work.
# Usage: step0.sh small real-wildchat real-swe-smith
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/magpie-textstore}; mkdir -p "$TMPD/index"
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests; PY=${PY:-/tmp/magpie-dict-venv/bin/python}
log() { echo "$(date +%T) $*" >> "$TMPD/log.txt"; }
for P in "$@"; do
  S=$TMPD/index/$P-on; W=$TMPD/work-$P; R=$REPO/results/textstore
  rm -rf "$S" "$S.ingest.json" "$W"; mkdir -p "$W"
  MAGPIE_BENCH_PIECES=1 "$BIN" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-step0-ingest.txt" 2>&1; rc=$?
  log "step0 ingest $P rc=$rc"; [ $rc = 0 ] || continue
  DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$R/step0-parts-$P-on.json "$LIB" disk::parts --ignored --exact > "$TMPD/$P-step0-parts.txt" 2>&1; rc=$?
  log "step0 parts $P rc=$rc"; [ $rc = 0 ] || continue
  # Three boundaries of the store: live = files of the segments that meta.json names, in both indexes; store = every
  # file under the store folder; allocated = du. Plus the sha256 of the data file.
  python3 - "$S" "$REPO/data/$P/spans.ndjson" "$W/boundaries.json" <<'PY'
import hashlib, json, os, subprocess, sys
store, data, out = sys.argv[1:4]
live = 0
for idx in (store, os.path.join(store, "traces")):
    meta = json.load(open(os.path.join(idx, "meta.json")))
    ids = {s["segment_id"].replace("-", "") for s in meta["segments"]}
    for name in os.listdir(idx):
        p = os.path.join(idx, name)
        if os.path.isfile(p) and name.split(".")[0] in ids:
            live += os.path.getsize(p)
whole = sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(store) for f in fs)
du = int(subprocess.run(["du", "-sk", store], capture_output=True, text=True).stdout.split()[0]) * 1024
h = hashlib.sha256()
with open(data, "rb") as f:
    for chunk in iter(lambda: f.read(1 << 24), b""):
        h.update(chunk)
json.dump({"live_files_bytes": live, "store_files_bytes": whole, "allocated_bytes": du, "data_sha256": h.hexdigest()}, open(out, "w"))
PY
  log "step0 boundaries $P rc=$?"
  DISK_STORE=$S DISK_WORK=$W DISK_OUT=$R/step0-split-$P-on.json "$LIB" disk::split --ignored --exact > "$TMPD/$P-step0-split.txt" 2>&1; rc=$?
  log "step0 split $P rc=$rc"; [ $rc = 0 ] || continue
  cp "$W/boundaries.json" "$R/step0-boundaries-$P-on.json"
  "$PY" -I results/textstore/step0.py "$S" "$W" "$R/step0-split-$P-on.json" "$R/step0-parts-$P-on.json" "$W/boundaries.json" "$REPO/data/$P/spans.ndjson" "$R/step0-$P-on.json" "$P-on" > "$TMPD/$P-step0.txt" 2>&1; rc=$?
  log "step0 layout $P rc=$rc"
  rm -rf "$S" "$W"
done
log "step0 DONE $*"
