#!/bin/bash
# Gate M, the runs that count: main (the last code of gate N with the parallel load of main) against the new code, in turn,
# every store cold. usage: final.sh [rounds]
. "$(dirname "$0")/lib.sh"
while pgrep -f scripts/tune.sh > /dev/null; do sleep 5; done
for r in $(seq "${1:-3}"); do
  for s in small heavy real-swe-smith small-tail heavy-tail; do
    one "r$r-main-$s" main "$s"; one "r$r-new-$s" new "$s"
  done
done
for s in small heavy real-swe-smith small-tail heavy-tail; do auto "auto-main-$s" main "$s"; auto "auto-new-$s" new "$s"; done
for r in 1 2; do KEEP=$((r == 2)) one "r$r-new-scale12m" new scale12m; done
# The answers of the large store after its upgrade, against the truth of the generator (the last copy was kept).
cd $R && "$B/scale15" run --query-only --spans 12000000 --span-bytes 5000 --store $W/run --name run --max-rss-gb 40 --threads 16 --conc-secs 5 --out $O/check-scale12m.json > $O/check-scale12m.log 2>&1 || echo "the check of the large store failed"
tail -c 400 $O/check-scale12m.log
auto auto-new-scale12m new scale12m
one r1-main-scale12m main scale12m
echo FINAL DONE
