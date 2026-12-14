#!/bin/bash
# Queries on the store after its merges, old rule against new rule, pieces off: the same build reads both stores, in turns.
# Waits for AC power and a quiet machine by itself.
D=<work folder>; W=$D/q; mkdir -p $W
OLD=<work folder of main>/bench; NEW=$D/bench
DATA=<data sets>; V=zstd9-b1048576
quiet() { until pmset -g batt | head -1 | grep -q "AC Power" && [ "$(sysctl -n vm.loadavg | awk '{print ($2<3)?1:0}')" = 1 ]; do sleep 60; done; }
until grep -q "^finished" $D/run.out; do sleep 30; done
echo "waits for AC and quiet $(date)"
for s in small real-wildchat heavy; do
  quiet
  for side in old new; do B=$NEW; [ $side = old ] && B=$OLD
    MAGPIE_BENCH_PIECES=0 $B ingest $DATA/$s $W/$s-$side $V > /dev/null && $B merge $W/$s-$side $V; done
  for r in 1 2 3 4 5; do for side in old new; do quiet; $NEW query $DATA/$s $W/$s-$side $V $s $W/$s-$side-$r.json > $W/$s-$side-$r.out || echo "BAD $s $side $r"; done; done
  for r in 1 2 3 4 5; do for side in old new; do [ -f $DATA/$s/truth-extra.json ] && { quiet; $NEW query-extra $DATA/$s $W/$s-$side $V $s $W/$s-$side-x$r.json > $W/$s-$side-x$r.out || echo "BAD extra $s $side $r"; }; done; done
  rm -rf $W/$s-old $W/$s-new; echo "done $s $(date)"
done
echo finished
