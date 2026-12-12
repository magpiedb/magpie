#!/bin/bash
# The binaries of the check: f105 (the commit of the F105 race), base (main of the check), try (the knobs), probe (try
# with own timestamps in a copy of Tantivy, frame pointers on). usage: build.sh <base sha> <try sha>
set -euo pipefail
. /mnt/nvme/job/lib.sh
cd "$R"
src() { [ -d "/mnt/nvme/src/$1" ] || git worktree add -q --detach "/mnt/nvme/src/$1" "$2"; git -C "/mnt/nvme/src/$1" checkout -q --detach "$2"; }
mkdir -p /mnt/nvme/src
src f105 483ef506; src base "$1"; src try "$2"
rm -rf /mnt/nvme/src/probe; git worktree prune; src probe "$2"
python3 /mnt/nvme/job/probe.py /mnt/nvme/src/probe
for n in f105 base try; do
  (cd /mnt/nvme/src/$n && CARGO_TARGET_DIR=/mnt/nvme/target/$n cargo build -q --release -p magpie-bench -j 16 && cp /mnt/nvme/target/$n/release/magpie-bench "$B/$n")
done
(cd /mnt/nvme/src/probe && RUSTFLAGS="-C force-frame-pointers=yes" CFLAGS="-fno-omit-frame-pointer" CARGO_TARGET_DIR=/mnt/nvme/target/probe cargo build -q --release -p magpie-bench -j 16 && cp /mnt/nvme/target/probe/release/magpie-bench "$B/probe")
for s in dev small heavy real-wildchat; do [ -f data/$s/q4-ref.ndjson ] || node bench/q4-ref.mjs $s > /dev/null; done
sha256sum "$B"/* | sed 's#/mnt/nvme/##' | tee "$O/binaries.sha256"
