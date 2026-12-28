#!/bin/bash
# The counts of the tables of crates/core/docs/agent-pack-pages.md (ANU-157, gate 4): frames, rows and bytes, no times.
#
#   results/pack-gate4/counts.sh <scratch folder>
#
# AFTER: tests/pack_pages.rs of this tree. BEFORE: the same tests on the code of gate 3 (fee30b08) with before.patch,
# which adds the counters and no other change, in a worktree with a target folder of its own; there the tests only
# count (PACK_PAGES_ONLY_COUNT=1). It writes before.txt and after.txt next to this file.
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
scratch=${1:?a scratch folder}
mkdir -p "$scratch"
if [ ! -d "$scratch/before" ]; then
  git -C "$here" worktree add --detach "$scratch/before" fee30b08
  git -C "$scratch/before" apply "$here/results/pack-gate4/before.patch"
fi
cp "$here/crates/core/tests/pack_pages.rs" "$scratch/before/crates/core/tests/"
run() { # folder, target, more arguments
  (cd "$1" && cargo test --release -p magpiedb --features test-next-format --target-dir "$2" --test pack_pages -- --test-threads=1 --nocapture "${@:3}" 2>/dev/null) |
    sed 's/^test [a-z_0-9]* \.\.\. //' | grep -E '^(\||limit|pages |test result)' | sed 's/; finished in .*//'
}
PACK_PAGES_ONLY_COUNT=1 run "$scratch/before" "$scratch/target-before" --skip never_hold --skip longest_ago --skip of_the_control > "$here/results/pack-gate4/before.txt" &
run "$here" "$here/target/test-feature-test-next-format" > "$here/results/pack-gate4/after.txt"
wait
tail -n 1 "$here/results/pack-gate4/before.txt" "$here/results/pack-gate4/after.txt"
