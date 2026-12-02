#!/bin/zsh
# ANU-80 (a cheaper record of the write log: the bytes of a record in blocks of at most 1 MiB): the timed run.
# NOT RUN YET when this was written. A quiet machine on AC power only: no build, no test, no other agent
# (AGENTS.md rule 2). About 1 hour.
#
#   results/anu80/timed.sh <NEW> <OLD>
#     NEW   a checkout of this branch
#     OLD   a checkout of `main` at 4adb084:   git worktree add /tmp/old-4adb084 4adb084
#   Each checkout needs the data sets in its `data/` folder (a link to one copy is enough: ln -s <data> data):
#   small, heavy.
#
# The cases, each for `small` (5 rounds) and `heavy` (3 rounds), old and new back to back in a round:
#   off-os   the cut switch off, WITH a write log (MAGPIE_DURABILITY=os). Old and new both make a record of each
#            batch and append it. New is the record in blocks: what this change did to every store with a log.
#   cut      CUT=1, no write log. Old makes no record (4adb084 is from before the spool); new writes the spool: a
#            record of each batch, the same code. This is the case of F62 that was 5.3% slower on `heavy`, over the
#            rule of 5% (D110), with a peak of 2.7 GiB against 0.8 GiB.
# NOT a case here: the switch off with no log (no record is made, old or new: F62 has it at 0.98 to 1.00).
#
# FAIL CLOSED (review of ANU-80, finding 2). Each run of this script has a new folder of its own,
# /tmp/anu80-timed/run-XXXXXX (its name is the first line of the output), so no file of an earlier run can be
# read as a result. `plan.txt` there lists every load the run must make. The first load that does not exit 0 STOPS
# the run: the script exits 1 and prints no table. At the end `report.py` reads every planned load: it prints the
# table ONLY when each one has a START and an END with rc=0 in `run.log`, exactly one result file, and every
# answer of the 22 queries (Q1..Q8, Q12..Q23) ok; else it names what is wrong, prints no ratio and exits 1. The
# exit status of this script is the one of the report.
#
# Result files: <run folder>/round<R>/<old|new>/<profile>-<case>/magpie-zstd9-b1048576[-cut]-<profile>.json, with
# `ingest_seconds` and `peak_rss_bytes`. Compare only runs of one round, back to back (F21): the table
# (<run folder>/table.md) has the median of the ratios new/old over the rounds, with the best and the worst.
# The rule (D110): `heavy` with the cut on and no log must not be more than 5% slower than old.
NEW=${1:?a checkout of this branch}
OLD=${2:?a checkout of main at 4adb084}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
unset MAGPIE_TESTING_CUT_TEXTS MAGPIE_TESTING_SCAN_SEARCH MAGPIE_TESTING_RECORD_BLOCK CUT MAGPIE_DURABILITY MASK
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p /tmp/anu80-timed || exit 1
OUT=$(mktemp -d /tmp/anu80-timed/run-XXXXXX) || exit 1
echo "run folder: $OUT"
LOG=$OUT/run.log
stop() { echo "$(date +%T) STOP: $1" >> $LOG; echo "STOP: $1. No table. The run folder: $OUT"; exit 1; }
quiet() {
  pmset -g batt | grep -q "AC Power" || stop "not on AC power"
}
load() { # root, tag, profile, case (off-os | cut)
  quiet
  local out=$OUT/round$R/$2/$3-$4
  [ -e $out ] && stop "the folder $out is there already"
  mkdir -p $out
  local cut= dur=
  case $4 in cut*) cut=1 ;; esac
  case $4 in *-os) dur=os ;; esac
  echo "$(date +%T) START r$R $2 $3 $4 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && CUT=$cut MAGPIE_DURABILITY=$dur RESULTS=$out bench/magpie/run.sh $3 zstd9-b1048576) > $out/$3.out 2>&1
  local rc=$? # first: in `echo "$(date) rc=$?"` the `$?` is the status of `date`, always 0
  echo "$(date +%T) END rc=$rc r$R $2 $3 $4" >> $LOG
  [ $rc -eq 0 ] || stop "r$R $2 $3 $4 exited with $rc (its output: $out/$3.out)"
}
quiet
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)" >> $LOG
# The plan: every load of the run, one line each, `<round> <old|new> <profile> <case>`. The report checks each one.
for R in 1 2 3 4 5; do for c in off-os cut; do for t in old new; do echo "$R $t small $c"; done; done; done > $OUT/plan.txt
for R in 1 2 3; do for c in off-os cut; do for t in old new; do echo "$R $t heavy $c"; done; done; done >> $OUT/plan.txt
# The builds first, so that no round has a build in it.
for root in $OLD $NEW; do (cd $root && cargo build --release -p magpie-bench) || stop "the build in $root failed"; done
for R in 1 2 3 4 5; do
  for c in off-os cut; do load $OLD old small $c; load $NEW new small $c; done
done
for R in 1 2 3; do
  for c in off-os cut; do load $OLD old heavy $c; load $NEW new heavy $c; done
done
find $NEW/bench/magpie/index $OLD/bench/magpie/index -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
python3 $HERE/report.py $OUT > $OUT/table.md
rc=$?
cat $OUT/table.md
exit $rc
