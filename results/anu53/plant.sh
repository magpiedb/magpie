#!/bin/sh
# The planted bugs of ANU-53 (docs/FINDINGS.md F-anu53): each one changes one place of crates/core/src/group.rs
# (results/anu53/plant.py), runs crates/core/tests/group_sums.rs, and puts the file back. A plant that the test
# does not catch prints "exit 0". Run from anywhere: results/anu53/plant.sh [plant ...] (default: all 7).
cd "$(dirname "$0")/../.." || exit 2
keep=$(mktemp)
cp crates/core/src/group.rs "$keep"
trap 'cp "$keep" crates/core/src/group.rs; rm -f "$keep"' EXIT INT TERM
for p in ${*:-tie_order merge_drops_b none_first cut_by_index missing_last ords_unsorted}; do
  python3 results/anu53/plant.py "$p" || { echo "$p: the plant does not apply"; cp "$keep" crates/core/src/group.rs; continue; }
  cargo test --release -p magpiedb --test group_sums -- --test-threads=2 > "$keep.log" 2>&1
  code=$?
  cp "$keep" crates/core/src/group.rs
  echo "$p: exit $code; $(grep -E '^test result' "$keep.log" | head -2 | tr '\n' ' ')"
done
rm -f "$keep.log"
