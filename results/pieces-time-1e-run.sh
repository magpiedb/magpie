#!/bin/zsh
# The timed run of ANU-72 step 1e against today's index, 7 data sets, one after the other.
# Run it from the repo root, on AC power, with nothing else running (AGENTS.md, rule 2):
#   DATA=<dir with the data sets> results/pieces-time-1e-run.sh
# For each data set it builds the index of step 1e and the control, then times (a) the search of step 1e and
# (b) the search of step 1d on the same index, back to back:
#   results/pieces-time-1e-<data set>.json, results/pieces-time-1e-<data set>-search-1d.json
# Then: node bench/magpie/pieces-time-table.mjs 1e > results/pieces-time-1e-TABLES.md
# The order of the runs and the load of the machine go to results/pieces-time-1e-run.log.
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
export DATA=${DATA:-$PWD/data}
L=$PWD/results/pieces-time-1e-run.log
ac() { pmset -g batt | grep -q "AC Power" || { echo "$(date +%T) STOP: not on AC power" >> $L; exit 9; } }
echo "$(date) start; code $(git rev-parse --short HEAD)" >> $L
for d in heavy small real-swe-smith real-wildchat real-lmcache-new real-lmcache; do
  ac; echo "$(date +%T) START 1e $d load=$(sysctl -n vm.loadavg)" >> $L
  bench/magpie/pieces1e-time.sh $d > /tmp/pieces-time-1e-$d.out 2>&1; echo "$(date +%T) END rc=$? 1e $d" >> $L
done
ac; echo "$(date +%T) START 1e full-history load=$(sysctl -n vm.loadavg)" >> $L
bench/magpie/pieces1e-time.sh real-swe-smith full-history > /tmp/pieces-time-1e-fh.out 2>&1; echo "$(date +%T) END rc=$? 1e full-history" >> $L
node bench/magpie/pieces-time-table.mjs 1e > results/pieces-time-1e-TABLES.md
echo "$(date +%T) ALL DONE" >> $L
