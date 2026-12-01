#!/bin/zsh
# ANU-72 build step 2 (the cut, every piece own; a test switch): the timed runs. NOT RUN YET when this was written.
# A quiet machine on AC power only: no build, no test, no other agent (AGENTS.md rule 2). About 2 hours.
#
#   results/anu72-step2/timed.sh <NEW> <OLD> [<BEFORE-STEP-1>]
#     NEW            a checkout of this branch (the switch is off: every store of the product)
#     OLD            a checkout of `main` at 7e3904b:   git worktree add /tmp/old-7e3904b 7e3904b
#     BEFORE-STEP-1  optional, a checkout of 010ccec (the code before schema 10): F56 asks for Q8 and Q21b on
#                    `heavy` against it too
#   Each checkout needs the data sets in its `data/` folder (a link to one copy is enough: ln -s <data> data):
#   heavy, small, real-swe-smith, real-wildchat.
#
# Part (a), the rule of the step: this branch with the switch OFF against `main`: no load and no query more than
#   5% slower. `heavy` first, 5 rounds (read Q8 and Q21b first: F56 says why), then 2 rounds of the others.
# Part (b), for information: this branch with the switch ON (CUT=1) against the switch off, back to back.
#
# Result files: /tmp/f58/round<R>/<tag>/magpie-zstd9-b1048576[-cut]-<profile>.json. Compare `ingest_seconds`,
# `extra.extra_seconds` and each `queries.*` (the median of the 7 warm runs, and the best of them: a ratio of two
# medians moves by 5 to 15% for a query under 1 ms, F56). Every run stops with exit 1 on a wrong answer: read the
# END lines of /tmp/f58/run.log before any time.
NEW=${1:?a checkout of this branch}
OLD=${2:?a checkout of main at 7e3904b}
BEFORE=${3:-}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
LOG=/tmp/f58/run.log
mkdir -p /tmp/f58
one() { # root, tag, profile, [live]   (CUT=1 in the environment: the switch on)
  if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
  local out=/tmp/f58/round$R/$2; mkdir -p $out
  echo "$(date +%T) START r$R $2 $3 ${4:-} cut=${CUT:-0} load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && CUT=${CUT:-} RESULTS=$out bench/magpie/run.sh $3 zstd9-b1048576 ${4:-}) > $out/$3-${4:-load}.out 2>&1; echo "$(date +%T) END rc=$? r$R $2 $3 ${4:-}" >> $LOG
}
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)${BEFORE:+; before step 1 $(git -C $BEFORE rev-parse --short HEAD)}" >> $LOG
# The builds first, so that no round has a build in it.
for root in $NEW $OLD $BEFORE; do (cd $root && cargo build --release -p magpie-bench) || exit 1; done
# (a) the switch off against main
for R in 1 2 3 4 5; do
  one $OLD old heavy; one $NEW new heavy
  [ -n "$BEFORE" ] && one $BEFORE before-step-1 heavy
done
for R in 1 2; do
  for p in small real-swe-smith real-wildchat; do one $OLD old $p; one $NEW new $p; done
  one $OLD old small live; one $NEW new small live
done
# (b) the switch on against off, this branch
for R in 1 2; do
  for p in heavy small real-swe-smith real-wildchat; do one $NEW off $p; CUT=1 one $NEW cut $p; done
  one $NEW off small live; CUT=1 one $NEW cut small live
done
find $NEW/bench/magpie/index $OLD/bench/magpie/index ${BEFORE:+$BEFORE/bench/magpie/index} -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
