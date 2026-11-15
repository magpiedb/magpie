#!/bin/sh
# Timed runs, one at a time. usage: bench/run-all.sh <profile>   Log: results/run-<profile>.log
P=${1:?profile}; cd "$(dirname "$0")/.."
LOG=results/run-$P.log; : > "$LOG"
step() { echo "=== $* | start $(date +%T) load $(sysctl -n vm.loadavg)" >> "$LOG"; perl -e 'alarm shift; exec @ARGV' 3600 "$@" >> "$LOG" 2>&1; echo "=== exit $? end $(date +%T)" >> "$LOG"; }
for v in scan mastratext fts; do step node bench/duckdb/run.mjs ingest $P $v; step node bench/duckdb/run.mjs query $P $v; done
for v in default shuffled ordered; do step bench/tantivy/run.sh $P $v; done
step bench/quickwit/run.sh $P default
for v in mastra textindex; do step bench/clickhouse/run.sh $P $v; done
[ "$P" = heavy ] || step bench/mastra-duckdb/run.sh $P api
echo ALL-DONE >> "$LOG"
