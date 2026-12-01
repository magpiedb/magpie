#!/bin/sh
# usage: bench/magpie/pieces1f-stitch.sh <data set> [sizes, default "3 4 5 6 8"]
# ANU-72 step 1f: the size of a stitch. For each size K, the index of step 1f with a stitch of K positions
# (bench/magpie/pieces1f.sh with STITCH=K): bytes, counted work, every answer checked; then the same needles with a
# clock on that index. And the same for the index of step 1e with a stitch of 4 positions for EVERY seam and the
# search of step 1e (a phrase of 6 positions or more is then tested span by span: the case that F57 named with no
# file).
#   -> results/pieces-1f-stitch-<K>-<data set>.json, results/pieces-1f-stitch-<K>-<data set>-time.json
#      results/pieces-1f-stitch-4-every-seam-<data set>.json, ...-time.json
# The clocks: with TIME_OPTS="busy" (the default here) the files say that they are NOT timed results. On a quiet
# machine on AC power: TIME_OPTS="runs=7".
# DATA, RESULTS, WORK, OWN_UNDER as in pieces1f.sh. Exit 1 when a check fails.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
SIZES=${2:-3 4 5 6 8}
OUT=${RESULTS:-$(cd ../../results && pwd)}
export WORK=${WORK:-/tmp/anu72-1f/stitch}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
if [ -z "${BIN:-}" ]; then
  cargo build --release -p magpie-bench
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
export BIN
TIME_OPTS=${TIME_OPTS:-busy}
STATUS=0
for K in $SIZES; do
  RESULTS="$OUT" STITCH=$K TAG=stitch-$K ./pieces1f.sh "$P" keep || STATUS=1
  # shellcheck disable=SC2086
  "$BIN" pieces-time "$WORK/$P" "$OUT/pieces-1f-stitch-$K-$P-time.json" search=1f no-rows only=phrase $TIME_OPTS || STATUS=1
  # shellcheck disable=SC2086
  "$BIN" pieces-time "$WORK/$P" "$OUT/pieces-1f-stitch-$K-$P-time-seams.json" search=1f no-rows "only=1f:" $TIME_OPTS || STATUS=1
  rm -rf "$WORK/$P"
done
mkdir -p "$WORK"
"$BIN" pieces "${DATA:-../../data}/$P/spans.ndjson" "$WORK/$P" "$OUT/pieces-1f-stitch-4-every-seam-$P.json" zstd=3 block=16384 "name=$P" stay stitch=4 kinds-1f keep || STATUS=1
# shellcheck disable=SC2086
"$BIN" pieces-time "$WORK/$P" "$OUT/pieces-1f-stitch-4-every-seam-$P-time.json" search=1e no-rows only=phrase $TIME_OPTS || STATUS=1
# shellcheck disable=SC2086
"$BIN" pieces-time "$WORK/$P" "$OUT/pieces-1f-stitch-4-every-seam-$P-time-seams.json" search=1e no-rows "only=1f:" $TIME_OPTS || STATUS=1
rm -rf "$WORK/$P"
exit $STATUS
