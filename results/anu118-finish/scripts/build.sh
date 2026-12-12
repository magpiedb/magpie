#!/bin/bash
# The programs of gate M, on the machine. usage: build.sh <name> <commit> [old]
# <name>: magpie-server with the test format 15 (it upgrades a store of format 14), from <commit>. old: also the programs
# of format 14 that make the old stores, and the bench and the scale tool of format 15 that check the new ones.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo HOME=/root PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH
set -euo pipefail
name=$1 commit=$2; T=/mnt/nvme/src-$name; B=/mnt/nvme/bin
[ -d "$T" ] || git -C /mnt/nvme/magpie worktree add -q --detach "$T" "$commit"
git -C "$T" checkout -q --detach "$commit"
cd "$T"
F="--features magpiedb/test-next-format --target-dir /mnt/nvme/target-next-$name"
cargo build --release -p magpie-server $F
cp /mnt/nvme/target-next-$name/release/magpie-server "$B/$name"
if [ "${3:-}" = old ]; then
  cargo build --release -p magpie-bench -p magpie-scale $F
  cp /mnt/nvme/target-next-$name/release/magpie-bench "$B/bench15"; cp /mnt/nvme/target-next-$name/release/magpie-scale "$B/scale15"
  cargo build --release -p magpie-bench -p magpie-scale -p magpie-server --target-dir /mnt/nvme/target-old
  for p in bench scale server; do cp /mnt/nvme/target-old/release/magpie-$p "$B/${p}14"; done
fi
(cd "$B" && sha256sum *) > /mnt/nvme/out/programs.sha256
echo "BUILT $name $(git rev-parse HEAD)"
