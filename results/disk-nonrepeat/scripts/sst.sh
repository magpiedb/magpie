#!/bin/zsh
# Magpie built with Tantivy's `quickwit` feature (word lists as sstable): bytes, and the answers with pieces off.
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
export BIN=$TMPD/sst-bench LIB=$TMPD/sst-tests
for P in small real-wildchat; do
  for M in off on; do results/disk-nonrepeat/load.sh sstable $P $M; done
  MAGPIE_BENCH_PIECES=0 MAGPIE_BENCH_RUNS=1 $BIN query data/$P $TMPD/index/sstable-$P-off zstd9-b1048576 $P $TMPD/sstable-$P-off-result.json > $TMPD/sstable-$P-off-query.txt 2>&1
  echo "$(date +%T) query sstable $P off rc=$?" >> $TMPD/log.txt
  if [ $P = small ]; then
    MAGPIE_BENCH_PIECES=0 $BIN extra data/$P $TMPD/index/sstable-$P-off zstd9-b1048576 > $TMPD/sstable-$P-off-extra.txt 2>&1 && \
    MAGPIE_BENCH_PIECES=0 MAGPIE_BENCH_RUNS=1 $BIN query-extra data/$P $TMPD/index/sstable-$P-off zstd9-b1048576 $P $TMPD/sstable-$P-off-result.json >> $TMPD/sstable-$P-off-query.txt 2>&1
    echo "$(date +%T) extra sstable $P off rc=$?" >> $TMPD/log.txt
  fi
  rm -rf $TMPD/index/sstable-$P-*
done
echo SST-DONE
