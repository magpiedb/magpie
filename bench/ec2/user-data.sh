#!/bin/bash
# First boot of the test machine (bench/ec2/aws.sh fills @BUCKET@ and @RUN@). Runs as root, once, by cloud-init.
# No secret is in here: the machine reads the bucket with its instance role (IMDSv2).
shutdown -h +240   # dead-man switch: the instance-initiated shutdown behavior is `terminate`, so this ends it after 4 h
exec > /var/log/magpie-setup.log 2>&1
set -euo pipefail
trap 'echo "setup exit=$?" > /var/log/magpie-setup.exit' EXIT
B=@BUCKET@ RUN=@RUN@
date -u

# The NVMe instance store (475 GB): every store, cache, build and temp file goes there.
dev=$(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1; exit}')
mkfs.xfs -f "$dev"
mkdir -p /mnt/nvme
mount -o noatime "$dev" /mnt/nvme
mkdir -p /mnt/nvme/tmp /mnt/nvme/out && chmod 1777 /mnt/nvme/tmp

# The results go to the bucket by themselves (bench/ec2/pack-out.sh, put here by aws.sh as magpie-pack-out): every
# 20 minutes (at the lowest CPU and disk priority) and at the shutdown (the dead-man switch, a stop, `aws.sh down`),
# before /mnt/nvme is unmounted; both leave out the raw `*.data` files of `perf`. So a
# laptop whose AWS login ended loses nothing: `aws.sh fetch` downloads the last copy.
@PACK_OUT@
cat > /etc/systemd/system/magpie-pack-out.service <<UNIT
[Unit]
Description=Pack /mnt/nvme/out into the bucket at the shutdown (bench/ec2/pack-out.sh)
Wants=network-online.target
After=network-online.target systemd-resolved.service
RequiresMountsFor=/mnt/nvme
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/true
ExecStop=/usr/local/bin/magpie-pack-out $B $RUN light
TimeoutStopSec=300
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now magpie-pack-out.service
systemd-run --unit magpie-pack-periodic --on-active=20min --on-unit-active=20min -p Nice=19 -p IOSchedulingClass=idle \
  /usr/local/bin/magpie-pack-out "$B" "$RUN" light

dnf install -y -q gcc gcc-c++ make cmake perl jq tar xz gzip openssl git

# Node 24 (the version of CI), checked against the SHASUMS256 file of nodejs.org.
cd /mnt/nvme
curl -fsSLO https://nodejs.org/dist/latest-v24.x/SHASUMS256.txt
f=$(awk '/linux-arm64\.tar\.xz$/ {print $2}' SHASUMS256.txt)
curl -fsSLO "https://nodejs.org/dist/latest-v24.x/$f"
grep " $f\$" SHASUMS256.txt | sha256sum -c -
tar -xJf "$f" -C /usr/local --strip-components=1

# Rust stable (rustup), on the NVMe disk.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path
export PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH

# The code: a git archive of main, and the test tools of this run, from the bucket (the role may read deploy/<run>/in/ only).
mkdir -p /mnt/nvme/in
for f in SHA256SUMS magpie-main.tar.gz tools.tar.gz words; do aws s3 cp --only-show-errors "s3://$B/deploy/$RUN/in/$f" "/mnt/nvme/in/$f"; done
(cd /mnt/nvme/in && sha256sum -c SHA256SUMS)
mkdir -p /mnt/nvme/magpie
tar -xzf /mnt/nvme/in/magpie-main.tar.gz -C /mnt/nvme/magpie
tar -xzf /mnt/nvme/in/tools.tar.gz -C /mnt/nvme/magpie
# The macOS word list: bench/gen.mjs then makes the same data set as on the laptop (bench/AGENTS.md "Generated data").
mkdir -p /usr/share/dict && cp /mnt/nvme/in/words /usr/share/dict/words

cd /mnt/nvme/magpie
export CARGO_TARGET_DIR=/mnt/nvme/target
t0=$(date +%s)
cargo build --release --locked -p magpie-server
t1=$(date +%s)
cargo test --release --locked -p magpie-server --test s3 --no-run
t2=$(date +%s)
install -m 0755 /mnt/nvme/target/release/magpie-server /usr/local/bin/magpie-server
(cd crates/server/e2e && PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm ci --no-audit --no-fund)
node bench/gen.mjs small
(cd data/small && sha256sum spans.ndjson truth.json) > /mnt/nvme/out/data.sha256
{
  echo "buildServerSeconds=$((t1 - t0))"
  echo "buildS3TestsSeconds=$((t2 - t1))"
  echo "rustc=$(rustc --version)"
  echo "node=$(node --version)"
  echo "kernel=$(uname -r)"
  echo "os=$(. /etc/os-release && echo "$PRETTY_NAME")"
  echo "cpus=$(nproc)"
  echo "memKiB=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"
  echo "nofileSoftDefault=$(ulimit -Sn)"
} > /mnt/nvme/out/machine.env
date -u
touch /mnt/nvme/setup.done
