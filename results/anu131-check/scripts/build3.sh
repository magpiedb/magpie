#!/bin/bash
# The second set of knobs (several reader threads, a limit on the waiting groups): try2, and its probe build.
set -euo pipefail
. /mnt/nvme/job/lib.sh
cd "$R"
git worktree prune
for n in try2 probe2; do rm -rf /mnt/nvme/src/$n; git worktree prune; git worktree add -q --detach /mnt/nvme/src/$n t3/anu131-try; done
python3 /mnt/nvme/job/probe.py /mnt/nvme/src/probe2
(cd /mnt/nvme/src/try2 && CARGO_TARGET_DIR=/mnt/nvme/target/try2 cargo build -q --release -p magpie-bench -j 16 && cp /mnt/nvme/target/try2/release/magpie-bench "$B/try2")
(cd /mnt/nvme/src/probe2 && RUSTFLAGS="-C force-frame-pointers=yes" CFLAGS="-fno-omit-frame-pointer" CARGO_TARGET_DIR=/mnt/nvme/target/probe2 cargo build -q --release -p magpie-bench -j 16 && cp /mnt/nvme/target/probe2/release/magpie-bench "$B/probe2")
sha256sum "$B"/* | sed 's#/mnt/nvme/##' | tee "$O/binaries.sha256"
