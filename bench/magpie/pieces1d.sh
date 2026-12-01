#!/bin/sh
# usage: bench/magpie/pieces1d.sh <data set> [full-history] [keep] [more options of `magpie-bench pieces`]
# ANU-72 step 1d on one data set: a new piece stays in the span that brings it; only a piece that an earlier span
# of the trace holds is a pointer (bench/magpie/src/pieces/stay.rs). Bytes and counts, no times.
# One run: the index of step 1d and the control (today), zstd 3 and 16,384-byte blocks. The result file also has
# the bytes with zstd 9 and 1,048,576-byte blocks (the stored documents written again, not a second index), every
# text read back, and the counted queries with every answer checked against a scan of the raw texts.
#   -> results/pieces-1d-<data set>[-full-history].json
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir> for runs that are not
# results. WORK=<dir> for the throw-away indexes (default /tmp/anu72-1d/work); they are deleted at the end.
# With `keep` the indexes stay in $WORK/<data set>[-full-history] for `magpie-bench pieces-time`. They hold the
# text of the data: delete them when done.
# Exit 1 when a check fails (a text whose words change with the cut, a text that reads back wrong, a wrong answer).
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
shift
OUT=${RESULTS:-../../results}
WORK=${WORK:-/tmp/anu72-1d/work}
DATA=${DATA:-../../data}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
BIN=${BIN:-}
if [ -z "$BIN" ]; then
  cargo build --release -p magpie-bench
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
NAME=$P
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; esac
done
mkdir -p "$OUT" "$WORK"
"$BIN" pieces "$DATA/$P/spans.ndjson" "$WORK/$NAME" "$OUT/pieces-1d-$NAME.json" zstd=3 block=16384 "name=$NAME" stay "$@"
