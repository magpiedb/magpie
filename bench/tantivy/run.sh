#!/bin/sh
# usage: [RESULTS=<absolute dir>] bench/tantivy/run.sh <profile> [default|shuffled|merged1|ordered|fair-lz4|fair-zstd]
# Result: $RESULTS/tantivy-<variant>-<profile>.json (default dir: results/). Exit 1 when an answer is wrong.
set -eu
cd "$(dirname "$0")"
P=${1:?profile}
V=${2:-default}
# This Mac's default SDK (27.0) is newer than its linker (ld-1267) and the link fails; use the 26 SDK if present.
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
[ -f "../../data/$P/q4-ref.ndjson" ] || node ../q4-ref.mjs "$P"   # the reference of the Q4 value check
# bench/run-fair.sh builds before the first step (FAIR_PREBUILT=1): no build between two timed steps.
[ "${FAIR_PREBUILT:-0}" = 1 ] || cargo build --release
BIN=./target/release/tantivy-bench
OUTDIR=${RESULTS:-../../results}
# Ownership first (bench/fair-store.mjs): the store is checked, then emptied; a store of another live run is refused (exit 3).
STORE=$(FAIR_STORE_PID=$$ node "$PWD/../fair-store.mjs" acquire "$PWD" "$P" "$V") || exit $?
export FAIR_STORE="$STORE"
mkdir -p "$OUTDIR"
"$BIN" ingest "../../data/$P" "$STORE" "$V"
# new process for the queries
"$BIN" query "../../data/$P" "$STORE" "$V" "$P" "$OUTDIR/tantivy-$V-$P.json"
