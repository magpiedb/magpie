#!/bin/sh
# usage: bench/tantivy/run.sh <dev|small|heavy> [default|shuffled|merged1|ordered]
set -eu
cd "$(dirname "$0")"
P=${1:?profile}
V=${2:-default}
# This Mac's default SDK (27.0) is newer than its linker (ld-1267) and the link fails; use the 26 SDK if present.
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
cargo build --release
BIN=./target/release/tantivy-bench
mkdir -p index ../../results
"$BIN" ingest "../../data/$P" "index/$P-$V" "$V"
# new process for the queries
"$BIN" query "../../data/$P" "index/$P-$V" "$V" "$P" "../../results/tantivy-$V-$P.json"
