#!/bin/zsh
# Schema 12 options (D212, F72): zstd 19 for the span blocks and one segment per index, timed against the default
# (zstd9-b1048576), pieces OFF, one build, back to back. The gates (F71 / the disk brainstorm, "Experiment A"): load
# time at most 1.10 of the default, word/phrase query times at most 1.10 (median of the per-query medians), peak
# memory at most 1.15; and the disk must shrink. A quiet machine on AC power only (AGENTS.md rule 2).
#
#   results/schema12/timed-s12.sh <CHECKOUT>     a checkout of main with schema 12, with data/
#
# Each load is the full `bench/magpie/run.sh <profile> <variant>` (ingest, then every query 8 times, every answer
# checked: exit 1 on a wrong one). `-one` merges each index to one segment after the load: its time is
# `one_segment.merge_seconds`, reported apart and also added to the load. Variants rotate inside a round, the
# order shifts each round. FAIL CLOSED: a new run folder /tmp/timed-s12/run-XXXXXX, plan.txt, the first load that
# does not exit 0 stops the run with no table; report-s12.py prints the table only when every planned load has
# START and END rc=0 and exactly one result file with every answer ok.
ROOT=${1:?a checkout of main with schema 12}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
unset MAGPIE_DURABILITY MASK PIECES CUT MAGPIE_BENCH_PIECES MAGPIE_BENCH_RUNS
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p /tmp/timed-s12 || exit 1
OUT=$(mktemp -d /tmp/timed-s12/run-XXXXXX) || exit 1
echo "run folder: $OUT"
LOG=$OUT/run.log
stop() { echo "$(date +%T) STOP: $1" >> $LOG; echo "STOP: $1. No table. The run folder: $OUT"; exit 1; }
quiet() { pmset -g batt | grep -q "AC Power" || stop "not on AC power"; }
VARIANTS=(zstd9-b1048576 zstd19-b1048576 zstd19-b1048576-one)
load() { # variant, profile
  quiet
  local out=$OUT/round$R/$1/$2
  [ -e $out ] && stop "the folder $out is there already"
  mkdir -p $out
  echo "$(date +%T) START r$R $1 $2 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $ROOT && RESULTS=$out bench/magpie/run.sh $2 $1) > $out/$2.out 2>&1
  local rc=$?
  echo "$(date +%T) END rc=$rc r$R $1 $2" >> $LOG
  [ $rc -eq 0 ] || stop "r$R $1 $2 exited with $rc (its output: $out/$2.out)"
}
quiet
echo "$(date) start; checkout $(git -C $ROOT rev-parse --short HEAD)" >> $LOG
for R in 1 2 3; do for p in small heavy real-wildchat; do for v in $VARIANTS; do echo "$R $v $p"; done; done; done > $OUT/plan.txt
(cd $ROOT && cargo build --release -p magpie-bench) || stop "the build failed"
for p in small heavy real-wildchat; do
  [ -f $ROOT/data/$p/q4-ref.ndjson ] || (cd $ROOT/bench/magpie && node ../q4-ref.mjs $p > /dev/null) || stop "no q4-ref for $p"
done
for R in 1 2 3; do
  for p in small heavy real-wildchat; do
    order=(${VARIANTS[@]:$((R-1))} ${VARIANTS[@]:0:$((R-1))})
    for v in $order; do load $v $p; done
  done
done
find $ROOT/bench/magpie/index -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
python3 $HERE/report-s12.py $OUT > $OUT/table.md
rc=$?
cat $OUT/table.md
exit $rc
