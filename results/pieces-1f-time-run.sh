#!/bin/zsh
# The timed run of ANU-72 step 1f against today's index, 7 data sets, one after the other.
# Run it from the repo root, on AC power, with nothing else running (AGENTS.md, rule 2):
#   DATA=<dir with the data sets> results/pieces-1f-time-run.sh
# For each data set (bench/magpie/pieces1f-time.sh), in one session:
#   - the index of step 1f and its control; the search of step 1f with a clock
#       -> results/pieces-1f-time-<data set>.json
#   - on the same indexes: one word and letters inside a word, the queries of steps 1d and 1e and those of step 1f
#       -> results/pieces-1f-words-<data set>.json
#   - the index of step 1e (a stitch of 8 positions for every seam) and its control; the search of step 1e
#       -> results/pieces-1f-time-<data set>-index-1e.json
# Then: node bench/magpie/pieces-time-table.mjs 1f > results/pieces-1f-time-TABLES.md
# The order of the runs and the load of the machine go to results/pieces-1f-time-run.log.
# About an hour. The work folders (/tmp/anu72-1f/time) hold the text of the data: the script deletes them.
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
export DATA=${DATA:-$PWD/data}
L=$PWD/results/pieces-1f-time-run.log
ac() { pmset -g batt | grep -q "AC Power" || { echo "$(date +%T) STOP: not on AC power" >> $L; exit 9; } }
echo "$(date) start; code $(git rev-parse --short HEAD)" >> $L
for d in heavy small real-swe-smith real-wildchat real-lmcache-new real-lmcache; do
  ac; echo "$(date +%T) START 1f $d load=$(sysctl -n vm.loadavg)" >> $L
  bench/magpie/pieces1f-time.sh $d > /tmp/pieces-1f-time-$d.out 2>&1; echo "$(date +%T) END rc=$? 1f $d" >> $L
done
ac; echo "$(date +%T) START 1f full-history load=$(sysctl -n vm.loadavg)" >> $L
bench/magpie/pieces1f-time.sh real-swe-smith full-history > /tmp/pieces-1f-time-fh.out 2>&1; echo "$(date +%T) END rc=$? 1f full-history" >> $L
node bench/magpie/pieces-time-table.mjs 1f > results/pieces-1f-time-TABLES.md
echo "$(date +%T) ALL DONE" >> $L
