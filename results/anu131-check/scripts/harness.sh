#!/bin/bash
# Is the base faster than F105 because of the machine or because of these scripts? The F105 harness itself
# (bench/run-fair.sh, Magpie only, `small`) from the F105 commit, on this machine.
. /mnt/nvme/job/lib.sh
cd /mnt/nvme/src/f105 && { [ -e data ] || ln -s /mnt/nvme/magpie/data data; }
pnpm install --frozen-lockfile > /mnt/nvme/harness-pnpm.log 2>&1 || echo 'pnpm install failed'
systemctl stop docker docker.socket 2> /dev/null
rm -rf /mnt/nvme/harness; mkdir -p /mnt/nvme/harness
for k in 1 2; do ONLY=magpie RESULTS=/mnt/nvme/harness/$k bench/run-fair.sh small nodocker > /mnt/nvme/harness-$k.log 2>&1; echo "run $k: exit $?"
  jq -c '{harness: "bench/run-fair.sh small nodocker, ONLY=magpie", commit: "483ef506", seconds: (.ingest.ingest_seconds // .ingest_seconds), q_ok: ([.queries[] | select(.ok)] | length), q_n: (.queries | length)}' /mnt/nvme/harness/$k/magpie-zstd9-b1048576-small.json; done > "$O/harness.txt"
cat "$O/harness.txt"
