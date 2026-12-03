#!/bin/zsh
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat; LIB=$TMPD/magpiedb-tests2
log() { echo "$(date +%T) $*" >> $TMPD/log.txt; }
for P in small real-wildchat; do
  rm -rf $TMPD/rival-$P
  DISK_DATA=$PWD/data/$P/spans.ndjson DISK_WORK=$TMPD/rival-$P DISK_OUT=$PWD/results/disk-nonrepeat/rival-quickwit-mapping-$P.json $LIB disk::rival --ignored --exact > $TMPD/rival-$P.txt 2>&1
  log "rival $P rc=$?"; rm -rf $TMPD/rival-$P
done
for P in small real-wildchat; do for M in on off; do
  W=$TMPD/docs-$P-$M; rm -rf $W
  DISK_STORE=$TMPD/index/base-$P-$M DISK_WORK=$W $LIB disk::docs --ignored --exact > $TMPD/docs-$P-$M.txt 2>&1
  log "docs $P $M rc=$?"
  /tmp/magpie-dict-venv/bin/python -I results/disk-nonrepeat/dict.py $W $PWD/results/disk-nonrepeat/dict-$P-$M.json $P-$M > $TMPD/dict-$P-$M.txt 2>&1
  log "dict $P $M rc=$?"; rm -rf $W
done; done
echo RIVAL-DICT-DONE
