#!/bin/sh
# usage: bench/magpie/pieces.sh <data set> [full-history] [more options of `magpie-bench pieces`]
# The design of docs/DESIGN-PIECES.md measured on one data set (ANU-72, step 1), with both doc store settings:
# zstd 3 with 16,384-byte blocks (today), and zstd 9 with 1,048,576-byte blocks. Bytes and counts, no times.
# Writes results/pieces-real-<data set>[-full-history]-zstd<level>-b<block>.json. RESULTS=<absolute dir> for runs
# that are not results. WORK=<dir> for the throw-away indexes (default /tmp/anu72-step1); each is deleted after
# its run. Exit 1 when a check fails (a text whose words change with the cut, a wrong answer).
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
shift
OUT=${RESULTS:-../../results}
WORK=${WORK:-/tmp/anu72-step1}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
cargo build --release -p magpie-bench
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
NAME=$P
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; esac
done
mkdir -p "$OUT" "$WORK"
STATUS=0
for S in "3 16384" "9 1048576"; do
  set -- "$@"
  L=${S% *}
  B=${S#* }
  "$BIN" pieces "../../data/$P/spans.ndjson" "$WORK/$NAME-zstd$L" "$OUT/pieces-real-$NAME-zstd$L-b$B.json" "zstd=$L" "block=$B" "name=$NAME" "$@" || STATUS=1
  rm -rf "$WORK/$NAME-zstd$L"
done
exit $STATUS
