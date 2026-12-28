#!/bin/bash
# The reviewer's tests: review/run.sh <scratch folder> [more words for `cargo test`, for example `-- --nocapture`]
# Makes a worktree of HEAD in the scratch folder, copies review/tests/*.rs into its crates/core/tests, and runs them.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); scratch=$1; shift
mkdir -p "$scratch"
[ -d "$scratch/wt" ] || git -C "$here" worktree add --detach "$scratch/wt" HEAD >/dev/null
cp "$here"/review/tests/*.rs "$scratch/wt/crates/core/tests/"
cd "$scratch/wt"
tests=$(cd "$here/review/tests" && ls ./*.rs | sed 's|./\(.*\)\.rs|--test \1|')
CARGO_TARGET_DIR="$scratch/target" cargo test --release --no-fail-fast -p magpiedb --features "${FEATURES:-test-next-format}" $tests "$@"
