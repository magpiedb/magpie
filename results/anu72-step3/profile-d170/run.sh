#!/bin/zsh
# profile one load: $1 = set, $2 = on|off
cd /Users/anuragojha/.t3/worktrees/magpie/t3-55d1deb8
P=0; [ $2 = on ] && P=1
S=/tmp/prof/index/$1-$2; rm -rf $S; mkdir -p /tmp/prof/index
MAGPIE_BENCH_PIECES=$P /tmp/prof/magpie-bench ingest data/$1 $S zstd9-b1048576 > /tmp/prof/$1-$2-ingest.txt 2>&1 &
PID=$!
sample $PID 400 1 -mayDie -file /tmp/prof/$1-$2.sample.txt > /tmp/prof/$1-$2.sample.log 2>&1 &
SPID=$!
wait $PID; echo "ingest rc=$?"
wait $SPID; echo "sample rc=$?"
rm -rf $S
grep -o '"ingest_seconds":[0-9.]*' /tmp/prof/$1-$2-ingest.txt
