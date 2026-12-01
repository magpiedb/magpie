#!/bin/sh
# usage: bench/magpie/pieces1c.sh <data set> [full-history] [keep] [more options of `magpie-bench pieces`]
# ANU-72 step 1c on one data set: W (the words of the texts kept as pieces also on the span, with span ids only)
# and R (a long text is kept as pieces only when a share of it is a repeat). Bytes and counts, no times.
# Four runs, each with the words fields in its index, zstd 3 and 16,384-byte blocks:
#   all        every text of 256 bytes or more is kept as pieces (step 1b)
#   repeat25, repeat50, repeat75    R with that share
# Each run counts three configs on its index: `new` (step 1b as it is), `w`, `w+filter` (query.rs, CONFIGS_1C).
# A result file also has the bytes without the words fields, and with zstd 9 and 1,048,576-byte blocks (the stored
# documents written again, not a second index).
#   -> results/pieces-1c-<data set>[-full-history]-<run>.json
# The control index (today) is built once, by `all`; the other runs use it (`today=`).
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir> for runs that are not
# results. WORK=<dir> for the throw-away indexes (default /tmp/anu72-1c/work); they are deleted at the end.
# RUNS="all repeat50" for some of the runs (`all` must come first). With `keep` the indexes stay in
# $WORK/<data set>[-full-history]-<run> for `magpie-bench pieces-time`; the work folder of `all` must then stay
# next to the others (they link to its control). They hold the text of the data: delete them when done.
# Exit 1 when a check fails (a text whose words change with the cut, a wrong answer).
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
shift
OUT=${RESULTS:-../../results}
WORK=${WORK:-/tmp/anu72-1c/work}
DATA=${DATA:-../../data}
RUNS=${RUNS:-all repeat25 repeat50 repeat75}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
BIN=${BIN:-}
if [ -z "$BIN" ]; then
  cargo build --release -p magpie-bench
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
NAME=$P
KEEP=
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; keep) KEEP=1 ;; esac
done
mkdir -p "$OUT" "$WORK"
STATUS=0
for R in $RUNS; do
  case "$R" in
    all) MORE="keep" ;;
    repeat*) MORE="repeat=0.${R#repeat} today=$WORK/$NAME-all/today" ;;
    *) echo "unknown run $R"; exit 2 ;;
  esac
  # shellcheck disable=SC2086
  "$BIN" pieces "$DATA/$P/spans.ndjson" "$WORK/$NAME-$R" "$OUT/pieces-1c-$NAME-$R.json" zstd=3 block=16384 "name=$NAME" words $MORE "$@" || STATUS=1
done
if [ -z "$KEEP" ]; then
  for R in $RUNS; do rm -rf "$WORK/$NAME-$R"; done
fi
exit $STATUS
