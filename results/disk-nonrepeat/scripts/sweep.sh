#!/bin/zsh
# Experiment A, the level and block sweep: disk::recompress on the four baseline stores, in two halves (memory).
cd "$(dirname "$0")/../../.."
TMPD=/tmp/magpie-disk-nonrepeat
A=8:1000000,9:1048576,12:1048576,15:1048576,9:2097152,12:2097152,15:2097152,9:4194304,12:4194304,15:4194304,3:16384,9:16384
B=19:1048576,22:1048576,19:2097152,22:2097152,19:4194304,22:4194304,19:16384
for P in small real-wildchat; do for M in on off; do for H in a b; do
  [ $H = a ] && T=$A || T=$B
  echo "$(date +%T) START sweep $P $M $H" >> $TMPD/log.txt
  DISK_STORE=$TMPD/index/base-$P-$M DISK_TRIES=$T DISK_OUT=$PWD/results/disk-nonrepeat/sweep-$P-$M-$H.json $TMPD/magpiedb-tests disk::recompress --ignored --exact > $TMPD/sweep-$P-$M-$H.txt 2>&1
  echo "$(date +%T) sweep $P $M $H rc=$?" >> $TMPD/log.txt
done; done; done
echo SWEEP-DONE
