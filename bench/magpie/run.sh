#!/bin/sh
# usage: bench/magpie/run.sh <dev|small|heavy> [lz4|zstd|zstd-cluster|zstd-t4] [live]  (live: zstd | zstd-cluster)
# Not live: ingest, Q1..Q8, then the extra load and Q12..Q23 (bench/SPEC.md). Live, and the real-* profiles: Q1..Q8 only.
# RESULTS=<absolute dir> writes the result file there instead of results/ (for runs that are not results).
# MASK=<mask policy file> (ANU-46): the loads mask with it. The store and the result file then have "-mask" in their
# names (magpie-<variant>-mask-<profile>.json), and the result file holds the counts per rule. The answers are
# checked as always: with a policy that matches nothing in the data they must all hold.
# CUT=1 (ANU-72 build step 2, a test switch, not a setting of the product): the loads cut each long text into pieces,
# every piece the span's own (MAGPIE_TESTING_CUT_TEXTS=1). The store and the result file then have "-cut" in their
# names, and the result file says `"cut_texts": true`. The answers are checked as always.
set -eu
TAG=
if [ "${CUT:-}" = 1 ]; then
  export MAGPIE_TESTING_CUT_TEXTS=1
  TAG=-cut
fi
if [ -n "${MASK:-}" ]; then
  [ -f "$MASK" ] || { echo "MASK=$MASK: no such file" >&2; exit 2; }
  MAGPIE_MASK=$(cd "$(dirname "$MASK")" && pwd)/$(basename "$MASK") # absolute: the next line changes the folder
  export MAGPIE_MASK
  TAG=$TAG-mask
fi
cd "$(dirname "$0")"
P=${1:?profile}
V=${2:-lz4}
MODE=${3:-}
OUT=${RESULTS:-../../results}
# The real-text profiles (bench/real) have no extra data: Q1..Q8 only.
EXTRA=1
case "$P" in real-*) EXTRA=0 ;; esac
[ "$MODE" = live ] && EXTRA=0
# The extra data of Q12..Q23: seconds, and the base files do not change (bench/SPEC.md). Made again when the truth is
# from before Q22: extra.ndjson comes out the same, byte for byte.
if [ $EXTRA = 1 ] && { [ ! -f "../../data/$P/extra.ndjson" ] || ! grep -q '"q22_newest50"' "../../data/$P/truth-extra.json"; }; then
  node ../extra.mjs "$P" "../../data/$P"
fi
# The reference of the Q4 value check (bench/q4-ref.mjs): the data lines of the Q4 traces, checked against the truth.
[ -f "../../data/$P/q4-ref.ndjson" ] || node ../q4-ref.mjs "$P"
# This Mac's default SDK is newer than its linker; use the 26 SDK if present (same as bench/tantivy/run.sh).
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p index "$OUT"
if [ "$MODE" = live ]; then
  "$BIN" live "../../data/$P" "index/live-$P-$V$TAG" "$V"
  "$BIN" query "../../data/$P" "index/live-$P-$V$TAG" "$V" "$P" "$OUT/magpie-live-$V$TAG-$P.json"
else
  "$BIN" ingest "../../data/$P" "index/$P-$V$TAG" "$V"
  # new process for the queries
  "$BIN" query "../../data/$P" "index/$P-$V$TAG" "$V" "$P" "$OUT/magpie-$V$TAG-$P.json"
  if [ $EXTRA = 1 ]; then
    "$BIN" extra "../../data/$P" "index/$P-$V$TAG" "$V"
    "$BIN" query-extra "../../data/$P" "index/$P-$V$TAG" "$V" "$P" "$OUT/magpie-$V$TAG-$P.json"
  fi
fi
