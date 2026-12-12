#!/bin/bash
# Runs the steps of /mnt/nvme/queue one at a time, in the order of their names, each alone on the machine (rule 2 of
# AGENTS.md). Log and exit code: /mnt/nvme/out/steps/<name>.log and steps.txt. After each step the results go to the
# bucket (never during a step). A file /mnt/nvme/queue/PAUSE stops the queue before the next step.
Q=/mnt/nvme/queue O=/mnt/nvme/out
mkdir -p $O/steps /mnt/nvme/queue-done
until [ -f /mnt/nvme/setup.done ]; do sleep 2; done
. /mnt/nvme/env.sh
export BENCH
cd /mnt/nvme
while true; do
  s=$(ls $Q | grep -v '^PAUSE$' | head -1)
  if [ -z "$s" ] || [ -f $Q/PAUSE ]; then sleep 2; continue; fi
  mv "$Q/$s" /mnt/nvme/queue-done/
  echo "$(date -u +%FT%TZ) start $s" >> $O/steps.txt
  t=$SECONDS
  bash "/mnt/nvme/queue-done/$s" > "$O/steps/$s.log" 2>&1
  rc=$?
  echo "$(date -u +%FT%TZ) end $s exit $rc after $((SECONDS - t)) s" >> $O/steps.txt
  magpie-pack-out "$BUCKET" "$M" light >> /mnt/nvme/pack.log 2>&1
done
