#!/bin/bash
# Where the time goes: the probe build (own timestamps) under a recorder. MODE=
#   sched: the whole machine's sched_switch, sched_waking, sched_wakeup_new: every thread's running, ready and blocked
#          time and who woke it (the waits, "off-CPU"); for the critical path (critical.py);
#   cpu:   499 samples a second of the running threads of the load with their call chains (frame pointers): what a stage
#          is made of (samples.py);
#   both (default): the two at once (samples on the critical path too; it costs more).
# All clocks are CLOCK_MONOTONIC. usage: trace.sh <set> <none|disk> <label> [NAME=value ...]
. /mnt/nvme/job/lib.sh
set=$1 dur=$2 label=$3 mode=${MODE:-both}; shift 3
T=/mnt/nvme/trace/$label
rm -rf "$T"; mkdir -p "$T"
sysctl -q -w kernel.perf_event_paranoid=-1 kernel.kptr_restrict=0 kernel.perf_event_mlock_kb=1048576
S="perf record -q -o $T/sched.data -a -k CLOCK_MONOTONIC -m 16M -e sched:sched_switch -e sched:sched_waking -e sched:sched_wakeup_new --"
C="perf record -q -o $T/cpu.data -k CLOCK_MONOTONIC -F 499 -g --"
case $mode in both) WRAP="$S $C" ;; sched) WRAP=$S ;; cpu) WRAP=$C ;; esac
export WRAP
one "$label" ${PBIN:-probe} "$set" "$dur" PROBE_OUT="$T/stages.tsv" "$@"
[ $mode = cpu ] || perf script -i "$T/sched.data" --ns -F comm,tid,cpu,time,event,trace 2> "$T/sched.err" | gzip -1 > "$T/sched.txt.gz" &
[ $mode = sched ] || perf script -i "$T/cpu.data" --ns -F comm,tid,time,event,ip,sym 2> "$T/cpu.err" | gzip -1 > "$T/cpu.txt.gz" &
wait
grep -ci lost "$T"/*.err
