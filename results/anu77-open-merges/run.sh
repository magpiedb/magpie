#!/bin/sh
# F180: the open test of crates/core/tests/write_memory.rs, N times on 4, 2 and 1 CPUs (taskset). Not timed: counted
# bytes only. Linux (taskset); phys_footprint is 0 there.
#
#   results/anu77-open-merges/run.sh <label> <n> [cpu sets, default "0-3 0-1 0"]
#
# Writes <label>-cpu<count>.txt here. Its first line: HEAD, the git blob of the test file (a scratch diff of this
# folder changes it), whether crates/core/src is as HEAD has it. Then for each run: its exit status and the lines of
# its two children (JSON: the peak that Rust had allocated, counted; what the child reported).
#   before:         the test file of 957ba95a, as it is
#   before-diag:    that file with diag.diff (it reports commits and merge starts, changes nothing else)
#   after:          the test file of this change
#   control-raw-wal, plant-merges, plant-commits: the test file of this change with the diff of that name
# summary.txt: python3 summary.py *-cpu*.txt > summary.txt
set -u
label=$1
n=$2
shift 2
cpus=${*:-0-3 0-1 0}
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
bin=$(cargo test --locked --release -p magpiedb --test write_memory --no-run --message-format=json 2>/dev/null |
    python3 -c 'import json,sys; print([m["executable"] for m in map(json.loads, sys.stdin) if m.get("executable") and m["target"]["name"] == "write_memory"][-1])') || exit 1
for set in $cpus; do
    count=$(taskset -c "$set" nproc)
    out="$here/$label-cpu$count.txt"
    src=$(git diff --quiet HEAD -- crates/core/src && echo clean || echo 'src changed')
    echo "# HEAD $(git rev-parse HEAD) test $(git hash-object crates/core/tests/write_memory.rs) src $src; taskset -c $set ($count CPUs of $(nproc --all))" > "$out"
    i=1
    while [ "$i" -le "$n" ]; do
        log=$(taskset -c "$set" "$bin" the_open_after_a_hard_stop_does_not_hold_the_whole_log --exact --nocapture 2>&1)
        rc=$?
        echo "run $i rc=$rc" >> "$out"
        printf '%s\n' "$log" | grep -oE 'log of .*|the open of .*|merges started.*|[0-9]+ commits: the replay.*|left: .*' >> "$out"
        i=$((i + 1))
    done
done
python3 "$here/summary.py" "$here"/"$label"-cpu*.txt
