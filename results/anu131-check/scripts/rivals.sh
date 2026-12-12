#!/bin/bash
# The fastest rival of F105 per data set, loaded again on this machine with the F105 harness (the machine is faster than
# that of F105, so the old seconds do not compare). Only the load time and the count of right answers are kept.
. /mnt/nvme/job/lib.sh
cd /mnt/nvme/src/f105
for s in small real-wildchat heavy; do
  ONLY="duckdb:fts-art-full tantivy:fair-lz4" RESULTS=/mnt/nvme/rivals bench/run-fair.sh $s nodocker > /mnt/nvme/rivals-$s.log 2>&1; rc=$?
  for v in duckdb-fts-art-full tantivy-fair-lz4; do
    jq -c --arg s $s --arg v $v --arg rc $rc '{set: $s, engine: $v, harness_rc: $rc, seconds: (.ingest_seconds // .ingest.ingest_seconds), q_ok: ([.queries[] | select(.ok)] | length), q_n: (.queries | length)}' /mnt/nvme/rivals/$v-$s.json
  done
done > "$O/rivals.jsonl"
