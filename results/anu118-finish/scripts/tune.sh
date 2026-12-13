#!/bin/bash
# How many threads the walk needs, and the old stores of the real runs: the answers for the query checks (q4-ref), the stores
# that were stopped with a write log, and the large store (12 million spans of 5 KB). usage: tune.sh
. "$(dirname "$0")/lib.sh"
while pgrep -f scripts/first.sh > /dev/null; do sleep 5; done
(cd $R && for s in small heavy real-swe-smith; do node bench/q4-ref.mjs $s > /dev/null || echo "q4-ref $s failed"; done)
for s in small real-swe-smith; do for w in 6 12 16; do one "tune-w$w-$s" new "$s" MAGPIE_UPGRADE_WORKERS=$w; done; done
one tune-w2-real-swe-smith new real-swe-smith MAGPIE_UPGRADE_WORKERS=2
for s in small heavy; do old_store $s tail; done
cd $R
[ -e $W/old-scale12m ] || "$B/scale14" run --spans 12000000 --span-bytes 5000 --store $W/old-scale12m --name old-scale12m --keep --max-rss-gb 40 --threads 16 --out $O/make-scale12m.json > $O/make-scale12m.log 2>&1 || echo "scale failed"
tail -c 600 $O/make-scale12m.log; du -sb $W/old-*
echo TUNE DONE
