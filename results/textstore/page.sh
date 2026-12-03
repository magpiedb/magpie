#!/bin/zsh
# docs/DESIGN-TEXTSTORE.md (b): what a page of 50 rows unpacks when its previews come from the stored spans, for
# several block sizes (disk::page, crates/core/src/disk.rs). Counts only, no times. A store per data set: pieces on,
# schema 12, the default doc store; deleted after. The search word of the span page is kept only as its sha256.
# Usage: page.sh small:<word> real-wildchat:<word>
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/magpie-textstore}; mkdir -p "$TMPD/index"
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests
for PW in "$@"; do
  P=${PW%%:*}; W=${PW#*:}
  S=$TMPD/index/$P-on; rm -rf "$S" "$S.ingest.json"
  MAGPIE_BENCH_PIECES=1 "$BIN" ingest "$REPO/data/$P" "$S" zstd9-b1048576 > "$TMPD/$P-ingest.txt" 2>&1; rc=$?
  echo "$(date +%T) ingest $P rc=$rc" >> "$TMPD/log.txt"; [ $rc = 0 ] || continue
  DISK_STORE=$S DISK_WORD=$W DISK_BLOCKS=16384,65536,262144,1048576 DISK_OUT=$TMPD/page-$P.json "$LIB" disk::page --ignored --exact > "$TMPD/$P-page.txt" 2>&1; rc=$?
  echo "$(date +%T) page $P rc=$rc" >> "$TMPD/log.txt"
  python3 - "$TMPD/page-$P.json" "$REPO/results/textstore/page-$P-on.json" <<'PY'
import hashlib, json, sys
d = json.load(open(sys.argv[1]))
w = d.pop("word")
d["word_sha256"] = hashlib.sha256(w.encode()).hexdigest()
d["store"] = "(deleted after the run)"
json.dump(d, open(sys.argv[2], "w"), indent=1)
open(sys.argv[2], "a").write("\n")
PY
  rm -rf "$S" "$TMPD/page-$P.json"
done
echo "$(date +%T) DONE $*" >> "$TMPD/log.txt"
