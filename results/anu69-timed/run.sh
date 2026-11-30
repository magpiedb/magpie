#!/bin/zsh
# ANU-69: timed runs of the doc store settings, back to back, two rounds. AC power and a quiet machine only.
ROOT=/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5
cd $ROOT || exit 2
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
export PATH=/Users/anuragojha/.nvm/versions/node/v24.11.0/bin:$PATH
LOG=/tmp/anu69-timed/run.log
VARIANTS=(zstd zstd3-b262144 zstd9-b262144 zstd3-b1048576 zstd9-b1048576)
PROFILES=(heavy small real-swe-smith real-wildchat)
echo "$(date) start; code $(git rev-parse --short HEAD)" >> $LOG
for r in 1 2; do
  OUT=/tmp/anu69-timed/round$r; mkdir -p $OUT
  for v in $VARIANTS; do
    for p in $PROFILES; do
      if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
      busy=$(pgrep -f "cargo|rustc|maturin" | wc -l | tr -d ' ')
      echo "$(date +%T) START r$r $p $v load=$(sysctl -n vm.loadavg) builds=$busy" >> $LOG
      RESULTS=$OUT bench/magpie/run.sh $p $v > $OUT/$p-$v.out 2>&1; echo "$(date +%T) END rc=$? r$r $p $v" >> $LOG
    done
    if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
    mkdir -p $OUT/live
    echo "$(date +%T) START r$r small-live $v" >> $LOG
    RESULTS=$OUT/live bench/magpie/run.sh small $v live > $OUT/small-live-$v.out 2>&1; echo "$(date +%T) END rc=$? r$r small-live $v" >> $LOG
  done
done
rm -rf bench/magpie/index
echo "$(date +%T) ALL DONE" >> $LOG
