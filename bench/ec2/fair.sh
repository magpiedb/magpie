#!/usr/bin/env bash
# The fair race (bench/FAIR-RUN.md) on ONE dedicated EC2 machine instead of the laptop (2026-12-05, Anurag's yes).
# Built on bench/ec2/aws.sh (F95): the same safe setup. Runs on the laptop with the AWS CLI of its user.
#   - us-east-1, ONE on-demand m7gd.4xlarge (16 vCPU, 64 GiB, 950 GB NVMe), tags Project=magpie-test, Owner=magpie-fair;
#   - no inbound rule: control only through Systems Manager; IMDSv2 only;
#   - instance-initiated shutdown = terminate, and `shutdown -h +600` at the first boot (a 10-hour dead-man switch);
#   - an instance role with the SSM core policy and, on the bucket, GetObject on <prefix>/in/* and PutObject on
#     <prefix>/out/* only (prefix fair-aws/<run>); no GitHub token: the code goes as a git bundle through the bucket;
#   - `down` deletes the instance, profile, role, security group and every object of the prefix (the private data set
#     too), then lists and describes each to prove it is gone. The bucket stays.
#
#   bench/ec2/fair.sh up                 security group, role + profile, upload (bundle, words, data hashes, real-wildchat), launch
#   bench/ec2/fair.sh launch             the instance only, after a refused launch
#   bench/ec2/fair.sh wait-ssm           until Systems Manager answers
#   bench/ec2/fair.sh ssm '<shell>' [s]  run a command on the machine, print its output (account id removed)
#   bench/ec2/fair.sh push <name> <file> upload a file to <prefix>/in/<name> (a new bundle, a script)
#   bench/ec2/fair.sh fetch <dir>        the machine packs /mnt/nvme/out (account id and host names removed) to
#                                        <prefix>/out/out.tar.gz; it is unpacked to $NOTES/<dir>
#   bench/ec2/fair.sh cost               hours since the launch x 0.8543 USD (the on-demand price of the type)
#   bench/ec2/fair.sh down               ALWAYS at the end: delete everything, write $NOTES/cleanup-proof.txt
# USER_DATA=<file>: another first boot (results/anu118-finish/scripts/user-data.sh); NO_DATA=1: no data set is uploaded.
# State (resource ids, never the account id): $NOTES/state.env. Never prints a key or the account id.
set +x
set -uo pipefail
REGION=us-east-1
BUCKET=${BUCKET:-magpie-s3-test-20261205-70dd16ae}
TYPE=m7gd.4xlarge
PRICE=0.8543   # USD per hour, on-demand, Linux, us-east-1 (the AWS price list, 2026-12-05)
NOTES=${NOTES:-$HOME/magpie-work-notes/2026-12-05/fair-aws}
STATE=$NOTES/state.env
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TAGS='{Key=Project,Value=magpie-test},{Key=Owner,Value=magpie-fair}'
aws() { command aws --region $REGION --no-cli-pager "$@"; }
say() { printf 'fair-ec2: %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }
acct_of_caller() { aws sts get-caller-identity --query Account --output text; }
scrub() { local a; a=$(acct_of_caller); sed "s/$a/<account>/g"; }
[ -f "$STATE" ] && . "$STATE"
save() { printf '%s=%q\n' "$1" "$2" >> "$STATE"; eval "$1=\$2"; }

policy() {   # the bucket: read the inputs of this run, write its outputs; nothing else of the bucket
  cat << EOF
{"Version":"2012-10-17","Statement":[
 {"Sid":"ListTheInputsOfTheRun","Effect":"Allow","Action":"s3:ListBucket","Resource":"arn:aws:s3:::$BUCKET","Condition":{"StringLike":{"s3:prefix":["$PREFIX/in/*"]}}},
 {"Sid":"ReadTheInputs","Effect":"Allow","Action":"s3:GetObject","Resource":"arn:aws:s3:::$BUCKET/$PREFIX/in/*"},
 {"Sid":"WriteTheResults","Effect":"Allow","Action":"s3:PutObject","Resource":"arn:aws:s3:::$BUCKET/$PREFIX/out/*"}]}
EOF
}

up() {
  [ -z "${RUN:-}" ] || die "state exists ($STATE): run down first"
  [ -n "${BRANCH:-}" ] || die "BRANCH=<the branch to run> is needed"
  mkdir -p "$NOTES"
  : > "$STATE"
  save RUN "fair-$(date -u +%Y%m%dT%H%M)-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
  save PREFIX "fair-aws/$RUN"
  say "run $RUN; bucket $BUCKET; prefix $PREFIX"
  local vpc ami
  vpc=$(aws ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId' --output text)
  ami=$(aws ssm get-parameter --name /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-arm64 --query Parameter.Value --output text)
  save AMI "$ami"

  # The inputs: the code (a git bundle of the branch and of the branches named in EXTRA_REFS), the macOS word list, the
  # sha256 of the laptop's data sets, and real-wildchat (a private data set: this prefix only, deleted by `down`).
  local d; d=$(mktemp -d)
  git -C "$ROOT" bundle create "$d/repo.bundle" "$BRANCH" ${EXTRA_REFS:-} 2> /dev/null || die "bundle"
  git -C "$ROOT" rev-parse "$BRANCH" > "$d/BRANCH_SHA"
  cp /usr/share/dict/words "$d/words"
  local files=(repo.bundle BRANCH_SHA words)
  if [ "${NO_DATA:-0}" = 0 ]; then   # NO_DATA=1: a run that makes its data sets itself (with USER_DATA)
    mkdir -p "$d/data/real-wildchat"
    (cd "$ROOT" && shasum -a 256 data/dev/spans.ndjson data/dev/truth.json data/small/spans.ndjson data/small/truth.json \
      data/heavy/spans.ndjson data/heavy/truth.json data/real-wildchat/spans.ndjson data/real-wildchat/truth.json) > "$d/data.sha256"
    cp -c "$ROOT/data/real-wildchat/spans.ndjson" "$ROOT/data/real-wildchat/truth.json" "$d/data/real-wildchat/" 2> /dev/null \
      || cp "$ROOT/data/real-wildchat/spans.ndjson" "$ROOT/data/real-wildchat/truth.json" "$d/data/real-wildchat/"
    files+=(data.sha256 data/real-wildchat/spans.ndjson data/real-wildchat/truth.json)
  fi
  (cd "$d" && shasum -a 256 "${files[@]}" > SHA256SUMS)
  aws s3 cp --only-show-errors --recursive "$d/" "s3://$BUCKET/$PREFIX/in/" || die "upload"
  cp "$d/SHA256SUMS" "$NOTES/in-SHA256SUMS"
  rm -rf "$d"

  save SG "$(aws ec2 create-security-group --group-name "magpie-test-$RUN" --description 'magpie fair race: no inbound rule' --vpc-id "$vpc" \
    --tag-specifications "ResourceType=security-group,Tags=[$TAGS]" --query GroupId --output text)" || die "security group"
  save ROLE "magpie-test-$RUN"
  aws iam create-role --role-name "$ROLE" --tags Key=Project,Value=magpie-test Key=Owner,Value=magpie-fair \
    --assume-role-policy-document '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}' > /dev/null || die "role"
  aws iam attach-role-policy --role-name "$ROLE" --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore || die "ssm policy"
  aws iam put-role-policy --role-name "$ROLE" --policy-name fair-run --policy-document "$(policy)" || die "run policy"
  save PROFILE "magpie-test-$RUN"
  aws iam create-instance-profile --instance-profile-name "$PROFILE" --tags Key=Project,Value=magpie-test Key=Owner,Value=magpie-fair > /dev/null || die "profile"
  aws iam add-role-to-instance-profile --instance-profile-name "$PROFILE" --role-name "$ROLE" || die "profile role"
  launch
}

launch() {   # the instance only (again after a refused launch: the rest of `up` is in the state file)
  [ -z "${INSTANCE:-}" ] || die "instance $INSTANCE exists already"
  local vpc subnet ud id="" i
  vpc=$(aws ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId' --output text)
  subnet=$(aws ec2 describe-subnets --filters Name=vpc-id,Values=$vpc Name=availability-zone,Values=us-east-1a --query 'Subnets[0].SubnetId' --output text)
  ud=$(mktemp)
  sed -e "s#@BUCKET@#$BUCKET#" -e "s#@PREFIX@#$PREFIX#" "${USER_DATA:-$ROOT/bench/ec2/fair-user-data.sh}" > "$ud"
  for i in $(seq 1 20); do   # a new instance profile takes some seconds to be usable; a new account can say PendingVerification
    id=$(aws ec2 run-instances --image-id "$AMI" --instance-type $TYPE --count 1 \
      --iam-instance-profile Name="$PROFILE" \
      --network-interfaces "DeviceIndex=0,SubnetId=$subnet,Groups=$SG,AssociatePublicIpAddress=true,DeleteOnTermination=true" \
      --instance-initiated-shutdown-behavior terminate \
      --metadata-options HttpTokens=required,HttpEndpoint=enabled,HttpPutResponseHopLimit=1 \
      --block-device-mappings '[{"DeviceName":"/dev/xvda","Ebs":{"VolumeSize":40,"VolumeType":"gp3","DeleteOnTermination":true,"Encrypted":true}}]' \
      --user-data "file://$ud" \
      --tag-specifications "ResourceType=instance,Tags=[$TAGS,{Key=Name,Value=magpie-test-$RUN}]" "ResourceType=volume,Tags=[$TAGS]" "ResourceType=network-interface,Tags=[$TAGS]" \
      --query 'Instances[0].InstanceId' --output text 2> "$NOTES/run-instances.err") && break
    grep -qE 'Invalid IAM Instance Profile|PendingVerification' "$NOTES/run-instances.err" || { rm -f "$ud"; scrub < "$NOTES/run-instances.err" >&2; die "run-instances"; }
    sleep 10
  done
  rm -f "$ud"
  [ -n "$id" ] && [ "$id" != None ] || die "no instance"
  save INSTANCE "$id"
  save LAUNCHED "$(date -u +%FT%TZ)"
  say "instance $INSTANCE ($TYPE) launched at $LAUNCHED"
}

wait_ssm() {
  local i
  for i in $(seq 1 90); do
    [ "$(aws ssm describe-instance-information --filters Key=InstanceIds,Values="$INSTANCE" --query 'InstanceInformationList[0].PingStatus' --output text 2> /dev/null)" = Online ] && { say "SSM online"; return 0; }
    sleep 10
  done
  die "SSM did not come online"
}

ssm() {   # ssm '<shell>' [timeout seconds]
  local cmd=$1 to=${2:-600} cid st i
  cid=$(aws ssm send-command --instance-ids "$INSTANCE" --document-name AWS-RunShellScript \
    --parameters "$(jq -n --arg c "$cmd" --arg t "$to" '{commands: [$c], executionTimeout: [$t]}')" --query Command.CommandId --output text) || die "send-command"
  for i in $(seq 1 $((to / 2 + 30))); do
    sleep 2
    st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$INSTANCE" --query Status --output text 2> /dev/null)
    case $st in Success|Failed|Cancelled|TimedOut) break ;; esac
  done
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$INSTANCE" --query '[StandardOutputContent,StandardErrorContent]' --output text | scrub
  [ "$st" = Success ]
}

push() { aws s3 cp --only-show-errors "$2" "s3://$BUCKET/$PREFIX/in/$1" && say "pushed $1"; }

fetch() {   # fetch <dir>: the account id and the machine's names and addresses are replaced in every file before it leaves
  local to=${1:?a folder name}
  ssm "set -e; cd /mnt/nvme; a=\$(aws sts get-caller-identity --query Account --output text 2>/dev/null || true); h=\$(hostname); hs=\$(hostname -s);
    ips=\$(hostname -I); rm -rf pack && cp -r out pack;
    [ -z \"\$a\" ] || find pack -type f -exec sed -i -e \"s/\$a/<account>/g\" {} +;
    find pack -type f -exec sed -i -e \"s/\$h/<host>/g\" -e \"s/\$hs/<host>/g\" {} +;
    for ip in \$ips; do find pack -type f -exec sed -i \"s/\$ip/<ip>/g\" {} +; done;
    if [ -n \"\$a\" ]; then ! grep -rl -e \"\$a\" pack; fi; tar -czf out.tar.gz -C pack .;
    aws s3 cp --only-show-errors out.tar.gz s3://$BUCKET/$PREFIX/out/out.tar.gz; echo packed" 900 || die "pack"
  mkdir -p "$NOTES/$to"
  aws s3 cp --only-show-errors "s3://$BUCKET/$PREFIX/out/out.tar.gz" "$NOTES/$to.tar.gz" && tar -xzf "$NOTES/$to.tar.gz" -C "$NOTES/$to"
  local a; a=$(acct_of_caller)
  if grep -rl "$a" "$NOTES/$to" > /dev/null; then die "the account id is in a fetched file"; fi
  say "fetched to $NOTES/$to"
}

cost() {
  local end=${TERMINATED:-$(date -u +%FT%TZ)} s e
  s=$(date -j -u -f %Y-%m-%dT%H:%M:%SZ "$LAUNCHED" +%s); e=$(date -j -u -f %Y-%m-%dT%H:%M:%SZ "$end" +%s)
  node -e 'const h = (process.argv[2] - process.argv[1]) / 3600; console.log(`${h.toFixed(2)} h x ${process.argv[3]} USD/h = ${(h * process.argv[3]).toFixed(2)} USD (the instance; the EBS disk, S3 and traffic are a few cents)`)' "$s" "$e" "$PRICE"
}

empty_prefix() {   # every object, version, delete marker and unfinished upload under s3://$BUCKET/$1
  local p=$1 round j
  [ -n "$p" ] && [ "$p" != / ] && [ "${p#fair-aws/fair-}" != "$p" ] || die "refusing prefix '$p'"
  for round in 1 2 3 4 5; do
    aws s3api list-multipart-uploads --bucket "$BUCKET" --prefix "$p" --output json | jq -r '.Uploads[]? | [.Key, .UploadId] | @tsv' |
      while IFS=$'\t' read -r k u; do aws s3api abort-multipart-upload --bucket "$BUCKET" --key "$k" --upload-id "$u"; done
    j=$(aws s3api list-object-versions --bucket "$BUCKET" --prefix "$p" --output json)
    [ "$(jq '[(.Versions // [])[], (.DeleteMarkers // [])[]] | length' <<< "${j:-{\}}")" = 0 ] && return 0
    jq -c '[(.Versions // [])[], (.DeleteMarkers // [])[]] | map({Key, VersionId}) | range(0; length; 1000) as $i | {Objects: .[$i:$i + 1000], Quiet: true}' <<< "$j" |
      while IFS= read -r b; do aws s3api delete-objects --bucket "$BUCKET" --delete "$b" > /dev/null; done
    sleep 2
  done
}

down() {
  local proof=$NOTES/cleanup-proof.txt
  : > "$proof"
  if [ -n "${INSTANCE:-}" ]; then
    aws ec2 terminate-instances --instance-ids "$INSTANCE" > /dev/null
    aws ec2 wait instance-terminated --instance-ids "$INSTANCE"
    [ -n "${TERMINATED:-}" ] || save TERMINATED "$(date -u +%FT%TZ)"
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
  if [ -n "${SG:-}" ]; then
    local i
    for i in $(seq 1 30); do aws ec2 delete-security-group --group-id "$SG" 2> /dev/null && break; sleep 10; done
  fi
  [ -n "${PREFIX:-}" ] && empty_prefix "$PREFIX/"
  {
    echo "# $(date -u +%FT%TZ) cleanup of run $RUN"
    echo "## instance $INSTANCE"; aws ec2 describe-instances --instance-ids "$INSTANCE" --query 'Reservations[].Instances[].[InstanceId,InstanceType,State.Name,StateTransitionReason]' --output text 2>&1
    echo "## volumes attached to the instance"; aws ec2 describe-volumes --filters Name=attachment.instance-id,Values="$INSTANCE" --query 'Volumes[].VolumeId' --output text 2>&1
    echo "## network interfaces of the security group"; aws ec2 describe-network-interfaces --filters Name=group-id,Values="$SG" --query 'NetworkInterfaces[].NetworkInterfaceId' --output text 2>&1
    echo "## security group $SG"; aws ec2 describe-security-groups --group-ids "$SG" 2>&1 | head -3
    echo "## instance profile $PROFILE"; aws iam get-instance-profile --instance-profile-name "$PROFILE" 2>&1 | head -3
    echo "## role $ROLE"; aws iam get-role --role-name "$ROLE" 2>&1 | head -3
    echo "## everything tagged Project=magpie-test that is not terminated"; aws ec2 describe-instances --filters Name=tag:Project,Values=magpie-test Name=instance-state-name,Values=pending,running,stopping,stopped,shutting-down --query 'Reservations[].Instances[].InstanceId' --output text 2>&1
    aws ec2 describe-volumes --filters Name=tag:Project,Values=magpie-test --query 'Volumes[].VolumeId' --output text 2>&1
    aws ec2 describe-security-groups --filters Name=tag:Project,Values=magpie-test --query 'SecurityGroups[].GroupId' --output text 2>&1
    echo "## s3://$BUCKET/$PREFIX/ objects and versions, delete markers, unfinished uploads"
    aws s3api list-object-versions --bucket "$BUCKET" --prefix "$PREFIX/" --query '[length(Versions || `[]`), length(DeleteMarkers || `[]`)]' --output text 2>&1
    aws s3api list-multipart-uploads --bucket "$BUCKET" --prefix "$PREFIX/" --query 'length(Uploads || `[]`)' --output text 2>&1
    echo "## the bucket stays: $BUCKET"; aws s3api head-bucket --bucket "$BUCKET" > /dev/null 2>&1 && echo "present"
    echo "## cost: $(cost)"
  } 2>&1 | scrub >> "$proof"
  cat "$proof"
}

case ${1:-} in
  up) up ;;
  launch) launch ;;
  wait-ssm) wait_ssm ;;
  ssm) ssm "$2" "${3:-600}" ;;
  push) push "$2" "$3" ;;
  fetch) fetch "${2:-out}" ;;
  cost) cost ;;
  down) down ;;
  *) sed -n '2,/^set +x/p' "$0" | sed '$d'; exit 2 ;;
esac
