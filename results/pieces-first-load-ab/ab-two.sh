#!/bin/zsh
# Timed A/B of two builds, in turns, for pieces off and on. usage: ab-two.sh <out dir> <rounds> <data set>...
# A = $WTA (written as p0), B = $WTB (written as p1). Results: <out>/off/r<n>-p<0|1> and <out>/on/..., so sum.py reads each mode ("off" column = A, "on" column = B).
OUT=$1; R=$2; shift 2
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk FAIR_PREBUILT=1
mkdir -p $OUT
for r in $(seq 1 $R); do
  for ds in "$@"; do
    for mode in off on; do
      [ $mode = on ] && P=1 || P=0
      if [ $((r % 2)) = 1 ]; then sides=(0 1); else sides=(1 0); fi
      for s in $sides; do
        [ $s = 0 ] && W=$WTA || W=$WTB
        pmset -g batt | grep -q "AC Power" || { echo "on battery: stop" >> $OUT/log.txt; exit 3; }
        d=$OUT/$mode/r$r-p$s; mkdir -p $d
        echo "$(date +%T) start r$r $ds $mode side=$s load=$(sysctl -n vm.loadavg)" >> $OUT/log.txt
        (cd $W && CARGO_TARGET_DIR=$W/target-bench PIECES=$P RESULTS=$d bench/magpie/run.sh $ds zstd9-b1048576 > $d/$ds.out 2>&1) || { echo "FAILED r$r $ds $mode side=$s" >> $OUT/log.txt; exit 1; }
        echo "$(date +%T) done  r$r $ds $mode side=$s load=$(sysctl -n vm.loadavg)" >> $OUT/log.txt
      done
    done
  done
done
echo "ALL DONE" >> $OUT/log.txt
