#!/usr/bin/env bash
# usage: [RESULTS=<absolute dir>] bench/tantivy/run.sh <profile> [default|shuffled|merged1|ordered|fair-lz4|fair-zstd]
# Result: $RESULTS/tantivy-<variant>-<profile>.json (default dir: results/). Exit 1 when an answer is wrong.
set -euo pipefail
cd "$(dirname "$0")"
HERE=$PWD
P=${1:?profile}
V=${2:-default}
# This Mac's default SDK (27.0) is newer than its linker (ld-1267) and the link fails; use the 26 SDK if present.
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
[ -f "../../data/$P/q4-ref.ndjson" ] || node ../q4-ref.mjs "$P"   # the reference of the Q4 value check
# bench/run-fair.sh builds before the first step (FAIR_PREBUILT=1): no build between two timed steps.
[ "${FAIR_PREBUILT:-0}" = 1 ] || cargo build --release
# the target folder cargo used (CARGO_TARGET_DIR when set; bench/magpie/run.sh does the same)
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/tantivy-bench
OUTDIR=${RESULTS:-../../results}
mkdir -p "$OUTDIR"
. "$HERE/../lane.sh"
fair_root_start "$HERE"   # a fresh run root (mktemp); its EXIT trap deletes it, and only it (bench/lane.sh)
"$BIN" ingest "../../data/$P" "$FAIR_STORE" "$V"   # the binary refuses a folder that exists: it makes the store
fair_rest "$HERE"   # the disk at rest: measured by another process once the load process has exited
# new process for the queries
"$BIN" query "../../data/$P" "$FAIR_STORE" "$V" "$P" "$OUTDIR/tantivy-$V-$P.json"
