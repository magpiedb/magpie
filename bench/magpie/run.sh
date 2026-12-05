#!/usr/bin/env bash
# usage: bench/magpie/run.sh <dev|small|heavy> [lz4|zstd|zstd-cluster|zstd-t4] [live]  (live: zstd | zstd-cluster)
# Not live: ingest, Q1..Q8, then the extra load and Q12..Q23 (bench/SPEC.md). Live, and the real-* profiles: Q1..Q8 only.
# RESULTS=<absolute dir> writes the result file there instead of results/ (for runs that are not results).
# MASK=<mask policy file> (ANU-46): the loads mask with it. The store and the result file then have "-mask" in their
# names (magpie-<variant>-mask-<profile>.json), and the result file holds the counts per rule. The answers are
# checked as always: with a policy that matches nothing in the data they must all hold.
# PIECES=1 (ANU-72): the stores open with the option `pieces` (Options::pieces): a repeated piece of a long text is
# kept once, as a pointer. The store and the result file then have "-pieces" in their names, and the result file says
# `"pieces": true`. The answers are checked as always. (CUT=1, the test switch before it, is gone and is refused.)
set -euo pipefail
[ -z "${CUT:-}" ] || { echo "CUT=1 is gone: use PIECES=1 (Options::pieces)" >&2; exit 2; }
TAG=
# Only the bench binary reads MAGPIE_BENCH_PIECES; set here every time, so the name of a store says what it holds.
# In bench/run-fair.sh the plan's FAIR_PIECES=1 is the switch (PIECES of a shell never reaches a step there).
# 0 or 1, nothing else (gate 6): a typo must never run an "on" side with the option off. The binary refuses too.
P="${PIECES:-${FAIR_PIECES:-0}}"
case "$P" in 0|1) ;; *) echo "PIECES (or FAIR_PIECES) must be 0 or 1, not $P" >&2; exit 2 ;; esac
export MAGPIE_BENCH_PIECES="$P"
if [ "$MAGPIE_BENCH_PIECES" = 1 ]; then
  TAG=-pieces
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
# In bench/run-fair.sh (FAIR_RUNNER=1) the inputs are made and hashed before the first step (its manifest): a harness
# never makes or changes an input there, it stops instead.
if [ $EXTRA = 1 ] && { [ ! -f "../../data/$P/extra.ndjson" ] || ! grep -q '"q22_newest50"' "../../data/$P/truth-extra.json"; }; then
  [ "${FAIR_RUNNER:-0}" = 1 ] && { echo "data/$P/extra.ndjson or truth-extra.json is missing or old: bench/run-fair.sh makes them before its manifest" >&2; exit 2; }
  node ../extra.mjs "$P" "../../data/$P"
fi
# The reference of the Q4 value check (bench/q4-ref.mjs): the data lines of the Q4 traces, checked against the truth.
[ -f "../../data/$P/q4-ref.ndjson" ] || node ../q4-ref.mjs "$P"
# This Mac's default SDK is newer than its linker; use the 26 SDK if present (same as bench/tantivy/run.sh).
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
# bench/run-fair.sh builds before the first step (FAIR_PREBUILT=1): no build between two timed steps.
[ "${FAIR_PREBUILT:-0}" = 1 ] || cargo build --release -p magpie-bench
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
mkdir -p "$OUT"
HERE=$PWD
. "$HERE/../lane.sh"
fair_root_start "$HERE"   # a fresh run root (mktemp); its EXIT trap deletes it, and only it (bench/lane.sh)
STORE=$FAIR_STORE         # the binary refuses a folder that exists: it makes the store
if [ "$MODE" = live ]; then
  "$BIN" live "../../data/$P" "$STORE" "$V"
  fair_rest "$HERE"   # the disk at rest: measured by another process once the load process has exited
  "$BIN" query "../../data/$P" "$STORE" "$V" "$P" "$OUT/magpie-live-$V$TAG-$P.json"
else
  "$BIN" ingest "../../data/$P" "$STORE" "$V"
  fair_rest "$HERE"   # the disk at rest: measured by another process once the load process has exited
  # new process for the queries
  "$BIN" query "../../data/$P" "$STORE" "$V" "$P" "$OUT/magpie-$V$TAG-$P.json"
  if [ $EXTRA = 1 ]; then
    "$BIN" extra "../../data/$P" "$STORE" "$V"
    "$BIN" query-extra "../../data/$P" "$STORE" "$V" "$P" "$OUT/magpie-$V$TAG-$P.json"
  fi
fi
