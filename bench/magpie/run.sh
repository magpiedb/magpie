#!/bin/sh
# usage: bench/magpie/run.sh <dev|small|heavy> [lz4|zstd|zstd-cluster|zstd-t4] [live]  (live: zstd | zstd-cluster)
set -eu
cd "$(dirname "$0")"
P=${1:?profile}
V=${2:-lz4}
MODE=${3:-}
# This Mac's default SDK is newer than its linker; use the 26 SDK if present (same as bench/tantivy/run.sh).
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p index ../../results
if [ "$MODE" = live ]; then
  "$BIN" live "../../data/$P" "index/live-$P-$V" "$V"
  "$BIN" query "../../data/$P" "index/live-$P-$V" "$V" "$P" "../../results/magpie-live-$V-$P.json"
else
  "$BIN" ingest "../../data/$P" "index/$P-$V" "$V"
  # new process for the queries
  "$BIN" query "../../data/$P" "index/$P-$V" "$V" "$P" "../../results/magpie-$V-$P.json"
fi
