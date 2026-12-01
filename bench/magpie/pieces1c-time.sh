#!/bin/sh
# usage: bench/magpie/pieces1c-time.sh <data set> [full-history]
# The timed run of ANU-72 step 1c on one data set. Run it alone on a quiet machine, on AC power (AGENTS.md, rule 2).
# 1. Builds the indexes of the runs in RUNS (default "all repeat25"; `all` must be first) with the words fields,
#    without the counted queries.
# 2. `magpie-bench pieces-time` on each index in three modes: the search of step 1b, W, W with the first filter.
#    -> results/pieces-time-1c-<data set>[-full-history]-<run>-<1b|w|w-filter>.json
#    (`all` + `1b` is step 1b as it is; `repeat25` + `1b` is R alone; `repeat25` + `w` is W+R.)
# 3. Deletes the indexes (they hold the text of the data).
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir>. WORK=<dir> (default
# /tmp/anu72-1c/time). TIME_OPTS="runs=7" for more options of pieces-time. Exit 1 on a wrong answer.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
OUT=${RESULTS:-$(cd ../../results && pwd)}
export WORK=${WORK:-/tmp/anu72-1c/time}
export RUNS=${RUNS:-all repeat25}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
if command -v pmset >/dev/null && ! pmset -g batt | grep -q "AC Power"; then
  echo "not on AC power: no timed run (AGENTS.md, rule 2)"
  exit 2
fi
cargo build --release -p magpie-bench
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
export BIN
NAME=$P
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; esac
done
mkdir -p "$WORK/build-reports"
STATUS=0
RESULTS="$WORK/build-reports" ./pieces1c.sh "$@" keep no-count || STATUS=1
for R in $RUNS; do
  for M in "1b:" "w:words" "w-filter:words filter"; do
    # shellcheck disable=SC2086
    "$BIN" pieces-time "$WORK/$NAME-$R" "$OUT/pieces-time-1c-$NAME-$R-${M%%:*}.json" ${M#*:} ${TIME_OPTS:-} || STATUS=1
  done
done
for R in $RUNS; do rm -rf "$WORK/$NAME-$R"; done
rm -rf "$WORK/build-reports"
exit $STATUS
