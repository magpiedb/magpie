#!/bin/sh
# usage: bench/magpie/pieces1d-time.sh <data set> [full-history]
# The timed run of ANU-72 step 1d on one data set. Run it alone on a quiet machine, on AC power (AGENTS.md, rule 2).
# 1. Builds the index of step 1d and the control (today) without the counted queries (`stay keep no-count`).
# 2. `magpie-bench pieces-time` on them: each needle on the control with the queries of today and on the index of
#    step 1d with its search (`Mode::STAY`: one word from the lists of the span's own text and of the words
#    fields; a phrase as the plain phrase query and, next to it, the search of the pointers).
#    -> results/pieces-time-1d-<data set>[-full-history].json
# 3. Deletes the indexes (they hold the text of the data).
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir>. WORK=<dir> (default
# /tmp/anu72-1d/time). TIME_OPTS="runs=7" for more options of pieces-time. Exit 1 on a wrong answer.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
OUT=${RESULTS:-$(cd ../../results && pwd)}
export WORK=${WORK:-/tmp/anu72-1d/time}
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
RESULTS="$WORK/build-reports" ./pieces1d.sh "$@" keep no-count || STATUS=1
# shellcheck disable=SC2086
"$BIN" pieces-time "$WORK/$NAME" "$OUT/pieces-time-1d-$NAME.json" ${TIME_OPTS:-} || STATUS=1
rm -rf "$WORK/$NAME" "$WORK/build-reports"
exit $STATUS
