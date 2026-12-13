#!/bin/bash
# First boot of the machine of gate M (bench/ec2/fair.sh with NO_DATA=1 USER_DATA=<this file>; it fills @BUCKET@ and
# @PREFIX@). Runs as root, once. No secret is in here: the machine reads s3://@BUCKET@/@PREFIX@/in/ with its instance
# role (IMDSv2) and writes only s3://@BUCKET@/@PREFIX@/out/. Node and Rust of the laptop, the code (a git bundle), and
# the data sets: small and heavy (bench/gen.mjs), real-swe-smith (bench/real: a public set, fetched from its source).
shutdown -h +600   # dead-man switch: the instance-initiated shutdown behavior is `terminate`, so this ends it after 10 h
exec > /var/log/magpie-setup.log 2>&1
set -euo pipefail
trap 'echo "setup exit=$?" > /var/log/magpie-setup.exit' EXIT
B=@BUCKET@ P=@PREFIX@
dev=$(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1; exit}')
mkfs.xfs -f "$dev"
mkdir -p /mnt/nvme
mount -o noatime "$dev" /mnt/nvme
mkdir -p /mnt/nvme/tmp /mnt/nvme/out /mnt/nvme/in /mnt/nvme/bin /mnt/nvme/work && chmod 1777 /mnt/nvme/tmp
dnf install -y -q gcc gcc-c++ make cmake perl perl-Digest-SHA jq tar xz gzip openssl git time xfsprogs python3
cd /mnt/nvme
curl -fsSLO https://nodejs.org/dist/v24.11.0/SHASUMS256.txt
curl -fsSLO https://nodejs.org/dist/v24.11.0/node-v24.11.0-linux-arm64.tar.xz
grep " node-v24.11.0-linux-arm64.tar.xz\$" SHASUMS256.txt | sha256sum -c -
tar -xJf node-v24.11.0-linux-arm64.tar.xz -C /usr/local --strip-components=1
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo HOME=/root
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.1 --no-modify-path
export PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH
aws s3 cp --only-show-errors --recursive "s3://$B/$P/in/" /mnt/nvme/in/
(cd /mnt/nvme/in && sha256sum -c SHA256SUMS)
git clone -q /mnt/nvme/in/repo.bundle /mnt/nvme/magpie
cd /mnt/nvme/magpie
git checkout -q -B run "$(cat /mnt/nvme/in/BRANCH_SHA)"
mkdir -p /usr/share/dict && cp /mnt/nvme/in/words /usr/share/dict/words
{
  echo "instanceType=$(TOKEN=$(curl -s -X PUT http://169.254.169.254/latest/api/token -H 'X-aws-ec2-metadata-token-ttl-seconds: 60'); curl -s -H "X-aws-ec2-metadata-token: $TOKEN" http://169.254.169.254/latest/meta-data/instance-type)"
  echo "rustc=$(rustc --version)"; echo "node=$(node --version)"
  echo "kernel=$(uname -r)"; echo "os=$(. /etc/os-release && echo "$PRETTY_NAME")"; echo "cpus=$(nproc)"
  echo "memKiB=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"; echo "nvme=$(df -BG --output=size /mnt/nvme | tail -1 | tr -d ' ')"
} > /mnt/nvme/out/machine.env
for p in small heavy; do node bench/gen.mjs $p > /dev/null; done
npm ci --prefix bench/real
S=https://huggingface.co/datasets/SWE-bench/SWE-smith-trajectories/resolve/08e109b4a59eaeebf80e4675cd125d42e7ac99a4/data
mkdir -p data/raw/swe-smith
for f in tool-00001-of-00008 tool-00002-of-00008; do curl -fsSL -o data/raw/swe-smith/$f.parquet $S/$f.parquet; done
sha256sum -c << 'E'
2d3a4fcdb89bf4ec4485a1abc41d92645a446d115705cbe882dd5fe148afec3a  data/raw/swe-smith/tool-00001-of-00008.parquet
13a95587cfc2fac8e2d6130b25167c02362add1cf969888574328a49dc8ad319  data/raw/swe-smith/tool-00002-of-00008.parquet
E
node bench/real/convert.mjs swe-smith data/raw/swe-smith/tool-0000{1,2}-of-00008.parquet > /dev/null
sha256sum data/*/spans.ndjson > /mnt/nvme/out/data.sha256
date -u
touch /mnt/nvme/setup.done
