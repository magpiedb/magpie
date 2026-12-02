#!/bin/zsh
# Part 3: the marginal cost loads with the scratch build of results/disk-nonrepeat/experiment.patch.
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
export BIN=/tmp/magpie-exp-target/release/magpie-bench LIB=/tmp/magpie-exp-target/release/deps/magpiedb-10de87ce10be082a
cp $BIN $TMPD/exp-bench; cp $LIB $TMPD/exp-tests; export BIN=$TMPD/exp-bench LIB=$TMPD/exp-tests
q() { # the 8 checks of a store with pieces off (Q1..Q8, each run once; times not used)
  MAGPIE_BENCH_PIECES=0 MAGPIE_BENCH_RUNS=1 $BIN query data/$2 $TMPD/index/$1-$2-off zstd9-b1048576 $2 $TMPD/$1-$2-off-result.json > $TMPD/$1-$2-off-query.txt 2>&1
  echo "$(date +%T) query $1 $2 off rc=$?" >> $TMPD/log.txt
}
for P in small real-wildchat; do
  for M in off on; do results/disk-nonrepeat/load.sh scratch $P $M; done; q scratch $P
  for M in off on; do MAGPIE_EXP_NO_NORMS=1 results/disk-nonrepeat/load.sh nonorms $P $M; done; MAGPIE_EXP_NO_NORMS=1 q nonorms $P
  for M in off on; do MAGPIE_EXP_NO_PREVIEWS=1 results/disk-nonrepeat/load.sh noprev $P $M; done
  rm -rf $TMPD/index/scratch-$P-* $TMPD/index/nonorms-$P-* $TMPD/index/noprev-$P-*
done
echo EXP-DONE
