#!/bin/zsh
# What one segment per index does to the bytes (Quickwit's run on small had one split): disk::merge_one on a COPY.
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat; LIB=$TMPD/magpiedb-tests2
for P in small real-wildchat; do for M in on off; do
  C=$TMPD/index/one-$P-$M; rm -rf $C; cp -R $TMPD/index/base-$P-$M $C
  DISK_STORE=$C $LIB disk::merge_one --ignored --exact > $TMPD/one-$P-$M-merge.txt 2>&1; rc=$?
  echo "$(date +%T) merge_one $P $M rc=$rc" >> $TMPD/log.txt
  DISK_STORE=$C DISK_DATA=$PWD/data/$P/spans.ndjson DISK_OUT=$PWD/results/disk-nonrepeat/parts-one-segment-$P-$M.json $LIB disk::parts --ignored --exact > $TMPD/one-$P-$M-parts.txt 2>&1
  echo "$(date +%T) parts one $P $M rc=$?" >> $TMPD/log.txt
  rm -rf $C
done; done
echo MERGE-DONE
