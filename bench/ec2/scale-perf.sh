#!/bin/bash
# Profiles of a running load of bench/scale at given span counts (ANU-89): bench/ec2/scale-perf.sh <label> <log> <spans>...
# Started by `aws.sh start` as a systemd unit, as root, next to a `scale-ab.sh load` unit. It follows the progress
# lines of the load's log (`[ 123s] spans N ...`, one per 10 s). At each span count it records, on the whole
# process of the load: 60 s of samples with no call graph (perf -F 499, the leaf functions by thread) and 60 s with
# call graphs (DWARF unwinding, -F 49), and one `top -H` look at the threads. The text reports of a point are made
# right after its records, at the lowest CPU and disk priority (one core of the machine; the load uses about a third
# of 32), so that a load that never ends still leaves them. PACK (a command, for example `magpie-pack-out <bucket>
# <run> light`) runs after the reports of each point: the reports reach the bucket during the run. Output:
# /mnt/nvme/out/perf-<label>-<spans>*. The notes say at what span counts each record and its reports began and ended:
# the commits of those minutes are not quiet.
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
low() { if command -v ionice > /dev/null; then nice -n 19 ionice -c 3 "$@"; else nice -n 19 "$@"; fi; }   # no ionice on macOS (the test)
spans_now() { grep -aoE '^\[ *[0-9]+s\] spans +[0-9]+' "$log" | tail -1 | awk '{print $NF}'; }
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
  note "$at: records done at $(spans_now) spans"
  low perf report -i "$f-flat.data" --stdio --no-children --sort pid,sym --percent-limit 0.3 > "$f-flat-by-thread.txt" 2> /dev/null
  low perf report -i "$f-flat.data" --stdio --no-children --sort sym --percent-limit 0.2 > "$f-flat.txt" 2> /dev/null
  low perf report -i "$f-dwarf.data" --stdio --children --sort sym --percent-limit 1 -G > "$f-dwarf-callers.txt" 2> /dev/null
  low perf report -i "$f-dwarf.data" --stdio --no-children --sort pid,sym --percent-limit 0.5 -g caller,0.5,callee --max-stack 40 > "$f-dwarf-by-thread.txt" 2> /dev/null
  # the samples of each record and the processes they hit (0 samples, or only `time`: nothing of the load recorded)
  for k in flat dwarf; do echo "$k: $(low perf report -i "$f-$k.data" --stdio --no-children -g none --sort comm 2> /dev/null | grep -m1 '^# Samples')"; done > "$f-samples.txt"
  low perf report -i "$f-flat.data" --stdio --no-children -g none --sort comm 2> /dev/null | grep -E '^ +[0-9.]+%' > "$f-flat-by-process.txt"
  note "$at: reports done at $(spans_now) spans: $(ls -1 "$f"-*.txt | wc -l) files"
  if [ -n "${PACK:-}" ]; then low $PACK >> "$O/perf-$label.notes" 2>&1 && note "$at: packed" || note "$at: the pack FAILED"; fi
done
while kill -0 "$pid" 2> /dev/null; do sleep 10; done
note "load ended"
note "done"
