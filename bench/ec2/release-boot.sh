#!/bin/bash
# cloud-init, one boot only. Nothing from the laptop's shell goes into this file.
set -euo pipefail
umask 077
export AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1 AWS_RETRY_MODE=standard AWS_MAX_ATTEMPTS=8
bucket=@BUCKET@
W=/mnt/nvme
# Arm this before even the first package or S3 operation. Failure to arm ends the machine.
shutdown -h +480 || { poweroff; exit 1; }
exec >/var/log/magpie-release.log 2>&1
phase=boot
failed() {
  printf '{"state":"failed","step":"%s"}' "$phase" | aws s3 cp - "s3://$bucket/out/status" || true
  poweroff
}
trap failed EXIT
dev=$(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1}')
[[ "$dev" =~ ^/dev/nvme[0-9]+n[0-9]+$ ]]
mkfs.xfs -q "$dev"
mkdir -p "$W"
mount -o noatime "$dev" "$W"
cd "$W"
mkdir in tmp src home
export TMPDIR=$W/tmp HOME=/root RUSTUP_HOME=$W/rustup CARGO_HOME=$W/cargo UV_INSTALL_DIR=/usr/local/bin
export PATH="$CARGO_HOME/bin:/usr/local/bin:$PATH"
dnf install -y -q gcc gcc-c++ make cmake perl perl-Digest-SHA jq tar xz gzip git time xfsprogs iproute
phase=tools
curl -fsSLO --retry 4 https://nodejs.org/dist/v24.11.0/SHASUMS256.txt
curl -fsSLO --retry 4 https://nodejs.org/dist/v24.11.0/node-v24.11.0-linux-arm64.tar.xz
grep ' node-v24.11.0-linux-arm64.tar.xz$' SHASUMS256.txt | sha256sum -c -
tar -xJf node-v24.11.0-linux-arm64.tar.xz -C /usr/local --strip-components=1
curl -LsSf --retry 4 https://astral.sh/uv/0.11.29/install.sh | sh
curl -fsS --retry 4 https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.1 --no-modify-path
phase=inputs
aws s3 cp --only-show-errors --recursive "s3://$bucket/in/" in/
echo "@SHA@  in/SHA256SUMS" | sha256sum -c -
(cd in && sha256sum -c SHA256SUMS)
mkdir -p /usr/share/dict
cp in/words /usr/share/dict/words
ulimit -n 1048576
# The worker writes its own checkpoint before every step, including failed runs.
phase=worker
trap - EXIT
python3 -B in/release_worker.py "$W" || { poweroff; exit 1; }
poweroff
