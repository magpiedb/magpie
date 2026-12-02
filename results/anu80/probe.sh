#!/bin/zsh
# probe.sh <tag> [VAR=value ...]: one load of heavy with the scratch bench (allocation counter), vmmap every 6 s.
# BIN: the scratch bench (a build of scratch.diff). OUT: the folder of the outputs.
tag=$1; shift
out=${OUT:-/tmp/anu80/probe}/$tag; mkdir -p $out
cd /tmp/anu80-scratch/bench/magpie
env "$@" MAGPIE_PROBE=$out/timeline.txt ${BIN:-/tmp/anu80-scratch/target/release/magpie-bench} ingest ../../data/${SET:-heavy} index/probe-$tag zstd9-b1048576 > $out/ingest.out 2> $out/ingest.err &
pid=$!
i=0
while kill -0 $pid 2>/dev/null; do
  sleep 6
  i=$((i+1))
  kill -0 $pid 2>/dev/null && vmmap -summary $pid > $out/vmmap-$i.txt 2>&1
done
wait $pid; echo "rc=$?" >> $out/ingest.out
rm -rf index/probe-$tag index/probe-$tag.ingest.json
# the line of the timeline with the most resident memory, and with the most live heap
python3 - $out/timeline.txt <<'PY'
import sys,re
rows=[l for l in open(sys.argv[1]) if 'res=' in l]
g=lambda l,k:int(re.search(k+r'=(\d+)',l).group(1))
print("samples",len(rows))
print("max resident :",max(rows,key=lambda l:g(l,'res')).strip())
print("max footprint:",max(rows,key=lambda l:g(l,'foot')).strip())
print("max live heap:",max(rows,key=lambda l:g(l,'live')).strip())
PY
cat $out/ingest.err; cut -c1-330 $out/ingest.out
