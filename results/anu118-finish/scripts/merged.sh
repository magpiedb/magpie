#!/bin/bash
# The code after its merge with the main that has our own Tantivy (F160) and with D-U-17: the runs of "now" again, and a full
# disk. usage: merged.sh <commit>
. "$(dirname "$0")/lib.sh"
"$J/build.sh" merged "$1" 2>&1 | tail -1
for r in 1 2 3; do for s in small heavy real-swe-smith small-tail heavy-tail small-both; do one "m$r-merged-$s" merged "$s"; done; done
NEW=merged "$J/full-disk.sh" > $O/full-disk.txt 2>&1; cat $O/full-disk.txt
# A write log of 0.5 GB in 1 GB of memory: the upgrade, and the older server that only opens the same store.
NEW=merged "$J/containers.sh" 1G small-tail 1500M small-tail
rm -rf $W/run; cp -a --reflink=always $W/old-small-tail $W/run; cold
systemd-run --quiet --scope -p MemoryMax=1G -p MemorySwapMax=0 timeout 120 "$B/server14" --dir $W/run --no-ui --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 > /dev/null 2> $O/open-1G.log
echo "the older server opens the store with the long write log in 1 GB: exit $? (124: it runs)" | tee $O/open-1G.txt
for s in small heavy real-swe-smith; do auto "auto-merged-$s" merged "$s"; done
for r in 1 2; do KEEP=$((r == 2)) one "m$r-merged-scale12m" merged scale12m; done
cd $R && "$B/scale15" run --query-only --spans 12000000 --span-bytes 5000 --store $W/run --name run --max-rss-gb 40 --threads 16 --conc-secs 5 --out $O/check-scale12m-merged.json > $O/check-scale12m-merged.log 2>&1 || echo "the check of the large store failed"
auto auto-merged-scale12m merged scale12m
echo MERGED DONE
