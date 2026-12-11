#!/usr/bin/env bash
# The test of magpie-server on ONE EC2 machine, as a company would run it (docs/FINDINGS.md, the EC2 section).
# Runs on the laptop with the AWS CLI of its user. Every resource is tagged Project=magpie-test,
# Owner=magpie-main-session, lives in us-east-1, and is deleted by `down` (also after a failure).
#
#   bench/ec2/aws.sh up                  security group (no inbound rule), role + instance profile, upload, launch
#   bench/ec2/aws.sh launch              the instance only, after `up` was refused at the launch
#   bench/ec2/aws.sh ssm '<shell>'       run a command on the machine through Systems Manager, print its output
#   bench/ec2/aws.sh step1|step2         start a step on the machine (systemd-run; it goes on without this laptop)
#   bench/ec2/aws.sh drop-run-policy     take the policy of step 1 off the role: step 2 runs with the writer
#                                        policy of docs/S3.md section 7 only
#   bench/ec2/aws.sh fetch               the machine packs /mnt/nvme/out (cleaned of the account id and host
#                                        names, pack-out.sh) into deploy/<run>/out/; it is downloaded to $NOTES/out.
#                                        The machine packs by itself too, every 20 min and at its shutdown: a fetch
#                                        after the machine is gone gets that last copy
#   bench/ec2/aws.sh down                terminate, delete profile, role, policies, security group and every object
#                                        of the run in the bucket; list and describe each to prove it is gone
# State (resource ids, never the account id): $NOTES/state.env. Never prints a key or the account id.
#
# KIND=scale (the 1 B spans run of bench/scale, README.md "The scale run"): TYPE, NOTES and DEADMAN (minutes) set the
# machine; no S3 store policy, only the deploy prefix of the run. Then:
#   bench/ec2/aws.sh code <git ref>      upload a git archive of <ref> and the harness of this checkout (bench/scale,
#                                        bench/ec2) as code-<sha12>; `up` does it for main
#   bench/ec2/aws.sh build <sha12>       build magpie-scale of that code on the machine (scale-build.sh, detached)
#   bench/ec2/aws.sh start <unit> '<sh>' run a shell command on the machine as a systemd unit (it goes on alone)
set +x
set -uo pipefail
REGION=us-east-1
BUCKET=${BUCKET:-magpie-s3-test-20261205-70dd16ae}
KIND=${KIND:-deploy}
TYPE=${TYPE:-m7gd.2xlarge}
DEADMAN=${DEADMAN:-240}
NOTES=${NOTES:-$HOME/magpie-work-notes/2026-12-05/ec2-deploy}
STATE=$NOTES/state.env
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TAGS='{Key=Project,Value=magpie-test},{Key=Owner,Value=magpie-main-session}'
aws() { command aws --region $REGION --no-cli-pager "$@"; }
say() { printf 'ec2: %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }
acct_of_caller() { aws sts get-caller-identity --query Account --output text; }
scrub() { local a; a=$(acct_of_caller); sed "s/$a/<account>/g"; }
[ -f "$STATE" ] && . "$STATE"
save() { printf '%s=%q\n' "$1" "$2" >> "$STATE"; eval "$1=\$2"; }

policy_run() {   # docs/S3.md section 8, the object actions only for prefixes of a run script that starts 15 min to 4 h from
  # now (the machine builds first): the prefixes of runs of other sessions in this bucket, made before, are not in it
  local res=() h
  for h in 0 1 2 3 4; do res+=("\"arn:aws:s3:::$BUCKET/magpie-real-$(date -u -v+15M -v+${h}H +%Y%m%dT%H)*\""); done
  local IFS=,
  cat << EOF
{"Version":"2012-10-17","Statement":[
 {"Sid":"ListTheBucketOfTheRun","Effect":"Allow","Action":["s3:ListBucket","s3:ListBucketVersions","s3:ListBucketMultipartUploads"],"Resource":"arn:aws:s3:::$BUCKET"},
 {"Sid":"ObjectsOfTheRunOnly","Effect":"Allow","Action":["s3:GetObject","s3:PutObject","s3:DeleteObject","s3:DeleteObjectVersion","s3:AbortMultipartUpload"],"Resource":[${res[*]}]}]}
EOF
}
policy_store() {   # docs/S3.md section 7, the writer, word for word, for the prefix of step 2
  local P=$STORE_PREFIX
  cat << EOF
{"Version":"2012-10-17","Statement":[
 {"Sid":"ListTheStore","Effect":"Allow","Action":"s3:ListBucket","Resource":"arn:aws:s3:::$BUCKET","Condition":{"StringLike":{"s3:prefix":["$P/manifest/*","$P/seg/*","$P/probe/*"]}}},
 {"Sid":"ReadTheStore","Effect":"Allow","Action":"s3:GetObject","Resource":["arn:aws:s3:::$BUCKET/$P/manifest/*","arn:aws:s3:::$BUCKET/$P/seg/*","arn:aws:s3:::$BUCKET/$P/probe/*"]},
 {"Sid":"WriteAndCleanUp","Effect":"Allow","Action":["s3:PutObject","s3:DeleteObject"],"Resource":["arn:aws:s3:::$BUCKET/$P/manifest/*","arn:aws:s3:::$BUCKET/$P/seg/*","arn:aws:s3:::$BUCKET/$P/probe/*"]},
 {"Sid":"GiveUpAMultipartUpload","Effect":"Allow","Action":"s3:AbortMultipartUpload","Resource":"arn:aws:s3:::$BUCKET/$P/seg/*"}]}
EOF
}
policy_deploy() {
  cat << EOF
{"Version":"2012-10-17","Statement":[
 {"Sid":"ReadTheCode","Effect":"Allow","Action":"s3:GetObject","Resource":"arn:aws:s3:::$BUCKET/deploy/$RUN/in/*"},
 {"Sid":"WriteTheResults","Effect":"Allow","Action":"s3:PutObject","Resource":"arn:aws:s3:::$BUCKET/deploy/$RUN/out/*"}]}
EOF
}

up() {
  [ -z "${RUN:-}" ] || die "state exists ($STATE): run down first"
  mkdir -p "$NOTES"
  : > "$STATE"
  save RUN "ec2-$(date -u +%Y%m%dT%H%M)-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
  save KIND "$KIND"
  save TYPE "$TYPE"
  [ "$KIND" = scale ] || save STORE_PREFIX "magpie-ec2-${RUN#ec2-}/store"
  say "run $RUN ($KIND, $TYPE); bucket $BUCKET; store prefix ${STORE_PREFIX:-none}"
  local vpc subnet ami
  vpc=$(aws ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId' --output text)
  subnet=$(aws ec2 describe-subnets --filters Name=vpc-id,Values=$vpc Name=availability-zone,Values=us-east-1a --query 'Subnets[0].SubnetId' --output text)
  ami=$(aws ssm get-parameter --name /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-arm64 --query Parameter.Value --output text)
  save AMI "$ami"

  if [ "$KIND" = scale ]; then
    upload_code "${CODE_REF:-origin/main}"
  else
  # The code: a git archive of main, and the test tools of this run (the files of this change that are not on main).
  local d; d=$(mktemp -d)
  save MAIN_SHA "$(git -C "$ROOT" rev-parse main)"
  git -C "$ROOT" archive --format=tar.gz -o "$d/magpie-main.tar.gz" main
  tar -czf "$d/tools.tar.gz" -C "$ROOT" crates/server/e2e/replay.mjs crates/server/e2e/check.mjs crates/server/e2e/mapping.mjs bench/ec2
  cp /usr/share/dict/words "$d/words"
  (cd "$d" && shasum -a 256 magpie-main.tar.gz tools.tar.gz words > SHA256SUMS)
  for f in SHA256SUMS magpie-main.tar.gz tools.tar.gz words; do aws s3 cp --only-show-errors "$d/$f" "s3://$BUCKET/deploy/$RUN/in/$f" || die "upload $f"; done
  cp "$d/SHA256SUMS" "$NOTES/deploy-SHA256SUMS"
  rm -rf "$d"
  fi

  save SG "$(aws ec2 create-security-group --group-name "magpie-test-$RUN" --description 'magpie test: no inbound rule' --vpc-id "$vpc" \
    --tag-specifications "ResourceType=security-group,Tags=[$TAGS]" --query GroupId --output text)" || die "security group"
  save ROLE "magpie-test-$RUN"
  aws iam create-role --role-name "$ROLE" --tags Key=Project,Value=magpie-test Key=Owner,Value=magpie-main-session \
    --assume-role-policy-document '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}' > /dev/null || die "role"
  aws iam attach-role-policy --role-name "$ROLE" --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore || die "ssm policy"
  if [ "$KIND" != scale ]; then
    aws iam put-role-policy --role-name "$ROLE" --policy-name run-s3 --policy-document "$(policy_run)" || die "run policy"
    aws iam put-role-policy --role-name "$ROLE" --policy-name store --policy-document "$(policy_store)" || die "store policy"
  fi
  aws iam put-role-policy --role-name "$ROLE" --policy-name deploy --policy-document "$(policy_deploy)" || die "deploy policy"
  save PROFILE "magpie-test-$RUN"
  aws iam create-instance-profile --instance-profile-name "$PROFILE" --tags Key=Project,Value=magpie-test Key=Owner,Value=magpie-main-session > /dev/null || die "profile"
  aws iam add-role-to-instance-profile --instance-profile-name "$PROFILE" --role-name "$ROLE" || die "profile role"

  launch
}

launch() {   # the instance only (again after a refused launch: the rest of `up` is in the state file)
  [ -z "${INSTANCE:-}" ] || die "instance $INSTANCE exists already"
  local vpc subnet
  vpc=$(aws ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId' --output text)
  subnet=$(aws ec2 describe-subnets --filters Name=vpc-id,Values=$vpc Name=availability-zone,Values=us-east-1a --query 'Subnets[0].SubnetId' --output text)
  local ud; ud=$(mktemp)
  if [ "$KIND" = scale ]; then
    sed -e "s/@BUCKET@/$BUCKET/" -e "s/@RUN@/$RUN/" -e "s/@CODE@/$CODE/" -e "s/@DEADMAN@/$DEADMAN/" "$ROOT/bench/ec2/scale-user-data.sh" > "$ud"
  else
    sed -e "s/@BUCKET@/$BUCKET/" -e "s/@RUN@/$RUN/" "$ROOT/bench/ec2/user-data.sh" > "$ud"
  fi
  # pack-out.sh goes into the user data as /usr/local/bin/magpie-pack-out (the machine packs its results by itself)
  local ud2; ud2=$(mktemp)
  awk -v f="$ROOT/bench/ec2/pack-out.sh" '$0 == "@PACK_OUT@" {
      print "cat > /usr/local/bin/magpie-pack-out <<'"'"'PACK_EOF'"'"'"; while ((getline l < f) > 0) print l; print "PACK_EOF"
      print "chmod 755 /usr/local/bin/magpie-pack-out"; n++; next } { print } END { if (n != 1) exit 1 }' "$ud" > "$ud2" || { rm -f "$ud" "$ud2"; die "user data: no @PACK_OUT@ line"; }
  mv "$ud2" "$ud"
  local id="" i
  for i in $(seq 1 20); do   # a new instance profile takes some seconds to be usable
    id=$(aws ec2 run-instances --image-id "$AMI" --instance-type $TYPE --count 1 \
      --iam-instance-profile Name="$PROFILE" \
      --network-interfaces "DeviceIndex=0,SubnetId=$subnet,Groups=$SG,AssociatePublicIpAddress=true,DeleteOnTermination=true" \
      --instance-initiated-shutdown-behavior terminate \
      --metadata-options HttpTokens=required,HttpEndpoint=enabled,HttpPutResponseHopLimit=1 \
      --block-device-mappings '[{"DeviceName":"/dev/xvda","Ebs":{"VolumeSize":30,"VolumeType":"gp3","DeleteOnTermination":true,"Encrypted":true}}]' \
      --user-data "file://$ud" \
      --tag-specifications "ResourceType=instance,Tags=[$TAGS,{Key=Name,Value=magpie-test-$RUN}]" "ResourceType=volume,Tags=[$TAGS]" "ResourceType=network-interface,Tags=[$TAGS]" \
      --query 'Instances[0].InstanceId' --output text 2> "$NOTES/run-instances.err") && break
    grep -q 'Invalid IAM Instance Profile' "$NOTES/run-instances.err" || { rm -f "$ud"; scrub < "$NOTES/run-instances.err" >&2; die "run-instances"; }
    sleep 5
  done
  rm -f "$ud"
  [ -n "$id" ] || die "no instance"
  save INSTANCE "$id"
  save LAUNCHED "$(date -u +%FT%TZ)"
  say "instance $INSTANCE launched at $LAUNCHED"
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

step() {   # step1 | step2
  case $1 in
    step1) ssm "systemd-run --unit=magpie-step1 --setenv=HOME=/root bash /mnt/nvme/magpie/bench/ec2/s3-run.sh $BUCKET" ;;
    step2) ssm "systemd-run --unit=magpie-step2 --setenv=HOME=/root bash /mnt/nvme/magpie/bench/ec2/user-run.sh $BUCKET $STORE_PREFIX" ;;
  esac
}

fetch() {
  # Packed on the machine (pack-out.sh): the account id (read there, at run time) and the machine's names and
  # addresses are replaced in every file before it leaves. The machine also packs by itself every 20 minutes and at
  # its shutdown: when it is gone (the dead-man switch ended it), the last copy it made is downloaded.
  local st
  st=$(aws ec2 describe-instances --instance-ids "$INSTANCE" --query 'Reservations[0].Instances[0].State.Name' --output text 2> /dev/null)
  case $st in shutting-down)
    say "the machine is $st: waiting for its last pack and its end"
    aws ec2 wait instance-terminated --instance-ids "$INSTANCE"
    st=terminated ;;
  esac
  if [ "$st" = running ]; then
    # this checkout's pack-out.sh, sent with the command: also a machine made before the script was installed
    ssm "set -e; echo $(base64 < "$ROOT/bench/ec2/pack-out.sh" | tr -d '\n') | base64 -d > /tmp/magpie-pack-out.sh; bash /tmp/magpie-pack-out.sh $BUCKET $RUN" 300 || die "pack"
  else
    say "the machine is ${st:-not found}: the last copy it packed by itself"
  fi
  say "copy of $(aws s3api head-object --bucket "$BUCKET" --key "deploy/$RUN/out/out.tar.gz" --query LastModified --output text 2> /dev/null || echo 'none: nothing was packed')"
  mkdir -p "$NOTES/out"
  aws s3 cp --only-show-errors "s3://$BUCKET/deploy/$RUN/out/out.tar.gz" "$NOTES/out.tar.gz" && tar -xzf "$NOTES/out.tar.gz" -C "$NOTES/out" || die "no copy in the bucket"
  local a; a=$(acct_of_caller)
  if grep -rl "$a" "$NOTES/out" > /dev/null; then die "the account id is in a fetched file"; fi
  say "fetched to $NOTES/out"
}

empty_prefix() {   # every object, version, delete marker and unfinished upload under s3://$BUCKET/$1
  local p=$1 round j
  [ -n "$p" ] && [ "$p" != / ] || die "refusing an empty prefix"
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
    save TERMINATED "$(date -u +%FT%TZ)"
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
  [ -n "${RUN:-}" ] && empty_prefix "deploy/$RUN/"
  if [ -n "${STORE_PREFIX:-}" ]; then empty_prefix "${STORE_PREFIX%/store}/"; fi
  local rp
  for rp in ${RUN_PREFIXES:-}; do empty_prefix "$rp/"; done

  # The proof: each describe and list, as AWS answers now (the account id removed).
  {
    echo "# $(date -u +%FT%TZ) cleanup of run $RUN"
    echo "## instance $INSTANCE"; aws ec2 describe-instances --instance-ids "$INSTANCE" --query 'Reservations[].Instances[].[InstanceId,State.Name,StateTransitionReason]' --output text 2>&1
    echo "## volumes of the run (tag Project=magpie-test, attached to the instance)"; aws ec2 describe-volumes --filters Name=attachment.instance-id,Values="$INSTANCE" --query 'Volumes[].VolumeId' --output text 2>&1
    echo "## network interfaces of the security group"; aws ec2 describe-network-interfaces --filters Name=group-id,Values="$SG" --query 'NetworkInterfaces[].NetworkInterfaceId' --output text 2>&1
    echo "## security group $SG"; aws ec2 describe-security-groups --group-ids "$SG" 2>&1 | head -3
    echo "## instance profile $PROFILE"; aws iam get-instance-profile --instance-profile-name "$PROFILE" 2>&1 | head -3
    echo "## role $ROLE"; aws iam get-role --role-name "$ROLE" 2>&1 | head -3
    echo "## everything tagged Project=magpie-test that is not terminated"; aws ec2 describe-instances --filters Name=tag:Project,Values=magpie-test Name=instance-state-name,Values=pending,running,stopping,stopped,shutting-down --query 'Reservations[].Instances[].InstanceId' --output text 2>&1
    aws ec2 describe-volumes --filters Name=tag:Project,Values=magpie-test --query 'Volumes[].VolumeId' --output text 2>&1
    aws ec2 describe-security-groups --filters Name=tag:Project,Values=magpie-test --query 'SecurityGroups[].GroupId' --output text 2>&1
    for p in "deploy/$RUN/" ${STORE_PREFIX:+"${STORE_PREFIX%/store}/"} ${RUN_PREFIXES:+$(printf '%s/ ' $RUN_PREFIXES)}; do
      echo "## s3://$BUCKET/$p objects, versions, delete markers, unfinished uploads"
      aws s3api list-object-versions --bucket "$BUCKET" --prefix "$p" --query '[length(Versions || `[]`), length(DeleteMarkers || `[]`)]' --output text 2>&1
      aws s3api list-multipart-uploads --bucket "$BUCKET" --prefix "$p" --query 'length(Uploads || `[]`)' --output text 2>&1
    done
  } 2>&1 | scrub >> "$proof"
  cat "$proof"
}

upload_code() {   # code <ref>: a git archive of <ref> and the harness of this checkout, as code-<sha12> (scale)
  local ref=$1 sha d
  sha=$(git -C "$ROOT" rev-parse --verify "$ref^{commit}") || die "no commit $ref"
  local c=${sha:0:12}
  d=$(mktemp -d)
  git -C "$ROOT" archive --format=tar.gz -o "$d/code-$c.tar.gz" "$sha"
  # The harness of this run over the code: bench/scale (with `reopen`) and bench/ec2 of this checkout.
  COPYFILE_DISABLE=1 tar --no-xattrs -czf "$d/tools-$c.tar.gz" -C "$ROOT" bench/scale/Cargo.toml bench/scale/README.md bench/scale/src bench/ec2
  (cd "$d" && shasum -a 256 "code-$c.tar.gz" "tools-$c.tar.gz" > "code-$c.SHA256SUMS")
  for f in "code-$c.SHA256SUMS" "code-$c.tar.gz" "tools-$c.tar.gz"; do aws s3 cp --only-show-errors "$d/$f" "s3://$BUCKET/deploy/$RUN/in/$f" || die "upload $f"; done
  cp "$d/code-$c.SHA256SUMS" "$NOTES/"
  rm -rf "$d"
  save CODE "$c"
  printf 'code %s = %s (%s)\n' "$c" "$sha" "$ref" >> "$NOTES/codes.txt"
  say "code $c ($ref) uploaded"
}

start() {   # start <unit> '<shell>': a systemd unit on the machine, as root, with a high open-file limit
  ssm "systemd-run --unit=$1 -p LimitNOFILE=1048576 --setenv=HOME=/root bash -c $(printf %q "$2") && echo started $1"
}

case ${1:-} in
  up) up ;;
  code) upload_code "$2" ;;
  build) start "build-$2" "set -euo pipefail; d=/mnt/nvme/in/$2; mkdir -p \$d; cd \$d; for f in code-$2.SHA256SUMS code-$2.tar.gz tools-$2.tar.gz; do aws s3 cp --only-show-errors s3://$BUCKET/deploy/$RUN/in/\$f \$f; done; sha256sum -c code-$2.SHA256SUMS; rm -rf /mnt/nvme/tools; mkdir -p /mnt/nvme/tools; tar -xzf tools-$2.tar.gz -C /mnt/nvme/tools; exec bash /mnt/nvme/tools/bench/ec2/scale-build.sh $2 > /mnt/nvme/out/build-$2.log 2>&1" ;;
  start) start "$2" "$3" ;;
  launch) launch ;;
  wait-ssm) wait_ssm ;;
  ssm) ssm "$2" "${3:-600}" ;;
  step1|step2) step "$1" ;;
  drop-run-policy) aws iam delete-role-policy --role-name "$ROLE" --policy-name run-s3 && say "run policy removed" ;;
  fetch) fetch ;;
  down) down ;;
  *) sed -n '2,/^set +x/p' "$0" | sed '$d'; exit 2 ;;
esac
