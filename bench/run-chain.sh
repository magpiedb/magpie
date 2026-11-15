#!/bin/sh
# After the heavy run: second set of engines, then the Tantivy design-risk experiments. One at a time.
cd "$(dirname "$0")/.."
until grep -q ALL-DONE results/run-heavy.log; do sleep 10; done
bench/run-round2.sh
LOG=results/run-deep.log; : > "$LOG"
for e in "io small" "io-sstable small" "groupby small" "fresh small" "io heavy" "io-sstable heavy" "fresh heavy" "groupby heavy"; do
  echo "=== deep $e | start $(date +%T)" >> "$LOG"; bench/tantivy-deep/run.sh $e >> "$LOG" 2>&1; echo "=== exit $? end $(date +%T)" >> "$LOG"
done
echo ALL-DONE >> "$LOG"
