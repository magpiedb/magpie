#!/bin/zsh
# ANU-72 build step 3, gate 1 (schema 11 and helpers): the timed run. NOT RUN YET when this was written.
# A quiet machine on AC power only: no build, no test, no other agent (AGENTS.md rule 2). About 2 hours.
#
#   results/anu72-step3/timed.sh <NEW> <OLD>
#     NEW   a checkout of this branch (both test switches are off: every store of the product)
#     OLD   a checkout of `main` at 5220396:   git worktree add /tmp/old-5220396 5220396
#   Each checkout needs the data sets in its `data/` folder (a link to one copy is enough: ln -s <data> data):
#   small, heavy, real-swe-smith, real-wildchat.
#
# The rule of the gate (docs/DESIGN-PIECES.md section 13, gate 1): this branch against `main`, no load and no query
# more than 5% slower. `small` first, 5 rounds back to back (a ratio of two medians moves by 5 to 15% from round to
# round for a query under 1 ms, F56: read the best run of each round too), then 3 rounds of `heavy`, 2 of the two
# real data sets and of the live scenario.
# What can cost time in this gate: four more fields in the schema (empty in every document), and one more check of
# a text query (the guard of the gap). The scan search is behind a switch that is off.
#
# Result files: /tmp/f60/round<R>/<old|new>/magpie[-live]-zstd9-b1048576-<profile>.json. Compare `ingest_seconds`,
# `extra.extra_seconds` and each `queries.*` (the median of the 7 warm runs, and the best of them). Every run stops
# with exit 1 on a wrong answer: read the END lines of /tmp/f60/run.log before any time.
NEW=${1:?a checkout of this branch}
OLD=${2:?a checkout of main at 5220396}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
unset MAGPIE_TESTING_CUT_TEXTS MAGPIE_TESTING_SCAN_SEARCH CUT
LOG=/tmp/f60/run.log
mkdir -p /tmp/f60
one() { # root, tag, profile, [live]
  if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
  local out=/tmp/f60/round$R/$2; mkdir -p $out
  echo "$(date +%T) START r$R $2 $3 ${4:-} load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && RESULTS=$out bench/magpie/run.sh $3 zstd9-b1048576 ${4:-}) > $out/$3-${4:-load}.out 2>&1; echo "$(date +%T) END rc=$? r$R $2 $3 ${4:-}" >> $LOG
}
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)" >> $LOG
# The builds first, so that no round has a build in it.
for root in $OLD $NEW; do (cd $root && cargo build --release -p magpie-bench) || exit 1; done
for R in 1 2 3 4 5; do one $OLD old small; one $NEW new small; done
for R in 1 2 3; do one $OLD old heavy; one $NEW new heavy; done
for R in 1 2; do
  for p in real-swe-smith real-wildchat; do one $OLD old $p; one $NEW new $p; done
  one $OLD old small live; one $NEW new small live
done
find $NEW/bench/magpie/index $OLD/bench/magpie/index -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
