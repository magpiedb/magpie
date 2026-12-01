#!/bin/sh
# usage: bench/magpie/pieces1f-time.sh <data set> [full-history]
# The timed run of ANU-72 step 1f on one data set. Run it alone on a quiet machine, on AC power (AGENTS.md, rule 2).
# 1. Builds the index of step 1f and the control (today) without the counted queries (bench/magpie/pieces1f.sh
#    with `keep no-count`).
# 2. `magpie-bench pieces-time ... search=1f` on them: each needle on the control with the queries of today and on
#    the index with the search of step 1f.           -> results/pieces-1f-time-<data set>[-full-history].json
# 3. `magpie-bench pieces-words` on the same indexes: one word and letters inside a word, with the queries of steps
#    1d and 1e and with those of step 1f, back to back. -> results/pieces-1f-words-<data set>[-full-history].json
# 4. The index of step 1e (bench/magpie/pieces1e.sh: a stitch of 8 positions for every seam) with the needles of
#    step 1f too (`kinds-1f`), and the search of step 1e on it, in the same session (the "today" of both runs is
#    then of one session): -> results/pieces-1f-time-<data set>[-full-history]-index-1e.json    (INDEX_1E=0: not run)
# 5. Deletes the indexes (they hold the text of the data).
# The result files have sums for each kind of needle (`no-rows`).
# DATA=<dir with <data set>/spans.ndjson> (default ../../data). RESULTS=<absolute dir>. WORK=<dir> (default
# /tmp/anu72-1f/time). TIME_OPTS="runs=7" for more options of pieces-time (`busy` on a machine that is not quiet:
# the files then say that they are not timed results; STITCH, OWN_UNDER as in pieces1f.sh).
# Exit 1 on a wrong answer.
set -eu
cd "$(dirname "$0")"
P=${1:?data set}
OUT=${RESULTS:-$(cd ../../results && pwd)}
export WORK=${WORK:-/tmp/anu72-1f/time}
SDK26=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
[ -z "${SDKROOT:-}" ] && [ -d "$SDK26" ] && export SDKROOT="$SDK26"
BUSY=
case " ${TIME_OPTS:-} " in *" busy "*) BUSY=busy ;; esac
if [ -z "$BUSY" ] && command -v pmset >/dev/null && ! pmset -g batt | grep -q "AC Power"; then
  echo "not on AC power: no timed run (AGENTS.md, rule 2)"
  exit 2
fi
if [ -z "${BIN:-}" ]; then
  cargo build --release -p magpie-bench
  BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/magpie-bench
fi
export BIN
NAME=$P
for o in "$@"; do
  case "$o" in full-history) NAME=$P-full-history ;; esac
done
PRE=${PREFIX:-pieces-1f}
mkdir -p "$WORK/build-reports"
STATUS=0
RESULTS="$WORK/build-reports" ./pieces1f.sh "$@" keep no-count || STATUS=1
# shellcheck disable=SC2086
"$BIN" pieces-time "$WORK/$NAME" "$OUT/$PRE-time-$NAME.json" search=1f no-rows ${TIME_OPTS:-} || STATUS=1
"$BIN" pieces-words "$WORK/$NAME" "$OUT/$PRE-words-$NAME.json" $BUSY || STATUS=1
rm -rf "$WORK/$NAME"
if [ "${INDEX_1E:-1}" != 0 ]; then
  WORK="$WORK" RESULTS="$WORK/build-reports" STITCH=8 ./pieces1e.sh "$@" keep no-count kinds-1f || STATUS=1
  # shellcheck disable=SC2086
  "$BIN" pieces-time "$WORK/$NAME" "$OUT/$PRE-time-$NAME-index-1e.json" search=1e no-rows ${TIME_OPTS:-} || STATUS=1
  rm -rf "$WORK/$NAME"
fi
rm -rf "$WORK/build-reports"
exit $STATUS
