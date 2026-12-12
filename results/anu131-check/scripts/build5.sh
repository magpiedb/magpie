#!/bin/bash
# try4: try3 and the size of a finished segment as a knob.
set -euo pipefail
. /mnt/nvme/job/lib.sh
cd "$R"; n=try4; rm -rf /mnt/nvme/src/$n; git worktree prune; git worktree add -q --detach /mnt/nvme/src/$n t3/anu131-try
(cd /mnt/nvme/src/$n && CARGO_TARGET_DIR=/mnt/nvme/target/try2 cargo build -q --release -p magpie-bench -j 8 && cp /mnt/nvme/target/try2/release/magpie-bench "$B/$n")
sha256sum "$B"/* | sed 's#/mnt/nvme/##' | tee "$O/binaries.sha256"
