#!/bin/sh
# Timed runs for the second set of engines, one at a time, small then heavy. Log: results/run-round2.log
cd "$(dirname "$0")/.."
LOG=results/run-round2.log; : > "$LOG"
step() { echo "=== $* | start $(date +%T) load $(sysctl -n vm.loadavg)" >> "$LOG"; perl -e 'alarm shift; exec @ARGV' 3600 "$@" >> "$LOG" 2>&1; echo "=== exit $? end $(date +%T)" >> "$LOG"; }
for P in small heavy; do
  step bench/sqlite/run.sh $P fts5
  step bench/lancedb/run.sh $P default
  step bench/postgres/run.sh $P gin
done
echo ALL-DONE >> "$LOG"
