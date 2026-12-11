#!/bin/bash
# pack-out.sh <bucket> <run> [light]: on the EC2 machine, pack /mnt/nvme/out into
# s3://<bucket>/deploy/<run>/out/out.tar.gz, cleaned first: the account id (read here, from the instance role), the
# machine's host names and its addresses are replaced in every file, and nothing leaves when a replace failed or when
# one of them is still in a file.
#
# The machine runs it by itself (the user data of bench/ec2/aws.sh installs it as /usr/local/bin/magpie-pack-out),
# with `light`: every 20 minutes (at the lowest CPU and disk priority) and once more when it shuts down (the
# dead-man switch, a stop, `down`). `light` leaves out the `*.data` files (raw `perf` data: large, and the text
# reports made from them are in the pack). So the results are in the bucket even when the laptop's AWS login ended
# before `aws.sh fetch` (a login of `aws login` lasts 12 h at most): `fetch` then downloads the last copy.
# `aws.sh fetch` on a running machine sends this file through Systems Manager and runs it without `light`.
#
# MAGPIE_OUT (default /mnt/nvme/out) and MAGPIE_PACK_WORK (default /mnt/nvme) are for bench/ec2/test-pack-out.sh.
set -uo pipefail
B=${1:?bucket} RUN=${2:?run} MODE=${3:-all}
OUT=${MAGPIE_OUT:-/mnt/nvme/out}
WORK=${MAGPIE_PACK_WORK:-/mnt/nvme}
[ -d "$OUT" ] || { echo "pack-out: no $OUT yet, nothing to pack"; exit 0; }
exec 9> "$WORK/pack-out.lock"
flock -w 600 9 || { echo "pack-out: another pack is still running" >&2; exit 1; }
p=$WORK/pack.$$
trap 'chmod -R u+w "$p" 2> /dev/null; rm -rf "$p" "$p.tar.gz"' EXIT
fail() { echo "pack-out: $*: nothing sent" >&2; exit 1; }
a=$(aws sts get-caller-identity --query Account --output text) || fail "cannot read the account id"
case "$a" in ''|*[!0-9]*) fail "the account id is not a number" ;; esac
h=$(hostname) hs=$(hostname -s) ips=$(hostname -I)
[ -n "$h" ] && [ -n "$hs" ] || fail "no host name"
ex=(); [ "$MODE" = light ] && ex=(--exclude='*.data')
mkdir -p "$p" && tar -C "$OUT" "${ex[@]}" -cf - . | tar -C "$p" -xf - || fail "the copy failed"
q() { printf '%s' "$1" | sed 's/[.[\*^$/]/\\&/g'; }   # a name or an address as a literal sed pattern
find "$p" -type f -exec sed -i -e "s/$(q "$a")/<account>/g" -e "s/$(q "$h")/<host>/g" -e "s/$(q "$hs")/<host>/g" {} + || fail "a replace failed"
for ip in $ips; do find "$p" -type f -exec sed -i "s/$(q "$ip")/<ip>/g" {} + || fail "a replace failed"; done
for s in "$a" "$h" "$hs" $ips; do
  if grep -rlF -e "$s" "$p" > /dev/null; then fail "a private value is still in a file"; fi
done
tar -czf "$p.tar.gz" -C "$p" . || fail "tar failed"
aws s3 cp --only-show-errors "$p.tar.gz" "s3://$B/deploy/$RUN/out/out.tar.gz" || fail "the upload failed"
echo "packed $(date -u +%FT%TZ) ($MODE)"
