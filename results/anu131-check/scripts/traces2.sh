#!/bin/bash
# The traced loads again, one recorder at a time (each must change the load by less than 5%): the critical path comes
# from the `sched` run, what a stage is made of from the `cpu` run.
. /mnt/nvme/job/lib.sh
J=/mnt/nvme/job
run() { # <set> <durability> <label> [NAME=value ...]
  local set=$1 dur=$2 l=$3; shift 3
  MODE=cpu bash $J/trace.sh $set $dur $l-cpu "$@" | head -1 | cut -c1-200
  MODE=sched bash $J/trace.sh $set $dur $l-sched "$@" | head -1 | cut -c1-200
  (cd $J && T=/mnt/nvme/trace && python3 samples.py $T/$l-cpu "$O/samples-$l-cpu.json" > "$O/samples-$l-cpu.txt" && python3 critical.py $T/$l-sched "$O/critical-$l-sched.json" > "$O/critical-$l-sched.txt" \
    && cp "$O/samples-$l-cpu.json" $T/$l-sched/samples.json && python3 replay.py $T/$l-sched "$O/replay-$l-sched.json" > "$O/replay-$l-sched.txt"; mkdir -p $O/stages; gzip -c $T/$l-sched/stages.tsv > $O/stages/$l-sched.tsv.gz; cp $T/$l-sched/path.tsv.gz $O/stages/$l-sched.path.tsv.gz) 2> "$O/analysis-$l-sched.err"
}
if [ $# -gt 0 ]; then run "$@"; exit; fi
for s in small real-wildchat heavy; do run $s none $s-none; done
run small disk small-disk
echo done > "$O/traces2.done"
