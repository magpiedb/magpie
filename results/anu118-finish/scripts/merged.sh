#!/bin/bash
# The code after its merge with the main that has our own Tantivy (F160) and with D-U-17: the runs of "now" again, and a full
# disk. usage: merged.sh <commit>
. "$(dirname "$0")/lib.sh"
"$J/build.sh" merged "$1" 2>&1 | tail -1
for r in 1 2 3; do for s in small heavy real-swe-smith small-tail heavy-tail small-both; do one "m$r-merged-$s" merged "$s"; done; done
NEW=merged "$J/full-disk.sh" > $O/full-disk.txt 2>&1; cat $O/full-disk.txt
# A write log of 0.5 GB in little memory (the older server on the same store: open-small.sh).
NEW=merged "$J/containers.sh" 1G small-tail 1500M small-tail
for s in small heavy real-swe-smith; do auto "auto-merged-$s" merged "$s"; done
for r in 1 2; do KEEP=$((r == 2)) one "m$r-merged-scale12m" merged scale12m; done
cd $R && "$B/scale15" run --query-only --spans 12000000 --span-bytes 5000 --store $W/run --name run --max-rss-gb 40 --threads 16 --conc-secs 5 --out $O/check-scale12m-merged.json > $O/check-scale12m-merged.log 2>&1 || echo "the check of the large store failed"
auto auto-merged-scale12m merged scale12m
echo MERGED DONE
