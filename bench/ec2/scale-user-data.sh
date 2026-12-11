#!/bin/bash
# First boot of the machine of the scale run (bench/ec2/aws.sh with KIND=scale fills @BUCKET@, @RUN@, @CODE@ and
# @DEADMAN@). Runs as root, once, by cloud-init. No secret is in here: the machine reads the bucket with its
# instance role (IMDSv2), and only the prefix deploy/<run>/.
shutdown -h +@DEADMAN@   # dead-man switch: the instance-initiated shutdown behavior is `terminate`
exec > /var/log/magpie-setup.log 2>&1
set -euo pipefail
trap 'echo "setup exit=$?" > /var/log/magpie-setup.exit' EXIT
B=@BUCKET@ RUN=@RUN@ C=@CODE@
date -u

# The NVMe instance store: the stores, the build, the toolchain and every temp file go there.
dev=$(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1; exit}')
mkfs.xfs -f "$dev"
mkdir -p /mnt/nvme
mount -o noatime "$dev" /mnt/nvme
mkdir -p /mnt/nvme/tmp /mnt/nvme/out /mnt/nvme/work /mnt/nvme/bin /mnt/nvme/in/$C && chmod 1777 /mnt/nvme/tmp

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

dnf install -y -q gcc gcc-c++ make cmake perl jq tar gzip time

# Rust stable (rustup), on the NVMe disk.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo HOME=/root
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path

# The first code (main when the machine was made) and the harness of the run, checked; then the build.
cd /mnt/nvme/in/$C
for f in code-$C.SHA256SUMS code-$C.tar.gz tools-$C.tar.gz; do aws s3 cp --only-show-errors "s3://$B/deploy/$RUN/in/$f" "$f"; done
sha256sum -c code-$C.SHA256SUMS
mkdir -p /mnt/nvme/tools && tar -xzf tools-$C.tar.gz -C /mnt/nvme/tools
bash /mnt/nvme/tools/bench/ec2/scale-build.sh "$C" > /mnt/nvme/out/build-$C.log 2>&1
{
  echo "type=$(curl -s -H "X-aws-ec2-metadata-token: $(curl -s -X PUT -H 'X-aws-ec2-metadata-token-ttl-seconds: 60' http://169.254.169.254/latest/api/token)" http://169.254.169.254/latest/meta-data/instance-type)"
  echo "kernel=$(uname -r)"
  echo "os=$(. /etc/os-release && echo "$PRETTY_NAME")"
  echo "cpus=$(nproc)"
  echo "cpu=$(lscpu | awk -F: '/Model name/ {gsub(/^ +/, "", $2); print $2; exit}')"
  echo "memKiB=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"
  echo "swapKiB=$(awk '/SwapTotal/ {print $2}' /proc/meminfo)"
  echo "nvmeBytes=$(lsblk -dbno SIZE "$dev")"
  echo "fs=xfs noatime"
  echo "freeBytesAtStart=$(df -B1 --output=avail /mnt/nvme | tail -1 | tr -d ' ')"
  echo "deadmanMinutes=@DEADMAN@"
  echo "bootUtc=$(date -u -d "$(uptime -s)" +%FT%TZ)"
} > /mnt/nvme/out/machine.env
date -u
touch /mnt/nvme/setup.done
