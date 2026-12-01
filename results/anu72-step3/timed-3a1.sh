#!/bin/zsh
# ANU-72 build step 3, change 3a-1 (references into the write log, the spool): the timed run. NOT RUN YET when this
# was written. A quiet machine on AC power only: no build, no test, no other agent (AGENTS.md rule 2). About 2.5 hours.
#
#   results/anu72-step3/timed-3a1.sh <NEW> <OLD>
#     NEW   a checkout of this branch
#     OLD   a checkout of `main` at 4adb084:   git worktree add /tmp/old-4adb084 4adb084
#   Each checkout needs the data sets in its `data/` folder (a link to one copy is enough: ln -s <data> data):
#   small, heavy.
#
# The rules of the gate (docs/DESIGN-PIECES.md section 13, change 3a-1), this branch against `main`:
#   a load of `small` or `heavy` more than 5% slower, with the cut switch off or on: stop;
#   an import with the spool more than 10% slower: stop and look for a cheaper copy of the pending spans.
#
# What costs time in this change, and where each part shows:
#   switch off                       nothing: a store with no piece keeps no reference and writes no spool. The run
#                                    with the switch off must show no difference (it is the check of that claim).
#   CUT=1, no log (the default of the bench load, Durability::None)
#                                    THE SPOOL: each batch is coded as JSON, span by span with a checksum for each
#                                    span, and written to a file in spool/ (no flush). `main` writes nothing there.
#   CUT=1 MAGPIE_DURABILITY=os       the references in the write log: `main` codes and writes the same record; new
#                                    are the checksum of each span and one small block of memory for each pending span.
#   the import (magpie-server import, --durability none by default), with MAGPIE_TESTING_CUT_TEXTS=1
#                                    the spool again, on the import path (time-ordered batches, a memory limit).
#
# Result files: /tmp/f62/round<R>/<old|new>/<case>/magpie-zstd9-b1048576[-cut]-<profile>.json: compare
# `ingest_seconds` (and `extra.extra_seconds`). The queries are run and checked too (exit 1 on a wrong answer) but
# they are not the subject: this change adds nothing to a read. The import: /tmp/f62/round<R>/<old|new>/import-<case>.txt
# has the `real` seconds of the import of the shuffled export of `small` (`/usr/bin/time -l`), and the import's own
# report (`seconds`). Read the END lines of /tmp/f62/run.log before any time: rc must be 0 everywhere.
# Compare only runs of one round, back to back (F21): the median of the ratios new/old over the rounds, and the best.
NEW=${1:?a checkout of this branch}
OLD=${2:?a checkout of main at 4adb084}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
unset MAGPIE_TESTING_CUT_TEXTS MAGPIE_TESTING_SCAN_SEARCH CUT MAGPIE_DURABILITY
LOG=/tmp/f62/run.log
mkdir -p /tmp/f62
quiet() {
  if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
}
load() { # root, tag, profile, case (off | cut | off-os | cut-os)
  quiet
  local out=/tmp/f62/round$R/$2/$4; mkdir -p $out
  local cut= dur=
  case $4 in cut*) cut=1 ;; esac
  case $4 in *-os) dur=os ;; esac
  echo "$(date +%T) START r$R $2 $3 $4 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && CUT=$cut MAGPIE_DURABILITY=$dur RESULTS=$out bench/magpie/run.sh $3 zstd9-b1048576) > $out/$3.out 2>&1; echo "$(date +%T) END rc=$? r$R $2 $3 $4" >> $LOG
}
import() { # root, tag, case (off | cut)
  quiet
  local out=/tmp/f62/round$R/$2; mkdir -p $out
  local cut=
  [ $3 = cut ] && cut=1
  echo "$(date +%T) START r$R $2 import $3 load=$(sysctl -n vm.loadavg)" >> $LOG
  # The whole proof of the import (its answers are checked: exit 1 on a difference), with its files kept: the time
  # of the import of the shuffled export is in bench/import/index/import.log and import.json.
  (cd $1 && env ${cut:+MAGPIE_TESTING_CUT_TEXTS=1} KEEP=1 RESULTS=$out/import-$3-results bench/import/run.sh small 1024) > $out/import-$3.out 2>&1; local rc=$?
  { grep -E ' real ' $1/bench/import/index/import.log; cat $1/bench/import/index/import.json; echo; ls $1/bench/import/index/imported/spool 2>/dev/null | head -3; } > $out/import-$3.txt 2>&1
  rm -rf $1/bench/import/index
  echo "$(date +%T) END rc=$rc r$R $2 import $3" >> $LOG
}
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)" >> $LOG
# The builds first, so that no round has a build in it.
for root in $OLD $NEW; do (cd $root && cargo build --release -p magpie-bench -p magpie-server -p magpie-scale) || exit 1; done
for R in 1 2 3 4 5; do
  for c in off cut cut-os; do load $OLD old small $c; load $NEW new small $c; done
done
for R in 1 2 3; do
  for c in off cut; do load $OLD old heavy $c; load $NEW new heavy $c; done
  for c in off cut; do import $OLD old $c; import $NEW new $c; done
done
find $NEW/bench/magpie/index $OLD/bench/magpie/index -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
