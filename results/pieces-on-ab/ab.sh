#!/bin/zsh
# Timed A/B: pieces off against on, in turns. usage: ab.sh <out dir> <rounds> <data set>...
# Stops on battery. Writes the load of the machine next to each run. Wrong answer = run.sh exits 1 = stop.
OUT=$1; R=$2; shift 2
cd "$(dirname "$0")/../.." || exit 2
export FAIR_PREBUILT=1   # build first: cargo build --release -p magpie-bench
mkdir -p $OUT
for r in $(seq 1 $R); do
  for ds in "$@"; do
    if [ $((r % 2)) = 1 ]; then sides=(0 1); else sides=(1 0); fi
    for p in $sides; do
      [ "${ALLOW_BATTERY:-0}" = 1 ] || pmset -g batt | grep -q "AC Power" || { echo "on battery: stop" >> $OUT/log.txt; exit 3; }
      d=$OUT/r$r-p$p; mkdir -p $d
      echo "$(date +%T) start r$r $ds pieces=$p load=$(sysctl -n vm.loadavg)" >> $OUT/log.txt
      PIECES=$p RESULTS=$d bench/magpie/run.sh $ds zstd9-b1048576 > $d/$ds.out 2>&1 || { echo "FAILED r$r $ds p$p" >> $OUT/log.txt; exit 1; }
      echo "$(date +%T) done  r$r $ds pieces=$p load=$(sysctl -n vm.loadavg)" >> $OUT/log.txt
    done
  done
done
echo "ALL DONE" >> $OUT/log.txt
