#!/bin/sh
# usage: bench/magpie/pieces1f.sh <data set> [full-history] [keep] [more options of `magpie-bench pieces`]
# ANU-72 step 1f on one data set: the index of step 1e (bench/magpie/pieces1e.sh) with two rules changed, and the
# search for it (bench/magpie/src/pieces/one.rs, `Pass::seam_pass`; join.rs, `Word` and `Inside`).
#   1. A stitch only for the FIRST seam of two pieces in a trace and hour (`first-seams`), of 8 positions on each
#      side as in step 1e (`stitch=8`). A later span with the same seam is found by the list of the second piece
#      of the seam.
#   2. A run of pointer pieces of under 512 bytes, in a text that has other pieces too, stays own text
#      (`own-under=512`): it makes no seam and no gap.
# Bytes and counts, no times. One run: the index and the control (today), zstd 3 and 16,384-byte blocks. The result
# file also has the bytes with zstd 9 and 1,048,576-byte blocks (the stored documents written again), every text
# read back, and the counted queries, every answer and every count checked against a scan of the raw texts. In the
# result file the search of step 1f is under the key `1e` (the column of the search that reads the stitches).
#   -> results/pieces-1f-<data set>[-full-history].json     (sums for each kind of needle: no row for each needle)
# STITCH=<positions> (1 to 8) and OWN_UNDER=<bytes> (0: every repeat is a pointer) for other rules; TAG=<name> then
# goes into the name of the result file (pieces-1f-<TAG>-<data set>.json). With a stitch of under 8 positions the
# index is smaller, and the search tests the words of a phrase that a stitch does not hold in the text of the owners
# of the two pieces: phrases of 6 to 9 positions over a seam then cost more (bench/magpie/pieces1f-stitch.sh).
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir> for runs that are not
# results. WORK=<dir> for the throw-away indexes (default /tmp/anu72-1f/work); they are deleted at the end.
# With `keep` the indexes stay in $WORK/<data set>[-full-history] for `magpie-bench pieces-time` and
# `pieces-words`. They hold the text of the data: delete them when done.
# Exit 1 when a check fails (a text whose words change with the cut, a text that reads back wrong, a wrong answer).
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
shift
OUT=${RESULTS:-../../results}
WORK=${WORK:-/tmp/anu72-1f/work}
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
"$BIN" pieces "$DATA/$P/spans.ndjson" "$WORK/$NAME" "$OUT/pieces-1f-${TAG:+$TAG-}$NAME.json" zstd=3 block=16384 "name=$NAME" stay "stitch=${STITCH:-8}" first-seams "own-under=${OWN_UNDER:-512}" "$@"
