#!/bin/sh
# usage: bench/magpie/pieces1b.sh <data set> [full-history] [keep] [more options of `magpie-bench pieces`]
# ANU-72 step 1b on one data set. Bytes and counts, no times.
#   1. zstd 3, 16,384-byte blocks (today): both indexes, every check, the counted queries in each config
#      -> results/pieces-1b-<data set>[-full-history]-zstd3-b16384.json
#   2. zstd 9, 1,048,576-byte blocks: the pieces index only, for its bytes (`sizes-only`)
#      -> results/pieces-1b-<data set>[-full-history]-zstd9-b1048576.json
# RESULTS=<absolute dir> for runs that are not results. WORK=<dir> for the throw-away indexes (default
# /tmp/anu72-step1b). With `keep`, the indexes of run 1 stay in $WORK/<data set>[-full-history], for
# `magpie-bench pieces-time` and `pieces-count`. Exit 1 when a check fails.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
shift
OUT=${RESULTS:-../../results}
WORK=${WORK:-/tmp/anu72-step1b}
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
"$BIN" pieces "../../data/$P/spans.ndjson" "$WORK/$NAME" "$OUT/pieces-1b-$NAME-zstd3-b16384.json" zstd=3 block=16384 "name=$NAME" "$@" || STATUS=1
SIZES=
for o in "$@"; do
  case "$o" in keep) ;; *) SIZES="$SIZES $o" ;; esac
done
# shellcheck disable=SC2086
"$BIN" pieces "../../data/$P/spans.ndjson" "$WORK/$NAME-zstd9" "$OUT/pieces-1b-$NAME-zstd9-b1048576.json" zstd=9 block=1048576 "name=$NAME" sizes-only $SIZES || STATUS=1
exit $STATUS
