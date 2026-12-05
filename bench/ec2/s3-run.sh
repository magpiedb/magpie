#!/bin/bash
# Step 1 on the test machine: scripts/s3-real-run.sh as a user runs it on EC2, with the instance role (no key in
# the environment; the role's keys are renewed by themselves). Started by bench/ec2/aws.sh with systemd-run.
#   bench/ec2/s3-run.sh <bucket>
# The account id is read here at run time and never written: every line of the log is cleaned of it.
set +x
set -uo pipefail
B=$1
O=/mnt/nvme/out
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo CARGO_TARGET_DIR=/mnt/nvme/target TMPDIR=/mnt/nvme/tmp
export PATH=/mnt/nvme/cargo/bin:/usr/local/bin:/usr/bin:/bin HOME=/root
export S3_BUCKET=$B AWS_REGION=us-east-1
unset AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN AWS_PROFILE
acct=$(aws sts get-caller-identity --query Account --output text)
[[ $acct =~ ^[0-9]{12}$ ]] || { echo "no account id" > $O/s3-run.exit; exit 2; }
cd /mnt/nvme/magpie
start=$(date +%s)
echo "start=$(date -u +%FT%TZ)" > $O/s3-run.time
scripts/s3-real-run.sh --instance-role --account "$acct" --out $O/s3-real-run.json 2>&1 | sed -u "s/$acct/<account>/g" > $O/s3-real-run.log
rc=${PIPESTATUS[0]}
{ echo "end=$(date -u +%FT%TZ)"; echo "seconds=$(($(date +%s) - start))"; } >> $O/s3-run.time
echo "exit=$rc" > $O/s3-run.exit
