#!/bin/bash
# The traced loads: for each set the probe build alone (what the timestamps cost), then under both recorders; then the analysis.
. /mnt/nvme/job/lib.sh
J=/mnt/nvme/job
run() { # <set> <durability> <label>
  one probe-$3 probe $1 $2 PROBE_OUT=/mnt/nvme/trace/probe-$3.tsv
  bash $J/trace.sh $1 $2 $3 | head -1 | cut -c1-200
  (cd $J && python3 critical.py /mnt/nvme/trace/$3 "$O/critical-$3.json" > "$O/critical-$3.txt" && python3 samples.py /mnt/nvme/trace/$3 "$O/samples-$3.json" > "$O/samples-$3.txt" \
    && cp "$O/samples-$3.json" /mnt/nvme/trace/$3/samples.json && python3 replay.py /mnt/nvme/trace/$3 "$O/replay-$3.json" > "$O/replay-$3.txt") 2> "$O/analysis-$3.err"
}
mkdir -p /mnt/nvme/trace
run small none small-none
run real-wildchat none real-wildchat-none
run heavy none heavy-none
run small disk small-disk
echo done > "$O/traces.done"
