#!/bin/zsh
# Waits for AC power, then: the timed run of build step 2, then the timed run of bench step 1f. One after the other.
M=/tmp/f58/master.log
NEW=/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5
export PATH=/Users/anuragojha/.nvm/versions/node/v24.11.0/bin:$PATH
echo "$(date) waiting for AC power" >> $M
until pmset -g batt | grep -q "AC Power"; do sleep 20; done
echo "$(date) on AC power; 60 s to settle" >> $M
sleep 60
echo "$(date) START step 2 timed; load=$(sysctl -n vm.loadavg)" >> $M
/bin/zsh $NEW/results/anu72-step2/timed.sh $NEW /tmp/old-7e3904b /tmp/old-010ccec >> /tmp/f58/timed.out 2>&1
echo "$(date) END step 2 timed rc=$?" >> $M
echo "$(date) START step 1f timed; load=$(sysctl -n vm.loadavg)" >> $M
(cd $NEW && DATA=$NEW/data /bin/zsh results/pieces-1f-time-run.sh) >> /tmp/f58/timed-1f.out 2>&1
echo "$(date) END step 1f timed rc=$?" >> $M
echo "MASTER_DONE" >> $M
