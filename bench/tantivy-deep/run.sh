#!/bin/sh
# usage: bench/tantivy-deep/run.sh <fresh|io|io-sstable|bigspan|groupby> <dev|small|heavy> [key=value ...]
# Result: results/deep-<experiment>-<profile>.json, or $RESULTS/deep-<experiment>-<profile>.json when RESULTS=<absolute dir>
# is set. Keys per experiment: see the top of src/main.rs.
set -eu
cd "$(dirname "$0")"
E=${1:?experiment: fresh|io|io-sstable|bigspan|groupby}
P=${2:?profile}
shift 2
# This Mac's default SDK (27.0) is newer than its linker (ld-1267) and the link fails; use the 26 SDK if present.
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
OUTDIR=${RESULTS:-../../results}
mkdir -p index "$OUTDIR"
OUT="$OUTDIR/deep-$E-$P.json"
if [ "$E" = io-sstable ]; then
  # same experiment as `io`, but tantivy is built with the SSTable term dictionary (own target dir: other index format)
  cargo build --release --features sstable --target-dir target-sstable
  exec ./target-sstable/release/tantivy-deep io "../../data/$P" index "$OUT" "$P" "$@"
fi
cargo build --release
T=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')   # CARGO_TARGET_DIR when set
"$T/release/tantivy-deep" "$E" "../../data/$P" index "$OUT" "$P" "$@"
# groupby: DuckDB computes the same answers, compares them, and adds its times to the same result file
if [ "$E" = groupby ]; then node groupby-duckdb.mjs "../../data/$P" "$OUT"; fi
