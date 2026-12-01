#!/bin/zsh
# ANU-71: timed runs, back to back: the code before (fbd84a2, default settings) and the code of main with three
# doc store settings. Two rounds. AC power and a quiet machine only.
NEW=/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5
OLD=/tmp/old-fbd
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
export PATH=/Users/anuragojha/.nvm/versions/node/v24.11.0/bin:$PATH
LOG=/tmp/anu71-timed/run.log
PROFILES=(heavy small real-swe-smith real-wildchat)
one() { # root, tag, profile, variant, [live]
  if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
  local out=/tmp/anu71-timed/round$R/$2; mkdir -p $out
  echo "$(date +%T) START r$R $2 $3 $4 $5 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && RESULTS=$out bench/magpie/run.sh $3 $4 $5) > $out/$3-$4-$5.out 2>&1; echo "$(date +%T) END rc=$? r$R $2 $3 $4 $5" >> $LOG
}
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)" >> $LOG
for R in 1 2; do
  for p in $PROFILES; do
    one $OLD old $p zstd
    one $NEW new $p zstd
    one $NEW new $p zstd3-b262144
    one $NEW new $p zstd9-b1048576
  done
  one $OLD old small zstd live
  one $NEW new small zstd live
  one $NEW new small zstd3-b262144 live
  one $NEW new small zstd9-b1048576 live
done
rm -rf $NEW/bench/magpie/index $OLD/bench/magpie/index
echo "$(date +%T) ALL DONE" >> $LOG
