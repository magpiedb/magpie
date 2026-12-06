#!/bin/bash
# First boot of the fair-race machine (bench/ec2/fair.sh fills @BUCKET@ and @PREFIX@). Runs as root, once, by cloud-init.
# No secret is in here: the machine reads s3://@BUCKET@/@PREFIX@/in/ with its instance role (IMDSv2) and writes only
# s3://@BUCKET@/@PREFIX@/out/. It installs the tools of the laptop's runs (Node 24.11.0, pnpm 10.33.0, uv 0.11.29,
# Python 3.12 for chDB, rustc 1.99.1), Docker with its data on the NVMe disk, the code (a git bundle), the data sets
# (bench/gen.mjs with the macOS word list: the same bytes as on the laptop, checked), and every pinned image by digest.
# It builds nothing of Magpie: the race builds from the commit it is given.
shutdown -h +600   # dead-man switch: the instance-initiated shutdown behavior is `terminate`, so this ends it after 10 h
exec > /var/log/magpie-setup.log 2>&1
set -euo pipefail
trap 'echo "setup exit=$?" > /var/log/magpie-setup.exit' EXIT
B=@BUCKET@ P=@PREFIX@
date -u

# The NVMe instance store (950 GB): code, data, builds, stores, Docker.
dev=$(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1; exit}')
mkfs.xfs -f "$dev"
mkdir -p /mnt/nvme
mount -o noatime "$dev" /mnt/nvme
mkdir -p /mnt/nvme/tmp /mnt/nvme/out /mnt/nvme/in && chmod 1777 /mnt/nvme/tmp

dnf install -y -q gcc gcc-c++ make cmake perl perl-Digest-SHA jq tar xz gzip openssl git time docker xfsprogs

# Docker: its data on the NVMe disk; the kernel settings Elasticsearch and Doris need (vm.max_map_count).
mkdir -p /etc/docker /mnt/nvme/docker
echo '{"data-root": "/mnt/nvme/docker"}' > /etc/docker/daemon.json
sysctl -w vm.max_map_count=2000000
systemctl enable --now docker

# Node 24.11.0 (the laptop's: its SQLite is 3.50.4), checked against its SHASUMS256.txt.
cd /mnt/nvme
curl -fsSLO https://nodejs.org/dist/v24.11.0/SHASUMS256.txt
curl -fsSLO https://nodejs.org/dist/v24.11.0/node-v24.11.0-linux-arm64.tar.xz
grep " node-v24.11.0-linux-arm64.tar.xz\$" SHASUMS256.txt | sha256sum -c -
tar -xJf node-v24.11.0-linux-arm64.tar.xz -C /usr/local --strip-components=1
npm install -g --no-audit --no-fund pnpm@10.33.0

# uv 0.11.29 and rustc 1.99.1 (the laptop's), on the NVMe disk.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo UV_INSTALL_DIR=/usr/local/bin
curl -LsSf https://astral.sh/uv/0.11.29/install.sh | sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.1 --no-modify-path
export PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH

# The inputs of the run, checked against the SHA256SUMS the laptop made.
aws s3 cp --only-show-errors --recursive "s3://$B/$P/in/" /mnt/nvme/in/
(cd /mnt/nvme/in && sha256sum -c SHA256SUMS)
git clone -q /mnt/nvme/in/repo.bundle /mnt/nvme/magpie
cd /mnt/nvme/magpie
git checkout -q -B fair "$(cat /mnt/nvme/in/BRANCH_SHA)"
mkdir -p /usr/share/dict && cp /mnt/nvme/in/words /usr/share/dict/words

# The data sets: dev, small, heavy made here with the macOS word list (bench/AGENTS.md "Generated data"), each file
# checked against the laptop's sha256; real-wildchat from the bucket (a private data set: never in a result file).
for p in dev small heavy; do node bench/gen.mjs $p > /dev/null; done
mkdir -p data/real-wildchat && cp /mnt/nvme/in/data/real-wildchat/spans.ndjson /mnt/nvme/in/data/real-wildchat/truth.json data/real-wildchat/
sha256sum -c /mnt/nvme/in/data.sha256

# Packages: the root lock (DuckDB, LanceDB 0.41.0, ...) and the latest lane's; chDB's venv on Python 3.12.
pnpm install --frozen-lockfile
(cd bench/lanes/latest && pnpm install --frozen-lockfile)
(cd bench/chdb && uv venv --python 3.12 .venv && uv pip install --python .venv/bin/python -r requirements.txt)

# Every image of both lanes, by digest (a step never pulls: bench/run-fair.sh refuses a missing one).
for i in $(node bench/fair-manifest.mjs images clickhouse: quickwit: greptimedb: postgres: paradedb: elasticsearch: doris: openobserve:) \
         $(LANE=latest node bench/fair-manifest.mjs images postgres: greptimedb:); do docker pull -q "$i"; done

# The Rust dependencies, built once (the race builds Magpie again from its commit; only the changed crates then).
export CARGO_BUILD_JOBS=16
cargo build --release -p magpie-bench > /mnt/nvme/out/prebuild-magpie.log 2>&1
(cd bench/tantivy && cargo build --release) > /mnt/nvme/out/prebuild-tantivy.log 2>&1
{
  echo "instanceType=$(TOKEN=$(curl -s -X PUT http://169.254.169.254/latest/api/token -H 'X-aws-ec2-metadata-token-ttl-seconds: 60'); curl -s -H "X-aws-ec2-metadata-token: $TOKEN" http://169.254.169.254/latest/meta-data/instance-type)"
  echo "rustc=$(rustc --version)"; echo "node=$(node --version)"; echo "pnpm=$(pnpm --version)"; echo "uv=$(uv --version)"
  echo "python_chdb=$(bench/chdb/.venv/bin/python -V)"; echo "docker=$(docker version -f '{{.Server.Version}}')"
  echo "kernel=$(uname -r)"; echo "os=$(. /etc/os-release && echo "$PRETTY_NAME")"; echo "cpus=$(nproc)"
  echo "memKiB=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"; echo "nvme=$(df -BG --output=size /mnt/nvme | tail -1 | tr -d ' ')"
} > /mnt/nvme/out/machine.env
date -u
touch /mnt/nvme/setup.done
