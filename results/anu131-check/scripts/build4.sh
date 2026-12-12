#!/bin/bash
# The third set of knobs (the room of waiting writes apart from the commit limit, upserts in groups): try3, and its probe build.
set -euo pipefail
. /mnt/nvme/job/lib.sh
cd "$R"
for n in try3 probe3; do rm -rf /mnt/nvme/src/$n; git worktree prune; git worktree add -q --detach /mnt/nvme/src/$n t3/anu131-try; done
python3 /mnt/nvme/job/probe.py /mnt/nvme/src/probe3
(cd /mnt/nvme/src/try3 && CARGO_TARGET_DIR=/mnt/nvme/target/try2 cargo build -q --release -p magpie-bench -j 16 && cp /mnt/nvme/target/try2/release/magpie-bench "$B/try3")
(cd /mnt/nvme/src/probe3 && RUSTFLAGS="-C force-frame-pointers=yes" CFLAGS="-fno-omit-frame-pointer" CARGO_TARGET_DIR=/mnt/nvme/target/probe2 cargo build -q --release -p magpie-bench -j 16 && cp /mnt/nvme/target/probe2/release/magpie-bench "$B/probe3")
sha256sum "$B"/* | sed 's#/mnt/nvme/##' | tee "$O/binaries.sha256"
