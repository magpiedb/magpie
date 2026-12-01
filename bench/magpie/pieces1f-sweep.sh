#!/bin/sh
# usage: bench/magpie/pieces1f-sweep.sh <data set> <stitch positions> <first|every> <own-under bytes> [full-history]
# ANU-72 step 1f: the bytes of one rule on one data set. Only the pieces index: no control index, no queries
# (`no-today no-count`). Every text is read back from the index and compared with the file.
#   -> results/pieces-1f-sweep-<data set>[-full-history]-s<positions>[f][-o<bytes>].json
#      (`f`: a stitch for the first seam of two pieces only; `-o<bytes>`: a run of pointer pieces under these bytes
#      stays own text)
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir>. WORK=<dir> (default
# /tmp/anu72-1f/sweep). The table: section 2 of `node bench/magpie/pieces-table1f.mjs`.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}; K=${2:?stitch positions}; SEAMS=${3:?first or every}; OWN=${4:?bytes}
shift 4
OUT=${RESULTS:-$(cd ../../results && pwd)}
WORK=${WORK:-/tmp/anu72-1f/sweep}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
if [ -z "${BIN:-}" ]; then
  cargo build --release -p magpie-bench
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
NAME=$P
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; esac
done
V=s$K; FIRST=
[ "$SEAMS" = first ] && { V=${V}f; FIRST=first-seams; }
[ "$OWN" != 0 ] && V=$V-o$OWN
mkdir -p "$WORK"
# shellcheck disable=SC2086
"$BIN" pieces "${DATA:-../../data}/$P/spans.ndjson" "$WORK/w-$NAME-$V" "$OUT/pieces-1f-sweep-$NAME-$V.json" zstd=3 block=16384 "name=$NAME" stay "stitch=$K" $FIRST "own-under=$OWN" no-today no-count "$@"
