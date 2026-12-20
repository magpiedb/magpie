#!/bin/sh
# ANU-77, F178: the memory of the write path, before and after the fix. Not timed: counts and memory only.
#
#   results/anu77-write-memory/run.sh before   # with the code of before the fix
#   results/anu77-write-memory/run.sh after
#
# Writes <label>-<test>.txt here: the output of each test of crates/core/tests/write_memory.rs, with the lines of
# its children (JSON: the bytes that Rust had allocated at most, counted, and the phys_footprint of the child).
# `nolargecache`: the open test again with MallocLargeCache=0 (macOS keeps no freed large block, F64).
set -u
label=$1
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
export SDKROOT=${SDKROOT:-/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk} CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
nice -n 15 cargo test --release -p magpiedb --test write_memory --no-run || exit 1
bin=$(ls -t target/release/deps/write_memory-* | grep -v '\.d$' | head -1)
run() {
    out=$1
    shift
    { echo "# $(git rev-parse HEAD) $(git diff --quiet HEAD -- crates/core/src && echo clean || echo 'src changed'); $(pmset -g batt 2>/dev/null | head -1)"; nice -n 15 "$bin" "$@" --exact --test-threads=1 --nocapture 2>&1; } > "$here/$label-$out.txt"
}
run error-counts an_error_text_counts_for_the_commit_by_size
run open the_open_after_a_hard_stop_does_not_hold_the_whole_log
MallocLargeCache=0 run open-nolargecache the_open_after_a_hard_stop_does_not_hold_the_whole_log
run error-memory an_error_text_takes_the_memory_of_an_input --ignored
grep -h '{"' "$here/$label"-*.txt
