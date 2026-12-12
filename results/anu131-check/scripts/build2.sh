#!/bin/bash
# Two more builds of main, only the build profile changed: link-time optimization with one codegen unit; and the same for the CPU of the host.
set -euo pipefail
. /mnt/nvme/job/lib.sh
cd /mnt/nvme/src/base
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
CARGO_TARGET_DIR=/mnt/nvme/target/lto cargo build -q --release -p magpie-bench -j 16; cp /mnt/nvme/target/lto/release/magpie-bench "$B/lto"
RUSTFLAGS="-C target-cpu=native" CFLAGS="-mcpu=native" CARGO_TARGET_DIR=/mnt/nvme/target/ltocpu cargo build -q --release -p magpie-bench -j 16; cp /mnt/nvme/target/ltocpu/release/magpie-bench "$B/ltocpu"
sha256sum "$B"/* | sed 's#/mnt/nvme/##' | tee "$O/binaries.sha256"
