#!/bin/zsh
# Part 3, second batch: the fields only a range reads, as columns (MAGPIE_EXP_RANGE_COLUMNS=1), alone and with norms off.
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
export BIN=$TMPD/exp2-bench LIB=$TMPD/exp2-tests
q() { # Q1..Q8 of a store with pieces off (each run once; times not used); with x: then the extra load and Q12..Q23
  MAGPIE_BENCH_PIECES=0 MAGPIE_BENCH_RUNS=1 $BIN query data/$2 $TMPD/index/$1-$2-off zstd9-b1048576 $2 $TMPD/$1-$2-off-result.json > $TMPD/$1-$2-off-query.txt 2>&1
  echo "$(date +%T) query $1 $2 off rc=$?" >> $TMPD/log.txt
  if [ "${3:-}" = x ]; then
    MAGPIE_BENCH_PIECES=0 $BIN extra data/$2 $TMPD/index/$1-$2-off zstd9-b1048576 > $TMPD/$1-$2-off-extra.txt 2>&1 && \
    MAGPIE_BENCH_PIECES=0 MAGPIE_BENCH_RUNS=1 $BIN query-extra data/$2 $TMPD/index/$1-$2-off zstd9-b1048576 $2 $TMPD/$1-$2-off-result.json >> $TMPD/$1-$2-off-query.txt 2>&1
    echo "$(date +%T) extra $1 $2 off rc=$?" >> $TMPD/log.txt
  fi
}
for P in small real-wildchat; do
  X=; [ $P = small ] && X=x
  # a control with the scratch build and no switch, for the extra checks on small
  if [ $P = small ]; then results/disk-nonrepeat/load.sh scratch2 $P off; q scratch2 $P x; fi
  for M in off on; do MAGPIE_EXP_RANGE_COLUMNS=1 results/disk-nonrepeat/load.sh rangecol $P $M; done; MAGPIE_EXP_RANGE_COLUMNS=1 q rangecol $P $X
  for M in off on; do MAGPIE_EXP_RANGE_COLUMNS=1 MAGPIE_EXP_NO_NORMS=1 results/disk-nonrepeat/load.sh lossless $P $M; done; MAGPIE_EXP_RANGE_COLUMNS=1 MAGPIE_EXP_NO_NORMS=1 q lossless $P $X
  rm -rf $TMPD/index/scratch2-$P-* $TMPD/index/rangecol-$P-* $TMPD/index/lossless-$P-*
done
echo EXP2-DONE
