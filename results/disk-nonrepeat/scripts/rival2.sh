#!/bin/zsh
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
for P in small real-wildchat; do
  rm -rf $TMPD/rival-$P
  DISK_DATA=$PWD/data/$P/spans.ndjson DISK_WORK=$TMPD/rival-$P DISK_OUT=$PWD/results/disk-nonrepeat/rival-quickwit-mapping-$P.json $TMPD/magpiedb-tests3 disk::rival --ignored --exact > $TMPD/rival-$P.txt 2>&1
  echo "$(date +%T) rival fst $P rc=$?" >> $TMPD/log.txt; rm -rf $TMPD/rival-$P
  DISK_DATA=$PWD/data/$P/spans.ndjson DISK_WORK=$TMPD/rival-$P DISK_OUT=$PWD/results/disk-nonrepeat/rival-quickwit-mapping-sstable-$P.json /tmp/magpie-sstable-target/release/sstable-rival > $TMPD/rival-sstable-$P.txt 2>&1
  echo "$(date +%T) rival sstable $P rc=$?" >> $TMPD/log.txt; rm -rf $TMPD/rival-$P
done
echo RIVAL2-DONE
