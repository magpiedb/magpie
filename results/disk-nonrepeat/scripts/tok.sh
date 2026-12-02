#!/bin/zsh
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
for P in real-wildchat small; do
  rm -rf $TMPD/rivaltok-$P
  DISK_TOKENIZER=magpie DISK_DATA=$PWD/data/$P/spans.ndjson DISK_WORK=$TMPD/rivaltok-$P DISK_OUT=$PWD/results/disk-nonrepeat/rival-quickwit-mapping-magpie-tokenizer-$P.json $TMPD/magpiedb-tests4 disk::rival --ignored --exact > $TMPD/rivaltok-$P.txt 2>&1
  echo "$(date +%T) rival magpie tokenizer $P rc=$?" >> $TMPD/log.txt; rm -rf $TMPD/rivaltok-$P
done
echo TOK-DONE
