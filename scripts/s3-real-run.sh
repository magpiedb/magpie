#!/usr/bin/env bash
# One whole run of the S3 tests against a REAL bucket (Amazon S3, or another S3 service), with a limit on what it
# can cost and a cleanup of everything it made. docs/S3.md, section 7.
#
#   S3_BUCKET=<bucket> AWS_REGION=<region> AWS_ACCESS_KEY_ID=... AWS_SECRET_ACCESS_KEY=... scripts/s3-real-run.sh
#
# The bucket must be there already. The run works only under one new prefix in it,
# `magpie-real-<UTC time>-<random>/`, and deletes everything under that prefix at its end: also after a failure and
# after Ctrl-C. It never prints a key, a token or a secret.
#
# What it does, in this order:
#   1. Refuses to start without a bucket, a region, credentials in the environment, the AWS CLI, jq and cargo.
#   2. Asks the service who it is (AWS only) and shows the account, the region and the bucket. `--account <id>`
#      refuses any other account.
#   3. Refuses when anything is under the new prefix already. Installs the cleanup.
#   4. Runs every S3 test of crates/server/tests/s3.rs against the bucket: the writer and reader tests, the
#      loop of kills (`--kills`, default 20), the fence test, the prefix test, and the load with a file above
#      10 MiB (a multipart upload). The fault tests need a proxy on plain HTTP: on AWS they are listed as NOT RUN.
#   5. Looks at the keys with the AWS CLI (a tool that is not Magpie): the store of the prefix test is under
#      exactly the name that was given.
#   6. Deletes every object, every old version, every delete marker and every unfinished multipart upload under
#      the prefix, lists again, and FAILS if anything is left.
#   7. Prints how many requests went to the service (every try on the wire, counted in the processes of the
#      run) and what they cost by the price list. An estimate: see "What it costs" in docs/S3.md.
#
# Flags:
#   --endpoint <url>      a service that is not AWS (plain http is taken as it is)
#   --account <id>        the AWS account the run must be in
#   --kills <n>           how often the crash loop kills the writer (default 20)
#   --max-requests <n>    stop the tests when more requests than this went out (default 400000: under 2 USD of
#                         requests by the price list of us-east-1)
#   --time-scale <n>      every lease and wait of the tests is n times longer (default 4)
#   --only <part>         only the tests whose name holds this (for a short look; a whole run has no --only)
#   --instance-role       take the role of the machine (EC2) when the environment has no credentials
#   --minio <binary>      the dry run: start a MinIO from this binary in a temp folder and run everything against
#                         it, with test keys. Proves the script, says nothing about real S3.
#   --out <file>          where the result goes (default: results are printed only)
# Exit status: 0 only when every test passed (the fault tests may be NOT RUN on a service with TLS), the keys are
# right and the cleanup left nothing.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
endpoint=${S3_ENDPOINT:-} account= kills=20 max_requests=400000 scale= only= instance_role=0 minio_bin= out=
while (($#)); do
  case $1 in
    --endpoint) endpoint=$2; shift 2 ;;
    --account) account=$2; shift 2 ;;
    --kills) kills=$2; shift 2 ;;
    --max-requests) max_requests=$2; shift 2 ;;
    --time-scale) scale=$2; shift 2 ;;
    --only) only=$2; shift 2 ;;
    --instance-role) instance_role=1; shift ;;
    --minio) minio_bin=$2; shift 2 ;;
    --out) out=$2; shift 2 ;;
    -h|--help) sed -n '2,41p' "$0"; exit 0 ;;
    *) echo "s3-real-run: unknown flag $1 (see --help)" >&2; exit 2 ;;
  esac
done

say() { printf 's3-real-run: %s\n' "$*"; }
die() { printf 's3-real-run: %s\n' "$*" >&2; exit 2; }

for tool in aws jq cargo; do
  command -v "$tool" > /dev/null || die "$tool is not installed. The run needs the AWS CLI (the cleanup and the key check), jq and cargo."
done

# A folder of this run only, with a random name: its logs, and the lists of the cleanup.
tmp=$(mktemp -d "${TMPDIR:-/tmp}/magpie-s3-real.XXXXXXXX") || die "cannot make a temp folder"
minio_pid=
bucket=${S3_BUCKET:-}

# ---------- the dry run: a MinIO of this script ----------
if [ -n "$minio_bin" ]; then
  [ -x "$minio_bin" ] || die "--minio $minio_bin: no such program"
  bucket=magpie-dry-run
  mkdir -p "$tmp/minio/$bucket"   # a folder in the data folder is a bucket
  # Test values, clearly not real keys. They replace whatever the caller has: a dry run never uses a real key.
  export AWS_ACCESS_KEY_ID=magpie-dry-run-user AWS_SECRET_ACCESS_KEY=magpie-dry-run-not-a-secret AWS_REGION=us-east-1
  unset AWS_SESSION_TOKEN AWS_PROFILE AWS_ENDPOINT_URL AWS_ENDPOINT_URL_S3
  MINIO_ROOT_USER=$AWS_ACCESS_KEY_ID MINIO_ROOT_PASSWORD=$AWS_SECRET_ACCESS_KEY MINIO_BROWSER=off \
    "$minio_bin" server --address 127.0.0.1:0 "$tmp/minio" > "$tmp/minio.log" 2>&1 &
  minio_pid=$!
  for _ in $(seq 1 150); do
    port=$(sed -n 's/.*API: http:\/\/127\.0\.0\.1:\([0-9][0-9]*\).*/\1/p' "$tmp/minio.log" | head -n 1)
    [ -n "${port:-}" ] && [ "$port" != 0 ] && break
    kill -0 "$minio_pid" 2> /dev/null || { cat "$tmp/minio.log" >&2; rm -rf "$tmp"; die "the MinIO of the dry run ended"; }
    sleep 0.2
  done
  [ -n "${port:-}" ] || { kill "$minio_pid" 2> /dev/null; rm -rf "$tmp"; die "the MinIO of the dry run did not name its port"; }
  endpoint=http://127.0.0.1:$port
  scale=${scale:-1}
  say "DRY RUN against a MinIO of this script on $endpoint. It proves the script. It says nothing about real S3."
fi
scale=${scale:-4}

stop_minio() {
  [ -n "$minio_pid" ] && kill "$minio_pid" 2> /dev/null && wait "$minio_pid" 2> /dev/null
  minio_pid=
}

# ---------- 1: what the run needs ----------
[ -n "$bucket" ] || { stop_minio; rm -rf "$tmp"; die "set S3_BUCKET=<bucket>: a bucket that is there already. The run works only under a new prefix in it."; }
region=${AWS_REGION:-${AWS_DEFAULT_REGION:-}}
[ -n "$region" ] || { stop_minio; rm -rf "$tmp"; die "set AWS_REGION=<the region of the bucket>. Magpie does not look the region up, and without it takes us-east-1."; }
export AWS_REGION=$region
# Credentials as magpie-server reads them (the object_store crate): keys in the environment, or the variables that
# a role sets. Not a profile and not an SSO login: the server cannot read those.
has_keys=0 has_role=0
[ -n "${AWS_ACCESS_KEY_ID:-}" ] && [ -n "${AWS_SECRET_ACCESS_KEY:-}" ] && has_keys=1
{ [ -n "${AWS_WEB_IDENTITY_TOKEN_FILE:-}" ] && [ -n "${AWS_ROLE_ARN:-}" ]; } && has_role=1
[ -n "${AWS_CONTAINER_CREDENTIALS_RELATIVE_URI:-}${AWS_CONTAINER_CREDENTIALS_FULL_URI:-}" ] && has_role=1
if [ $has_keys = 0 ] && [ $has_role = 0 ] && [ $instance_role = 0 ]; then
  stop_minio; rm -rf "$tmp"
  die "no credentials in the environment. Set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (and AWS_SESSION_TOKEN for a session), or run where a role sets its variables, or give --instance-role on EC2. A profile or an SSO login alone does not work: magpie-server cannot read them. From a profile: eval \"\$(aws configure export-credentials --profile <name> --format env)\"."
fi
if [ -n "${AWS_PROFILE:-}" ] && [ $has_keys = 0 ] && [ $has_role = 0 ]; then
  stop_minio; rm -rf "$tmp"
  die "AWS_PROFILE is set, but magpie-server does not read profiles. Export the keys of the profile: eval \"\$(aws configure export-credentials --profile \"\$AWS_PROFILE\" --format env)\"."
fi
case $endpoint in
  ''|http://*|https://*) ;;
  *) stop_minio; rm -rf "$tmp"; die "--endpoint must start with http:// or https://" ;;
esac

# The AWS CLI with the same credentials (it reads the same variables), the same region and the same endpoint. It
# is the tool of the checks and of the cleanup: not Magpie's own code.
s3api() {
  echo call >> "$tmp/cli-calls"   # counted in a file: many of these calls run in a subshell
  if [ -n "$endpoint" ]; then
    aws --endpoint-url "$endpoint" --region "$region" --no-cli-pager --output json s3api "$@"
  else
    aws --region "$region" --no-cli-pager --output json s3api "$@"
  fi
}

# ---------- 2: who and where ----------
if [ -z "$endpoint" ]; then
  me=$(aws --region "$region" --no-cli-pager --output json sts get-caller-identity 2> "$tmp/sts.err") || { cat "$tmp/sts.err" >&2; rm -rf "$tmp"; die "the credentials are not accepted (sts get-caller-identity failed)"; }
  got_account=$(jq -r .Account <<< "$me")
  if [ -n "$account" ] && [ "$account" != "$got_account" ]; then
    rm -rf "$tmp"; die "the credentials are of account $got_account, not of --account $account"
  fi
  say "AWS account $got_account, region $region, bucket $bucket"
else
  say "service $endpoint, region $region, bucket $bucket"
fi
s3api head-bucket --bucket "$bucket" > /dev/null 2> "$tmp/head.err" || { cat "$tmp/head.err" >&2; stop_minio; rm -rf "$tmp"; die "the bucket $bucket cannot be reached with these credentials in region $region (it must be there already; the run makes no bucket)"; }

# ---------- 3: a new prefix, and the cleanup ----------
prefix=magpie-real-$(date -u +%Y%m%dT%H%M%SZ)-$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')
under=$(s3api list-object-versions --bucket "$bucket" --prefix "$prefix/" --max-items 1 2> "$tmp/list.err") || { cat "$tmp/list.err" >&2; stop_minio; rm -rf "$tmp"; die "cannot list the bucket (the cleanup needs s3:ListBucketVersions)"; }
if [ "$(jq '[(.Versions // []), (.DeleteMarkers // [])] | add | length' <<< "${under:-{\}}")" != 0 ]; then
  stop_minio; rm -rf "$tmp"; die "something is under $prefix/ already: the run only works under a prefix that is new"
fi

# Deletes everything under the prefix: unfinished multipart uploads, then every version and delete marker (in a
# bucket with no versioning these are the objects themselves, with the version "null"). Lists again after each
# round, because a request of a killed server can still arrive. 0: nothing is left.
sweep() {
  local round left uploads line key id errors
  for round in 1 2 3 4 5 6 7 8 9 10 11 12; do
    s3api list-multipart-uploads --bucket "$bucket" --prefix "$prefix/" > "$tmp/uploads.json" 2> "$tmp/sweep.err" || return 1
    [ -s "$tmp/uploads.json" ] || echo '{}' > "$tmp/uploads.json"
    uploads=$(jq '.Uploads // [] | length' "$tmp/uploads.json")
    jq -c '.Uploads // [] | .[]' "$tmp/uploads.json" | while IFS= read -r line; do
      key=$(jq -r .Key <<< "$line") id=$(jq -r .UploadId <<< "$line")
      s3api abort-multipart-upload --bucket "$bucket" --key "$key" --upload-id "$id" > /dev/null 2>> "$tmp/sweep.err"
    done
    s3api list-object-versions --bucket "$bucket" --prefix "$prefix/" > "$tmp/versions.json" 2> "$tmp/sweep.err" || return 1
    [ -s "$tmp/versions.json" ] || echo '{}' > "$tmp/versions.json"
    left=$(jq '[(.Versions // []), (.DeleteMarkers // [])] | add | length' "$tmp/versions.json")
    if [ "$left" = 0 ] && [ "$uploads" = 0 ]; then
      return 0
    fi
    swept=$((swept + left))
    # At most 1,000 per request; each answer is read for the objects it could not delete.
    jq -c '[(.Versions // []), (.DeleteMarkers // [])] | add | map({Key, VersionId}) | range(0; length; 1000) as $i | {Objects: .[$i:$i + 1000], Quiet: true}' "$tmp/versions.json" > "$tmp/batches.jsonl"
    while IFS= read -r line; do
      printf '%s' "$line" > "$tmp/batch.json"
      s3api delete-objects --bucket "$bucket" --delete "file://$tmp/batch.json" > "$tmp/deleted.json" 2>> "$tmp/sweep.err" || return 1
      [ -s "$tmp/deleted.json" ] || echo '{}' > "$tmp/deleted.json"
      errors=$(jq '.Errors // [] | length' "$tmp/deleted.json")
      [ "$errors" = 0 ] || { say "the service did not delete $errors objects: $(jq -c '[.Errors[] | .Code] | unique' "$tmp/deleted.json")" >&2; return 1; }
    done < "$tmp/batches.jsonl"
    sleep 1
  done
  return 1
}

test_pid= swept=0 cleaned=0
cleanup() {
  [ $cleaned = 1 ] && return
  cleaned=1
  trap '' INT TERM   # the cleanup itself is not stopped halfway by a second Ctrl-C
  if [ -n "$test_pid" ]; then
    # The tests run in a process group of their own (cargo, the test program, its servers). All of it must be
    # gone before the bucket is emptied: a server that lives on would write again.
    kill -TERM -- "-$test_pid" 2> /dev/null
    for _ in $(seq 1 50); do
      kill -0 -- "-$test_pid" 2> /dev/null || break
      sleep 0.2
    done
    kill -KILL -- "-$test_pid" 2> /dev/null
    wait "$test_pid" 2> /dev/null
    test_pid=
  fi
  say "cleanup: deleting everything under s3://$bucket/$prefix/ ..."
  if sweep; then
    say "cleanup: done. $swept objects and versions deleted; a new list of versions and of unfinished uploads under the prefix is empty."
    clean_ok=1
  else
    clean_ok=0
    say "CLEANUP FAILED. Objects may be left under s3://$bucket/$prefix/ and cost money. Look at them and delete them:" >&2
    say "  aws s3api list-object-versions --bucket $bucket --prefix $prefix/" >&2
    say "  aws s3api list-multipart-uploads --bucket $bucket --prefix $prefix/" >&2
    [ -s "$tmp/sweep.err" ] && sed 's/^/  /' "$tmp/sweep.err" >&2
  fi
  stop_minio
}
clean_ok=0
trap 'say "stopped"; cleanup; rm -rf "$tmp"; exit 130' INT TERM
trap 'cleanup; rm -rf "$tmp"' EXIT

say "the prefix of this run: s3://$bucket/$prefix/"

# ---------- 4: the tests ----------
say "building the tests ..."
(cd "$root" && cargo test --release -p magpie-server --test s3 --no-run) > "$tmp/build.log" 2>&1 || { tail -n 30 "$tmp/build.log" >&2; say "the build failed" >&2; exit 1; }
say "running the S3 tests (crash loop: $kills kills; times x$scale; at most $max_requests requests) ..."
set -m   # job control: the tests get a process group of their own, which the cleanup can stop as a whole
(
  cd "$root" || exit 1
  export S3_TEST_BUCKET=$bucket S3_TEST_PREFIX=$prefix S3_TEST_TIME_SCALE=$scale S3_TESTS=require S3_CRASH_KILLS=$kills
  export S3_TEST_MAX_REQUESTS=$max_requests S3_TEST_KEEP=1 S3_TEST_RESULT=$tmp/result.json
  [ -n "$endpoint" ] && export S3_TEST_ENDPOINT=$endpoint
  # The stores, caches and logs of the tests go into the folder of this run: it is deleted at the end, also
  # when the tests are stopped in the middle and cannot delete their own folder.
  mkdir -p "$tmp/work" && export TMPDIR=$tmp/work
  unset MINIO_BIN
  # shellcheck disable=SC2086
  exec cargo test --release -p magpie-server --test s3 -- $only
) > "$tmp/tests.log" 2>&1 &
test_pid=$!
set +m
wait "$test_pid"
tests_rc=$?
test_pid=
grep -E '^test |^test result|^cleanup|^requests' "$tmp/tests.log" | cut -c 1-400
[ $tests_rc = 0 ] || { say "THE TESTS FAILED (exit $tests_rc). The whole output:" >&2; cat "$tmp/tests.log" >&2; }

# ---------- 5: the keys, seen by another tool ----------
keys_ok=1
if [ -z "$only" ] || grep -q '^test a_prefix_with_special_characters ... ok' "$tmp/tests.log"; then
  want="$prefix/s02/team%prod/manifest/"
  got=$(s3api list-objects-v2 --bucket "$bucket" --prefix "$want" --max-items 5 2> /dev/null | jq -r '.Contents // [] | .[0].Key // ""')
  case $got in
    "$want"*) say "key check: the AWS CLI finds the manifests of the prefix test under exactly s02/team%prod/manifest/" ;;
    *) keys_ok=0; say "KEY CHECK FAILED: the AWS CLI finds no object under $want (the store of the prefix test is under another name)" >&2 ;;
  esac
fi

# ---------- 6: the cleanup ----------
cleanup

# ---------- 7: requests and cost, and the result ----------
# Prices: S3 Standard, US East (N. Virginia), price list of 2026-11-29: 0.005 USD per 1,000 PUT, COPY, POST and
# LIST requests; 0.0004 USD per 1,000 GET and other requests; DELETE is free. Another region has other prices.
# Not in the sum: storage (the objects live for the time of the run), data out of AWS to this machine, KMS.
calls=$(wc -l < "$tmp/cli-calls" | tr -d ' ')
if [ -s "$tmp/result.json" ]; then
  jq -r --argjson calls "$calls" '
    .wire as $w
    | ($w.put + $w.multipartParts + $w.multipartCalls + $w.list + $w.other) as $t1
    | ($w.get + $w.head) as $t2
    | "requests on the wire: \($t1) PUT/POST/LIST (put \($w.put), multipart parts \($w.multipartParts), multipart start/end \($w.multipartCalls), list \($w.list), other \($w.other)); \($t2) GET/HEAD; \($w.delete + $w.deleteBatches) DELETE (free); \($w.failed) of all had no answer or an error status",
      "plus \($calls) calls of the AWS CLI by this script (checks and cleanup; a list or a delete of many objects can be several requests)",
      "estimated request cost at us-east-1 prices: \((($t1 + $calls) * 0.005 / 1000 + $t2 * 0.0004 / 1000) * 10000 | round / 10000) USD (an estimate: a killed server is counted up to its last status look; storage and data transfer are not in it)"
  ' "$tmp/result.json" | while IFS= read -r line; do say "$line"; done
else
  say "no request count: the tests did not write their result" >&2
fi

ok=1
[ $tests_rc = 0 ] && [ $keys_ok = 1 ] && [ $clean_ok = 1 ] || ok=0
if [ -n "$out" ] && [ -s "$tmp/result.json" ]; then
  jq --argjson ok "$ok" --argjson clean "$clean_ok" --argjson keys "$keys_ok" --argjson swept "$swept" --argjson calls "$calls" --arg kills "$kills" \
    '. + {ok: ($ok == 1), keyCheck: ($keys == 1), cleanup: {nothingLeft: ($clean == 1), deleted: $swept}, awsCliCalls: $calls, crashKills: ($kills | tonumber)}' "$tmp/result.json" > "$out" && say "result: $out"
fi
if [ $ok = 1 ]; then
  say "PASS: every test that ran passed, the keys are right, nothing is left in the bucket."
  exit 0
fi
say "FAIL (tests: exit $tests_rc; key check: $keys_ok; cleanup: $clean_ok)" >&2
exit 1
