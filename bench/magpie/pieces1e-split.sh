#!/bin/sh
# usage: bench/magpie/pieces1e-split.sh <data set> [full-history]
# ANU-72 step 1e: where the time of a phrase goes. NOT a timed result: clocks inside the search, and it does not
# ask for a quiet machine. For the direction of the work, and for the split of the time of step 1d.
# On one data set, the count of the spans of each phrase needle (`magpie-bench pieces-time ... split`):
#   1. the search of step 1d on the index of step 1d (no stitches): today, the plain phrase query alone, the
#      pointer search alone with its parts          -> results/pieces-1e-split-<data set>-1d.json
#   2. the search of step 1e on the same index: with no stitches every phrase goes through the candidates
#      (tried and dropped)                          -> results/pieces-1e-split-<data set>-search-only.json
#   3. the search of step 1e on the index with stitches -> results/pieces-1e-split-<data set>-1e.json
# The indexes are built when $WORK/1d/<name> or $WORK/1e/<name> is not there (`stay keep no-count`, and
# `stitch=8` for the second), and deleted at the end unless KEEP=1. They hold the text of the data.
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir>. WORK=<dir> (default
# /tmp/anu72-1e/split). RUNS=<warm runs> (default 5). Exit 1 when a count is wrong.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
OUT=${RESULTS:-$(cd ../../results && pwd)}
W=${WORK:-/tmp/anu72-1e/split}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
BIN=${BIN:-}
if [ -z "$BIN" ]; then
  cargo build --release -p magpie-bench
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
export BIN
NAME=$P
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; esac
done
mkdir -p "$W/1d" "$W/1e" "$W/build-reports"
STATUS=0
[ -d "$W/1d/$NAME" ] || STITCH=0 WORK="$W/1d" RESULTS="$W/build-reports" ./pieces1e.sh "$@" keep no-count || STATUS=1
[ -d "$W/1e/$NAME" ] || WORK="$W/1e" RESULTS="$W/build-reports" ./pieces1e.sh "$@" keep no-count || STATUS=1
"$BIN" pieces-time "$W/1d/$NAME" "$OUT/pieces-1e-split-$NAME-1d.json" split search=1d "runs=${RUNS:-5}" || STATUS=1
"$BIN" pieces-time "$W/1d/$NAME" "$OUT/pieces-1e-split-$NAME-search-only.json" split search=1e "runs=${RUNS:-5}" || STATUS=1
"$BIN" pieces-time "$W/1e/$NAME" "$OUT/pieces-1e-split-$NAME-1e.json" split search=1e "runs=${RUNS:-5}" || STATUS=1
[ "${KEEP:-0}" = 1 ] || rm -rf "$W/1d/$NAME" "$W/1e/$NAME" "$W/build-reports"
exit $STATUS
