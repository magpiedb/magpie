#!/bin/zsh
# Does a dictionary add on top of zstd 19? Span blocks of 1 MiB, levels 9 and 19, a dictionary of 1 MiB (pieces on).
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat; LIB=$TMPD/magpiedb-tests4
for P in small real-wildchat; do
  W=$TMPD/docs19-$P; rm -rf $W
  DISK_STORE=$TMPD/index/base-$P-on DISK_WORK=$W $LIB disk::docs --ignored --exact > $TMPD/docs19-$P.txt 2>&1
  /tmp/magpie-dict-venv/bin/python -I results/disk-nonrepeat/dict.py $W $PWD/results/disk-nonrepeat/dict-level19-$P-on.json $P-on-level19 9,19 1048576 > $TMPD/dict19-$P.txt 2>&1
  echo "$(date +%T) dict19 $P rc=$?" >> $TMPD/log.txt; rm -rf $W
done
echo DICT19-DONE
