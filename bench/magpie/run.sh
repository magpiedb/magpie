#!/bin/sh
# usage: bench/magpie/run.sh <dev|small|heavy> [lz4|zstd|zstd-cluster|zstd-t4] [live]  (live: zstd | zstd-cluster)
# Not live: ingest, Q1..Q8, then the extra load and Q12..Q19 (bench/SPEC.md). Live: the live load and Q1..Q8 only.
# RESULTS=<absolute dir> writes the result file there instead of results/ (for runs that are not results).
set -eu
cd "$(dirname "$0")"
P=${1:?profile}
V=${2:-lz4}
MODE=${3:-}
OUT=${RESULTS:-../../results}
if [ "$MODE" != live ] && [ ! -f "../../data/$P/extra.ndjson" ]; then
  node ../extra.mjs "$P" "../../data/$P" # the Q12..Q19 extra data: seconds, and the base files do not change (bench/SPEC.md)
fi
# This Mac's default SDK is newer than its linker; use the 26 SDK if present (same as bench/tantivy/run.sh).
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p index "$OUT"
if [ "$MODE" = live ]; then
  "$BIN" live "../../data/$P" "index/live-$P-$V" "$V"
  "$BIN" query "../../data/$P" "index/live-$P-$V" "$V" "$P" "$OUT/magpie-live-$V-$P.json"
else
  "$BIN" ingest "../../data/$P" "index/$P-$V" "$V"
  # new process for the queries
  "$BIN" query "../../data/$P" "index/$P-$V" "$V" "$P" "$OUT/magpie-$V-$P.json"
  "$BIN" extra "../../data/$P" "index/$P-$V" "$V"
  "$BIN" query-extra "../../data/$P" "index/$P-$V" "$V" "$P" "$OUT/magpie-$V-$P.json"
fi
