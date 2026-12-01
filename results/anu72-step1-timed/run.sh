#!/bin/zsh
# ANU-72 build step 1 (schema 10, nothing cut): timed back to back with the code before it (010ccec). Two rounds.
# AC power and a quiet machine only.
NEW=/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5
OLD=/tmp/old-010
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
export PATH=/Users/anuragojha/.nvm/versions/node/v24.11.0/bin:$PATH
LOG=/tmp/f56/run.log
one() { # root, tag, profile, [live]
  if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
  local out=/tmp/f56/round$R/$2; mkdir -p $out
  echo "$(date +%T) START r$R $2 $3 $4 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && RESULTS=$out bench/magpie/run.sh $3 zstd9-b1048576 $4) > $out/$3-$4.out 2>&1; echo "$(date +%T) END rc=$? r$R $2 $3 $4" >> $LOG
}
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)" >> $LOG
for R in 1 2; do
  for p in heavy small real-swe-smith real-wildchat; do one $OLD old $p; one $NEW new $p; done
  one $OLD old small live; one $NEW new small live
done
find $NEW/bench/magpie/index $OLD/bench/magpie/index -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
