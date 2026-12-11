#!/bin/bash
# Profiles of a running load of bench/scale at given span counts (ANU-89): bench/ec2/scale-perf.sh <label> <log> <spans>...
# Started by `aws.sh start` as a systemd unit, as root, next to a `scale-ab.sh load` unit. It follows the progress
# lines of the load's log (`[ 123s] spans N ...`, one per 10 s). At each span count it records, on the whole
# process of the load: 60 s of samples with no call graph (perf -F 499, the leaf functions by thread) and 60 s with
# call graphs (DWARF unwinding, -F 49), and one `top -H` look at the threads. The reports are made only after the
# load has ended (they cost CPU), niced. Output: /mnt/nvme/out/perf-<label>-<spans>*.
set -uo pipefail
label=$1 log=$2; shift 2
O=${SCALE_PERF_OUT:-/mnt/nvme/out}  # another folder only for bench/ec2/test-scale-perf.sh
note() { echo "$(date -u +%FT%TZ) $*" >> "$O/perf-$label.notes"; }
command -v perf > /dev/null || dnf install -y -q perf || { note "no perf"; exit 2; }
pid=""
# By the process name (the name of the binary), not the command line: `scale-ab.sh` starts the load under
# `/usr/bin/time -v`, whose command line holds `magpie-scale-<sha> run` too, and it is the older process. Picked by
# the command line, every profile of 2026-12-11 recorded `time` (0 samples). bench/ec2/test-scale-perf.sh
for i in $(seq 1 600); do pid=$(pgrep -n '^magpie-scale-'); [ -n "$pid" ] && break; sleep 2; done
[ -n "$pid" ] || { note "no load process"; exit 2; }
note "load pid $pid; profiles at $*"
done_at=()
for at in "$@"; do
  while kill -0 "$pid" 2> /dev/null; do
    n=$(grep -aoE '^\[ *[0-9]+s\] spans +[0-9]+' "$log" | tail -1 | awk '{print $NF}')
    [ -n "$n" ] && [ "$n" -ge "$at" ] && break
    sleep 5
  done
  kill -0 "$pid" 2> /dev/null || { note "the load ended before $at spans"; break; }
  f=$O/perf-$label-$at
  note "$at: start at $n spans"
  top -H -b -n 1 -p "$pid" | head -60 > "$f-top.txt"
  perf record -q -F 499 -p "$pid" -o "$f-flat.data" -- sleep 60 2> "$f-flat.err"
  perf record -q -F 49 --call-graph dwarf,16384 -p "$pid" -o "$f-dwarf.data" -- sleep 60 2> "$f-dwarf.err"
  n2=$(grep -aoE '^\[ *[0-9]+s\] spans +[0-9]+' "$log" | tail -1 | awk '{print $NF}')
  note "$at: done at $n2 spans"
  done_at+=("$at")
done
while kill -0 "$pid" 2> /dev/null; do sleep 10; done
note "load ended; reports"
for at in "${done_at[@]}"; do
  f=$O/perf-$label-$at
  nice -n 19 perf report -i "$f-flat.data" --stdio --no-children --sort tid,sym --percent-limit 0.3 > "$f-flat-by-thread.txt" 2> /dev/null
  nice -n 19 perf report -i "$f-flat.data" --stdio --no-children --sort sym --percent-limit 0.2 > "$f-flat.txt" 2> /dev/null
  nice -n 19 perf report -i "$f-dwarf.data" --stdio --children --sort sym --percent-limit 1 -G > "$f-dwarf-callers.txt" 2> /dev/null
  nice -n 19 perf report -i "$f-dwarf.data" --stdio --no-children --sort tid,sym --percent-limit 0.5 -g caller,0.5,callee --max-stack 40 > "$f-dwarf-by-thread.txt" 2> /dev/null
  note "$at: reports $(ls -1 "$f"-*.txt | wc -l) files"
done
note "done"
