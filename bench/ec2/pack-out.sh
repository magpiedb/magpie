#!/bin/bash
# pack-out.sh <bucket> <run>: on the EC2 machine, pack /mnt/nvme/out into s3://<bucket>/deploy/<run>/out/out.tar.gz,
# cleaned first: the account id (read here, from the instance role), the machine's host names and its addresses are
# replaced in every file, and nothing leaves if the account id is still in a file.
#
# The machine runs it by itself (the user-data of bench/ec2/aws.sh installs it as /usr/local/bin/magpie-pack-out):
# every 20 minutes and once more when it shuts down (the dead-man switch, a stop, `down`). So the results are in the
# bucket even when the laptop's AWS login ended before `aws.sh fetch` (a login of `aws login` lasts 12 h at most):
# `fetch` then downloads the last copy the machine made. `aws.sh fetch` also runs it, through Systems Manager.
#
# MAGPIE_OUT (default /mnt/nvme/out) and MAGPIE_PACK_WORK (default /mnt/nvme) are for bench/ec2/test-pack-out.sh.
set -uo pipefail
B=${1:?bucket} RUN=${2:?run}
OUT=${MAGPIE_OUT:-/mnt/nvme/out}
WORK=${MAGPIE_PACK_WORK:-/mnt/nvme}
[ -d "$OUT" ] || { echo "pack-out: no $OUT yet, nothing to pack"; exit 0; }
exec 9> "$WORK/pack-out.lock"
flock -w 600 9 || { echo "pack-out: another pack is still running" >&2; exit 1; }
a=$(aws sts get-caller-identity --query Account --output text) || { echo "pack-out: cannot read the account id" >&2; exit 1; }
case "$a" in ''|*[!0-9]*) echo "pack-out: the account id is not a number" >&2; exit 1 ;; esac
h=$(hostname) hs=$(hostname -s) ips=$(hostname -I)
p=$WORK/pack.$$
rm -rf "$p" && cp -r "$OUT" "$p" || exit 1
trap 'rm -rf "$p" "$p.tar.gz"' EXIT
find "$p" -type f -exec sed -i -e "s/$a/<account>/g" -e "s/$h/<host>/g" -e "s/$hs/<host>/g" {} +
for ip in $ips; do find "$p" -type f -exec sed -i "s/$ip/<ip>/g" {} +; done
if grep -rl -e "$a" "$p" > /dev/null; then echo "pack-out: the account id is still in a file: nothing sent" >&2; exit 1; fi
tar -czf "$p.tar.gz" -C "$p" . || exit 1
aws s3 cp --only-show-errors "$p.tar.gz" "s3://$B/deploy/$RUN/out/out.tar.gz" || { echo "pack-out: upload failed" >&2; exit 1; }
echo "packed $(date -u +%FT%TZ)"
