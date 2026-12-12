#!/bin/bash
# Where the time of Magpie's load goes: profile.sh <engine> <data> (as bench.py). The engine runs the build with frame
# pointers and line tables (the same commit). 60 s of samples after 60 s of load: by thread, by function, with callers,
# the CPU of each thread, and the disk. Its store and result have `profile` in the name.
# Runs as a step of queue.sh. The load of this step is not a result.
set -uo pipefail
e=$1 d=$2
f=$OUT/profile-$(echo "$e-$d" | tr -c 'a-zA-Z0-9\n' '-')
export MAGPIE=$W/bin/magpie-server-perf
$BENCH load "${e/@/+profile@}" "$d" --drop 1 > "$f-load.txt" 2>&1 &
for i in $(seq 1 200); do pid=$(pgrep -n -x 'magpie-server-p'); [ -n "$pid" ] && break; sleep 0.2; done
sleep 60
echo "pid found: ${pid:-none}"
top -H -b -d 10 -n 2 -p "$pid" | awk '/^top/ {n++} n == 2' | head -45 > "$f-top.txt"
iostat -x -m 10 2 > "$f-iostat.txt" &
perf record -q -F 499 -g -p "$pid" -o "$W/tmp/perf.data" -- sleep 60 2> "$f-record.txt"
r() { perf report -i "$W/tmp/perf.data" --stdio "$@" 2> /dev/null; }
r --no-children -g none --sort comm --percent-limit 0.3 > "$f-by-thread.txt"
r --no-children -g none --sort comm,sym --percent-limit 0.3 > "$f-by-thread-and-function.txt"
r --no-children -g none --sort sym --percent-limit 0.3 > "$f-by-function.txt"
r --children -g none --sort sym --percent-limit 1 > "$f-with-callees.txt"
rm -f "$W/tmp/perf.data"
wait
tail -2 "$f-load.txt"
