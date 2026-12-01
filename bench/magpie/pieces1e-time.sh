#!/bin/sh
# usage: bench/magpie/pieces1e-time.sh <data set> [full-history]
# The timed run of ANU-72 step 1e on one data set. Run it alone on a quiet machine, on AC power (AGENTS.md, rule 2).
# 1. Builds the index of step 1e (step 1d with stitches) and the control (today) without the counted queries
#    (`stay stitch=8 keep no-count`).
# 2. `magpie-bench pieces-time ... search=1e` on them: each needle on the control with the queries of today and on
#    the index with the search of step 1e (one word as step 1d; a phrase by bench/magpie/src/pieces/one.rs).
#    -> results/pieces-time-1e-<data set>[-full-history].json
# 3. The same needles with the search of step 1d on the SAME index, back to back (the search of step 1d does not
#    read the stitches), so that the two searches have the "today" of one session:
#    -> results/pieces-time-1e-<data set>[-full-history]-search-1d.json      (SEARCH_1D=0: not run)
# 4. Deletes the indexes (they hold the text of the data).
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir>. WORK=<dir> (default
# /tmp/anu72-1e/time). TIME_OPTS="runs=7" for more options of pieces-time. Exit 1 on a wrong answer.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
OUT=${RESULTS:-$(cd ../../results && pwd)}
export WORK=${WORK:-/tmp/anu72-1e/time}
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
RESULTS="$WORK/build-reports" ./pieces1e.sh "$@" keep no-count || STATUS=1
# shellcheck disable=SC2086
"$BIN" pieces-time "$WORK/$NAME" "$OUT/pieces-time-1e-$NAME.json" search=1e ${TIME_OPTS:-} || STATUS=1
if [ "${SEARCH_1D:-1}" != 0 ]; then
  # shellcheck disable=SC2086
  "$BIN" pieces-time "$WORK/$NAME" "$OUT/pieces-time-1e-$NAME-search-1d.json" search=1d ${TIME_OPTS:-} || STATUS=1
fi
rm -rf "$WORK/$NAME" "$WORK/build-reports"
exit $STATUS
