#!/bin/zsh
# The lossless set together, one real load each (pieces on): norms off + range fields as columns (scratch build,
# experiment.patch) + zstd 19 in 1 MiB blocks (bench variant zstd19-b1048576) ; then one segment per index (merge_one
# on the store itself, after its parts). The answers: Q1..Q8 on the store with pieces off of the same settings.
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
export BIN=$TMPD/exp2-bench LIB=$TMPD/exp2-tests MAGPIE_EXP_RANGE_COLUMNS=1 MAGPIE_EXP_NO_NORMS=1
for P in small real-wildchat; do
  for M in on off; do
    results/disk-nonrepeat/load.sh combo $P $M zstd19-b1048576
    S=$TMPD/index/combo-$P-$M
    if [ $M = off ]; then
      MAGPIE_BENCH_PIECES=0 MAGPIE_BENCH_RUNS=1 $BIN query data/$P $S zstd19-b1048576 $P $TMPD/combo-$P-off-result.json > $TMPD/combo-$P-off-query.txt 2>&1
      echo "$(date +%T) query combo $P off rc=$?" >> $TMPD/log.txt
    fi
    DISK_STORE=$S $LIB disk::merge_one --ignored --exact > $TMPD/combo-one-$P-$M-merge.txt 2>&1
    echo "$(date +%T) merge_one combo $P $M rc=$?" >> $TMPD/log.txt
    DISK_STORE=$S DISK_DATA=$PWD/data/$P/spans.ndjson DISK_OUT=$PWD/results/disk-nonrepeat/parts-combo-one-segment-$P-$M.json $LIB disk::parts --ignored --exact > $TMPD/combo-one-$P-$M-parts.txt 2>&1
    echo "$(date +%T) parts combo one $P $M rc=$?" >> $TMPD/log.txt
    rm -rf $S
  done
done
echo COMBO-DONE
