#!/bin/sh
# Timed runs for the third set of engines, one at a time, small then heavy. Log: results/run-round3.log
cd "$(dirname "$0")/.."
LOG=results/run-round3.log; : > "$LOG"
step() { echo "=== $* | start $(date +%T) load $(sysctl -n vm.loadavg)" >> "$LOG"; perl -e 'alarm shift; exec @ARGV' 5400 "$@" >> "$LOG" 2>&1; echo "=== exit $? end $(date +%T)" >> "$LOG"; }
for P in small heavy; do
  step bench/paradedb/run.sh $P bm25
  step bench/greptimedb/run.sh $P fulltext
  step bench/elasticsearch/run.sh $P default
  step bench/doris/run.sh $P inverted
  step bench/openobserve/run.sh $P fts
done
echo ALL-DONE >> "$LOG"
