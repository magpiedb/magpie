#!/bin/bash
# stop-load.sh <label>: SIGKILL to the plan's unit if the 1 B load is still loading (owner budget). Not when every span
# is written (the last progress line says 1,000,000,000 spans: the load is in its last commit, its close or its checks).
L=/mnt/nvme/out/scale-1b-1k-4ac8f753dcdd.log N=/mnt/nvme/out/scale-run-4ac8f753dcdd.notes
last=$(grep -E '^\[' $L | tail -n1 | sed -E 's/^\[ *[0-9]+s\] spans +([0-9]+).*/\1/')
if grep -q "ingest done" $L || [ "${last:-0}" -ge 1000000000 ]; then echo "$(date -u +%FT%TZ) $1 UTC: every span was written (last line $last), not stopped" >> $N
else echo "$(date -u +%FT%TZ) $1 UTC: the 1 B load is stopped (SIGKILL to its unit), at $(grep -E '^\[' $L | tail -n1)" >> $N
  systemctl kill -s KILL --kill-whom=all plan-4ac8f753dcdd.service; fi
