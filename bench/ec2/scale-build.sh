#!/bin/bash
# Builds magpie-scale of one code on the machine of the scale run: bench/ec2/scale-build.sh <sha12>.
# Its files are in /mnt/nvme/in/<sha12>/, downloaded and checked against code-<sha12>.SHA256SUMS by the caller
# (scale-user-data.sh, or `aws.sh build`). The engine is the git archive of that commit as it is; the harness
# (bench/scale, bench/ec2) is the one of the branch of the run, put over it. Each code has its own target folder
# (a shared one can reuse a crate of the other code). Writes /mnt/nvme/out/build-<sha12>.env.
set -euo pipefail
C=$1
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo TMPDIR=/mnt/nvme/tmp HOME=/root
export PATH=/mnt/nvme/cargo/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
export CARGO_TARGET_DIR=/mnt/nvme/target-$C
I=/mnt/nvme/in/$C S=/mnt/nvme/src-$C O=/mnt/nvme/out
date -u
rm -rf "$S" && mkdir -p "$S"
tar -xzf "$I/code-$C.tar.gz" -C "$S"
# The engine: the crate and, since ANU-140, our copy of Tantivy.
engine=$(cd "$S" && find crates/core $([ ! -d crates/tantivy ] || echo crates/tantivy) -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -c1-64)
tar -xzf "$I/tools-$C.tar.gz" -C "$S"
harness=$(cd "$S" && find bench/scale -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -c1-64)
cd "$S"
t0=$(date +%s)
cargo build --release --locked -p magpie-scale
t1=$(date +%s)
install -D -m 0755 "$CARGO_TARGET_DIR/release/magpie-scale" "/mnt/nvme/bin/magpie-scale-$C"
"/mnt/nvme/bin/magpie-scale-$C" gen-only --spans 2000000 --span-bytes 1000 > "$O/gen-only-$C.json"
{
  echo "code=$C"
  echo "engineSha256=$engine"
  echo "harnessSha256=$harness"
  echo "buildSeconds=$((t1 - t0))"
  echo "rustc=$(rustc --version)"
} > "$O/build-$C.env"
date -u
echo "build done"
