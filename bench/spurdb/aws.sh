#!/usr/bin/env bash
# The AWS side of bench/spurdb (ANU-137). Runs on the laptop with the AWS CLI of its user. Made like bench/ec2/fair.sh:
#   - us-east-1; one or more m7gd.4xlarge (16 vCPU Graviton3, 64 GiB, 950 GB NVMe), each with a letter (M=a, M=b ...);
#     on demand when the vCPU quota has room, else spot (MARKET=spot): on 2026-12-12 two spot machines were taken back by AWS after 5 minutes;
#   - no inbound rule: control only through Systems Manager; IMDSv2 only;
#   - instance-initiated shutdown = terminate, and `shutdown -h +480` at the first boot (an 8-hour dead-man switch);
#   - an instance role with the SSM core policy and the objects of ONE bucket that this run makes; no token on the machine;
#   - `down` deletes the instances, profile, role, security group and the bucket, and proves it.
#
#   bench/spurdb/aws.sh up               bucket, security group, role + profile, the inputs (code, words, sha256 of the data)
#   M=a bench/spurdb/aws.sh launch       one machine (MARKET=ondemand|spot)
#   M=a bench/spurdb/aws.sh wait-ssm
#   M=a bench/spurdb/aws.sh ssm '<shell>' [s]   run a command there, print its output (account id removed)
#   bench/spurdb/aws.sh push             upload bench/spurdb again; M=a ... sync: and unpack it on the machine
#   (steps.sh puts steps into the queue of a machine)
#   M=a bench/spurdb/aws.sh fetch        the last packed results of the machine -> $NOTES/out-a/
#   M=a bench/spurdb/aws.sh end          one machine only
#   bench/spurdb/aws.sh cost | down
# State (resource ids, never the account id): $NOTES/state.env. Never prints a key or the account id.
set +x
set -uo pipefail
REGION=us-east-1
TYPE=${TYPE:-m7gd.4xlarge}   # the type of F105
NOTES=${NOTES:-$HOME/magpie-work-notes/2026-12-12/anu137}
STATE=$NOTES/state.env
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
M=${M:-a}
TAGS='{Key=Project,Value=magpie-test},{Key=Owner,Value=magpie-spurdb}'
aws() { command aws --region $REGION --no-cli-pager "$@"; }
say() { printf 'spurdb-ec2: %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }
scrub() { sed -E 's/[0-9]{12}/<account>/g'; }
[ -f "$STATE" ] && . "$STATE"
save() { printf '%s=%q\n' "$1" "$2" >> "$STATE"; eval "$1=\$2"; }
inst() { local v=INSTANCE_$M; [ -n "${!v:-}" ] || die "no machine $M"; echo "${!v}"; }

policy() {   # the bucket of this run, and nothing else
  cat << EOF
{"Version":"2012-10-17","Statement":[
 {"Sid":"ListTheBucketOfTheRun","Effect":"Allow","Action":["s3:ListBucket","s3:GetBucketLocation","s3:ListBucketMultipartUploads"],"Resource":"arn:aws:s3:::$BUCKET"},
 {"Sid":"ObjectsOfTheBucketOfTheRun","Effect":"Allow","Action":["s3:GetObject","s3:PutObject","s3:DeleteObject","s3:AbortMultipartUpload","s3:ListMultipartUploadParts"],"Resource":"arn:aws:s3:::$BUCKET/*"}]}
EOF
}

push() {
  local d; d=$(mktemp -d)
  COPYFILE_DISABLE=1 tar --no-xattrs -C "$ROOT" --exclude target --exclude __pycache__ -czf "$d/spurdb.tgz" bench/spurdb
  aws s3 cp --only-show-errors "$d/spurdb.tgz" "s3://$BUCKET/in/spurdb.tgz" && say "pushed bench/spurdb"
  rm -rf "$d"
}

up() {
  [ -z "${RUN:-}" ] || die "state exists ($STATE): run down first"
  mkdir -p "$NOTES"; : > "$STATE"
  save RUN "spurdb-$(date -u +%Y%m%dT%H%M)-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
  save BUCKET "magpie-$(echo "$RUN" | tr 'A-Z' 'a-z')"
  say "run $RUN; bucket $BUCKET"
  local vpc d
  vpc=$(aws ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId' --output text)
  save AMI "$(aws ssm get-parameter --name /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-arm64 --query Parameter.Value --output text)"
  aws s3api create-bucket --bucket "$BUCKET" > /dev/null || die "bucket"
  aws s3api put-public-access-block --bucket "$BUCKET" --public-access-block-configuration BlockPublicAcls=true,IgnorePublicAcls=true,BlockPublicPolicy=true,RestrictPublicBuckets=true || die "bucket access block"
  # if this laptop never comes back, the objects end by themselves
  aws s3api put-bucket-lifecycle-configuration --bucket "$BUCKET" --lifecycle-configuration '{"Rules":[{"ID":"end","Status":"Enabled","Filter":{"Prefix":""},"Expiration":{"Days":3},"AbortIncompleteMultipartUpload":{"DaysAfterInitiation":1}}]}' || die "lifecycle"
  aws s3api put-bucket-tagging --bucket "$BUCKET" --tagging "TagSet=[$TAGS]"
  d=$(mktemp -d)
  git -C "$ROOT" archive --format=tar "$(git -C "$ROOT" rev-parse origin/main)" ':!results' ':!docs' ':!docs-site' ':!integrations' | gzip > "$d/repo.tgz"
  git -C "$ROOT" rev-parse origin/main > "$d/MAGPIE_SHA"
  cp /usr/share/dict/words "$d/words"
  cp "$NOTES/data.sha256" "$d/data.sha256"
  aws s3 cp --only-show-errors --recursive "$d/" "s3://$BUCKET/in/" || die "upload"
  rm -rf "$d"
  push
  save SG "$(aws ec2 create-security-group --group-name "magpie-test-$RUN" --description 'magpie spurdb run: no inbound rule' --vpc-id "$vpc" --tag-specifications "ResourceType=security-group,Tags=[$TAGS]" --query GroupId --output text)" || die "security group"
  save ROLE "magpie-test-$RUN"
  aws iam create-role --role-name "$ROLE" --tags Key=Project,Value=magpie-test Key=Owner,Value=magpie-spurdb \
    --assume-role-policy-document '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}' > /dev/null || die "role"
  aws iam attach-role-policy --role-name "$ROLE" --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore || die "ssm policy"
  aws iam put-role-policy --role-name "$ROLE" --policy-name spurdb-run --policy-document "$(policy)" || die "run policy"
  save PROFILE "magpie-test-$RUN"
  aws iam create-instance-profile --instance-profile-name "$PROFILE" --tags Key=Project,Value=magpie-test Key=Owner,Value=magpie-spurdb > /dev/null || die "profile"
  aws iam add-role-to-instance-profile --instance-profile-name "$PROFILE" --role-name "$ROLE" || die "profile role"
  # the first spot request of an account makes this role; `down` deletes it only when this run made it
  if aws iam get-role --role-name AWSServiceRoleForEC2Spot > /dev/null 2>&1; then save SPOT_ROLE_BEFORE yes; else save SPOT_ROLE_BEFORE no; fi
}

launch() {
  local v=INSTANCE_$M ud id="" i az subnet vpc market=()
  [ -z "${!v:-}" ] || die "machine $M exists already"
  [ "${MARKET:-ondemand}" = spot ] && market=(--instance-market-options '{"MarketType":"spot","SpotOptions":{"SpotInstanceType":"one-time","InstanceInterruptionBehavior":"terminate"}}')
  vpc=$(aws ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId' --output text)
  ud=$(mktemp)
  sed -e "s#@BUCKET@#$BUCKET#" -e "s#@M@#$M#" "$HERE/user-data.sh" > "$ud"
  for i in $(seq 1 ${TRIES:-2}); do
    for az in ${AZS:-us-east-1b us-east-1a us-east-1d us-east-1c}; do
      subnet=$(aws ec2 describe-subnets --filters Name=vpc-id,Values=$vpc Name=availability-zone,Values=$az --query 'Subnets[0].SubnetId' --output text)
      id=$(aws ec2 run-instances --image-id "$AMI" --instance-type $TYPE --count 1 ${market[@]+"${market[@]}"} \
        --iam-instance-profile Name="$PROFILE" \
        --network-interfaces "DeviceIndex=0,SubnetId=$subnet,Groups=$SG,AssociatePublicIpAddress=true,DeleteOnTermination=true" \
        --instance-initiated-shutdown-behavior terminate \
        --metadata-options HttpTokens=required,HttpEndpoint=enabled,HttpPutResponseHopLimit=1 \
        --block-device-mappings '[{"DeviceName":"/dev/xvda","Ebs":{"VolumeSize":40,"VolumeType":"gp3","DeleteOnTermination":true,"Encrypted":true}}]' \
        --user-data "file://$ud" \
        --tag-specifications "ResourceType=instance,Tags=[$TAGS,{Key=Name,Value=magpie-test-$RUN-$M}]" "ResourceType=volume,Tags=[$TAGS]" "ResourceType=network-interface,Tags=[$TAGS]" \
        --query 'Instances[0].InstanceId' --output text 2> "$NOTES/run-instances.err") && break 2
      scrub < "$NOTES/run-instances.err" | cut -c1-300 >&2
      grep -qE 'Invalid IAM Instance Profile|PendingVerification|InsufficientInstanceCapacity|Unsupported' "$NOTES/run-instances.err" || { rm -f "$ud"; die "run-instances"; }
    done
    sleep 10
  done
  rm -f "$ud"
  [ -n "$id" ] && [ "$id" != None ] || die "no instance"
  save "INSTANCE_$M" "$id"; save "AZ_$M" "$az"; save "MARKET_$M" "${MARKET:-ondemand}"; save "LAUNCHED_$M" "$(date -u +%FT%TZ)"
  say "machine $M: $id ($TYPE, ${MARKET:-ondemand}, $az)"
}

wait_ssm() {
  local i id; id=$(inst)
  for i in $(seq 1 60); do
    [ "$(aws ssm describe-instance-information --filters Key=InstanceIds,Values="$id" --query 'InstanceInformationList[0].PingStatus' --output text 2> /dev/null)" = Online ] && { say "SSM online"; return 0; }
    sleep 8
  done
  die "SSM did not come online"
}

ssm() {   # ssm '<shell>' [timeout seconds]
  local cmd=$1 to=${2:-100} cid st i id; id=$(inst)
  cid=$(aws ssm send-command --instance-ids "$id" --document-name AWS-RunShellScript --parameters "$(jq -n --arg c "$cmd" --arg t "$to" '{commands: [$c], executionTimeout: [$t]}')" --query Command.CommandId --output text) || die "send-command"
  for i in $(seq 1 $((to + 20))); do
    sleep 1
    st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$id" --query Status --output text 2> /dev/null)
    case $st in Success|Failed|Cancelled|TimedOut) break ;; esac
  done
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$id" --query '[StandardOutputContent,StandardErrorContent]' --output text | scrub
  [ "$st" = Success ]
}

fetch() {
  mkdir -p "$NOTES/out-$M"
  aws s3 cp --only-show-errors "s3://$BUCKET/deploy/$M/out/out.tar.gz" "$NOTES/out-$M.tar.gz" && tar -xzf "$NOTES/out-$M.tar.gz" -C "$NOTES/out-$M"
  local a; a=$(aws sts get-caller-identity --query Account --output text)
  if grep -rl "$a" "$NOTES/out-$M" > /dev/null; then die "the account id is in a fetched file"; fi
  say "fetched to $NOTES/out-$M"
}

machines() { sed -n 's/^INSTANCE_\([a-z0-9]*\)=.*/\1/p' "$STATE"; }

cost() {   # hours per machine; the spot price is the price of the hour at the launch, the on-demand price is the AWS list
  local m l e
  for m in $(machines); do
    l=LAUNCHED_$m; e=$(aws ec2 describe-instances --instance-ids "$(eval echo "\$INSTANCE_$m")" --query 'Reservations[0].Instances[0].StateTransitionReason' --output text | sed -n 's/.*(\(.*\) GMT).*/\1/p')
    echo "$m ${!l} until ${e:-: still on, or gone from the list of AWS (a spot machine that AWS took back)}"
  done
}

down() {
  local proof=$NOTES/cleanup-proof.txt ids="" m i p
  for m in $(machines); do ids="$ids $(eval echo "\$INSTANCE_$m")"; done
  if [ -n "$ids" ]; then
    aws ec2 terminate-instances --instance-ids $ids > /dev/null
    aws ec2 wait instance-terminated --instance-ids $ids
  fi
  if [ -n "${PROFILE:-}" ]; then
    aws iam remove-role-from-instance-profile --instance-profile-name "$PROFILE" --role-name "$ROLE"
    aws iam delete-instance-profile --instance-profile-name "$PROFILE"
  fi
  if [ -n "${ROLE:-}" ]; then
    for p in $(aws iam list-role-policies --role-name "$ROLE" --query PolicyNames --output text 2> /dev/null); do aws iam delete-role-policy --role-name "$ROLE" --policy-name "$p"; done
    aws iam detach-role-policy --role-name "$ROLE" --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore
    aws iam delete-role --role-name "$ROLE"
  fi
  [ -n "${SG:-}" ] && for i in $(seq 1 30); do aws ec2 delete-security-group --group-id "$SG" > /dev/null 2>&1 && break; sleep 5; done
  case "${BUCKET:-}" in
    magpie-spurdb-*) aws s3 rm --recursive --only-show-errors "s3://$BUCKET"
      aws s3api list-multipart-uploads --bucket "$BUCKET" --output json | jq -r '.Uploads[]? | [.Key, .UploadId] | @tsv' | while IFS=$'\t' read -r k u; do aws s3api abort-multipart-upload --bucket "$BUCKET" --key "$k" --upload-id "$u"; done
      aws s3api delete-bucket --bucket "$BUCKET" ;;
  esac
  if [ "${SPOT_ROLE_BEFORE:-yes}" = no ] && aws iam get-role --role-name AWSServiceRoleForEC2Spot > /dev/null 2>&1; then
    # refused by AWS while any spot instance of the account lives: then it stays, and the proof shows it
    aws iam delete-service-linked-role --role-name AWSServiceRoleForEC2Spot > /dev/null; sleep 20
  fi
  {
    echo "# $(date -u +%FT%TZ) cleanup of run $RUN"
    echo "## instances"; aws ec2 describe-instances --instance-ids $ids --query 'Reservations[].Instances[].[InstanceId,InstanceType,InstanceLifecycle,State.Name,StateTransitionReason]' --output text 2>&1
    echo "## spot requests of this run that are open or active (none expected)"; aws ec2 describe-spot-instance-requests --filters Name=state,Values=open,active --query "SpotInstanceRequests[?contains('$ids', InstanceId)].[SpotInstanceRequestId,State]" --output text 2>&1
    echo "## volumes tagged Owner=magpie-spurdb (none expected)"; aws ec2 describe-volumes --filters Name=tag:Owner,Values=magpie-spurdb --query 'Volumes[].VolumeId' --output text 2>&1
    echo "## network interfaces of the security group (none expected)"; aws ec2 describe-network-interfaces --filters Name=group-id,Values="$SG" --query 'NetworkInterfaces[].NetworkInterfaceId' --output text 2>&1
    echo "## security group $SG"; aws ec2 describe-security-groups --group-ids "$SG" 2>&1 | head -3
    echo "## instance profile $PROFILE"; aws iam get-instance-profile --instance-profile-name "$PROFILE" 2>&1 | head -3
    echo "## role $ROLE"; aws iam get-role --role-name "$ROLE" 2>&1 | head -3
    echo "## bucket $BUCKET"; aws s3api head-bucket --bucket "$BUCKET" 2>&1 | head -3
    echo "## the spot service role (there before this run: ${SPOT_ROLE_BEFORE:-?})"; aws iam get-role --role-name AWSServiceRoleForEC2Spot --query Role.RoleName --output text 2>&1 | head -3
    echo "## everything tagged Owner=magpie-spurdb (the tagging API can list an ended instance for about an hour)"
    aws resourcegroupstaggingapi get-resources --tag-filters Key=Owner,Values=magpie-spurdb --query 'ResourceTagMappingList[].ResourceARN' --output text 2>&1
    echo "## machines"; cost
  } 2>&1 | scrub > "$proof"
  cat "$proof"
}

case ${1:-} in
  up) up ;;
  launch) launch ;;
  wait-ssm) wait_ssm ;;
  ssm) ssm "$2" "${3:-100}" ;;
  push) push ;;
  sync) push && ssm "aws s3 cp --only-show-errors s3://$BUCKET/in/spurdb.tgz /tmp/spurdb.tgz && tar -C /mnt/nvme/magpie -xzf /tmp/spurdb.tgz && echo unpacked" ;;
  fetch) fetch ;;
  end) aws ec2 terminate-instances --instance-ids "$(inst)" > /dev/null && say "machine $M ends" ;;
  cost) cost ;;
  down) down ;;
  *) sed -n '2,/^set +x/p' "$0" | sed '$d'; exit 2 ;;
esac
