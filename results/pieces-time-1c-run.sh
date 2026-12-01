#!/bin/zsh
# ANU-72 step 1c: timed searches, every long text as pieces, three modes (1b, W, W with the filter). AC power, quiet machine.
cd /Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5 || exit 2
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk RUNS=all RESULTS=/tmp/anu72-1c-time/out
L=/tmp/anu72-1c-time/run.log; mkdir -p $RESULTS
echo "$(date) start; code $(git rev-parse --short HEAD)" >> $L
for d in heavy small real-swe-smith real-wildchat real-lmcache real-lmcache-new; do
  echo "$(date +%T) START $d load=$(sysctl -n vm.loadavg) power=$(pmset -g batt | head -1)" >> $L
  bench/magpie/pieces1c-time.sh $d > $RESULTS/$d.out 2>&1; echo "$(date +%T) END rc=$? $d" >> $L
done
echo "$(date +%T) START full-history load=$(sysctl -n vm.loadavg)" >> $L
bench/magpie/pieces1c-time.sh real-swe-smith full-history > $RESULTS/fh.out 2>&1; echo "$(date +%T) END rc=$? full-history" >> $L
echo "$(date +%T) ALL DONE" >> $L
