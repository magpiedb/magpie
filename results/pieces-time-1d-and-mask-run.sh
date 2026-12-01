#!/bin/zsh
# Timed, on AC power with nothing else running: (1) ANU-72 step 1d against today's index, 7 data sets;
# (2) ANU-46: the cost of a 10-rule mask policy on loads, back to back with no policy.
cd /Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5 || exit 2
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
L=/tmp/f54/run.log; O1=/tmp/f54/pieces; O2=/tmp/f54/mask; mkdir -p $O1 $O2
ac() { pmset -g batt | grep -q "AC Power" || { echo "$(date +%T) STOP: not on AC power" >> $L; exit 9; } }
echo "$(date) start; code $(git rev-parse --short HEAD)" >> $L
for d in heavy small real-swe-smith real-wildchat real-lmcache-new real-lmcache; do
  ac; echo "$(date +%T) START 1d $d load=$(sysctl -n vm.loadavg)" >> $L
  RESULTS=$O1 bench/magpie/pieces1d-time.sh $d > $O1/$d.out 2>&1; echo "$(date +%T) END rc=$? 1d $d" >> $L
done
ac; echo "$(date +%T) START 1d full-history load=$(sysctl -n vm.loadavg)" >> $L
RESULTS=$O1 bench/magpie/pieces1d-time.sh real-swe-smith full-history > $O1/fh.out 2>&1; echo "$(date +%T) END rc=$? 1d full-history" >> $L
M=bench/magpie/mask-10-rules.json
one() { # round, profile, mask(0/1), live?
  ac; local dir=$O2/r$1/$( [ $3 = 1 ] && echo mask || echo plain ); mkdir -p $dir
  echo "$(date +%T) START mask r$1 $2 mask=$3 $4 load=$(sysctl -n vm.loadavg)" >> $L
  if [ $3 = 1 ]; then MASK=$M RESULTS=$dir bench/magpie/run.sh $2 zstd9-b1048576 $4 > $dir/$2-$4.out 2>&1
  else RESULTS=$dir bench/magpie/run.sh $2 zstd9-b1048576 $4 > $dir/$2-$4.out 2>&1; fi
  echo "$(date +%T) END rc=$? mask r$1 $2 mask=$3 $4" >> $L
}
for r in 1 2; do
  for p in small heavy real-swe-smith real-wildchat; do one $r $p 0; one $r $p 1; done
  one $r small 0 live; one $r small 1 live
done
echo "$(date +%T) ALL DONE" >> $L
