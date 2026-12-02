#!/bin/zsh
# ANU-72 change 3b-2 (the pointer writer): the timed LOADS, pieces ON against OFF, one build, back to back.
# The design (docs/DESIGN-PIECES.md, change 3b-2, "Measured" and "Stop rules"): the load of `small`, `heavy` and
# `real-lmcache` and the peak memory of each. Stop rule: a load (no upsert) more than 20% slower, or peak memory more
# than 25% up, with pieces on: find the cause before gate 3c.
# A quiet machine on AC power only: no build, no test, no other agent (AGENTS.md rule 2).
#
#   results/anu72-step3/timed-3b2.sh <CHECKOUT>     a checkout of main with change 3b-2, with data/ (a link is enough)
#
# Only the load is timed: `magpie-bench ingest` (open, write every span, commit, close with its merges; then it
# opens the store read-only and asserts the span count). It writes `ingest_seconds` and `peak_rss_bytes` of its own
# process. The first version of this script timed `bench/magpie/run.sh`, which also runs every query 8 times; with
# pieces on a text query reads every span with a pointer until gate 4, so one load of `heavy` ran for more than
# 44 minutes: stopped, and replaced by this one.
# The answers: in round 3, AFTER its timed load (another process, so neither its time nor its peak is in the
# numbers), each store answers Q1..Q8 (and for small/heavy the extra load and Q12..Q23) once
# (MAGPIE_BENCH_RUNS=1, not timed). A wrong answer stops the run.
#
# FAIL CLOSED, as results/anu80/timed.sh: a new run folder /tmp/timed-3b2/run-XXXXXX (first line of the output);
# plan.txt lists every load; the first step that does not exit 0 stops the run with no table; report-3b2.py prints
# the table only when every planned load has START and END rc=0, its ingest file with the right `pieces`, the same
# span count in every load of a data set, and round 3 has every answer ok. Off and on alternate inside a round (the
# order flips each round), and only ratios of one round are compared (F21).
ROOT=${1:?a checkout of main with change 3b-2}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
unset MAGPIE_DURABILITY MASK PIECES CUT MAGPIE_BENCH_PIECES MAGPIE_BENCH_RUNS
HERE=$(cd "$(dirname "$0")" && pwd)
V=zstd9-b1048576
mkdir -p /tmp/timed-3b2 || exit 1
OUT=$(mktemp -d /tmp/timed-3b2/run-XXXXXX) || exit 1
echo "run folder: $OUT"
LOG=$OUT/run.log
stop() { echo "$(date +%T) STOP: $1" >> $LOG; echo "STOP: $1. No table. The run folder: $OUT"; exit 1; }
quiet() { pmset -g batt | grep -q "AC Power" || stop "not on AC power"; }
load() { # mode (off | on), profile
  quiet
  local out=$OUT/round$R/$1/$2
  [ -e $out ] && stop "the folder $out is there already"
  mkdir -p $out
  local p=0; [ $1 = on ] && p=1
  local S=$OUT/index/$2-$1
  rm -rf $S $S.ingest.json; mkdir -p $OUT/index
  echo "$(date +%T) START r$R $1 $2 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  MAGPIE_BENCH_PIECES=$p $BIN ingest $ROOT/data/$2 $S $V > $out/ingest.txt 2>&1
  local rc=$?
  echo "$(date +%T) END rc=$rc r$R $1 $2" >> $LOG
  [ $rc -eq 0 ] || stop "r$R $1 $2 exited with $rc (its output: $out/ingest.txt)"
  cp $S.ingest.json $out/ingest.json || stop "r$R $1 $2: no ingest file"
  if [ $R = 3 ]; then # the answers, after the timed load, not timed
    echo "$(date +%T) CHECK r$R $1 $2" >> $LOG
    MAGPIE_BENCH_PIECES=$p MAGPIE_BENCH_RUNS=1 $BIN query $ROOT/data/$2 $S $V $2 $out/answers.json > $out/answers.txt 2>&1 || stop "r$R $1 $2: the answers are not right ($out/answers.txt)"
    if [ -f $ROOT/data/$2/extra.ndjson ]; then
      MAGPIE_BENCH_PIECES=$p $BIN extra $ROOT/data/$2 $S $V >> $out/answers.txt 2>&1 || stop "r$R $1 $2: the extra load failed"
      MAGPIE_BENCH_PIECES=$p MAGPIE_BENCH_RUNS=1 $BIN query-extra $ROOT/data/$2 $S $V $2 $out/answers.json >> $out/answers.txt 2>&1 || stop "r$R $1 $2: the extra answers are not right"
    fi
    echo "$(date +%T) CHECKED r$R $1 $2" >> $LOG
  fi
  rm -rf $S
}
quiet
echo "$(date) start; checkout $(git -C $ROOT rev-parse --short HEAD)" >> $LOG
for R in 1 2 3; do for p in small heavy real-lmcache; do for m in off on; do echo "$R $m $p"; done; done; done > $OUT/plan.txt
(cd $ROOT && cargo build --release -p magpie-bench) || stop "the build failed"
BIN=$OUT/magpie-bench; cp $ROOT/target/release/magpie-bench $BIN || stop "no binary"
for p in small heavy real-lmcache; do
  [ -f $ROOT/data/$p/q4-ref.ndjson ] || (cd $ROOT/bench/magpie && node ../q4-ref.mjs $p > /dev/null) || stop "no q4-ref for $p"
done
for R in 1 2 3; do
  for p in small heavy real-lmcache; do
    if [ $((R % 2)) = 1 ]; then load off $p; load on $p; else load on $p; load off $p; fi
  done
done
rm -rf $OUT/index
echo "$(date +%T) ALL DONE" >> $LOG
python3 $HERE/report-3b2.py $OUT > $OUT/table.md
rc=$?
cat $OUT/table.md
exit $rc
