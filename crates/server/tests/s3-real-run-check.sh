#!/usr/bin/env bash
# Checks of scripts/s3-real-run.sh and of the S3 test program that a normal test run cannot make: what a stop in
# the middle leaves in the bucket, what a shell trace prints, what a wrong prefix deletes, what a missing
# permission does. Each check starts the REAL script or the REAL test program against a MinIO of this check.
#
#   MINIO_BIN=<path to minio> crates/server/tests/s3-real-run-check.sh [<out.jsonl>]     (from the repo root)
#   ONLY="stop-tee-int trace" ... s3-real-run-check.sh        only these checks
#
# Needs bash, the AWS CLI, jq, python3 and cargo. Prints one line per check and one JSON line per check into
# <out.jsonl>; exit 1 if a check failed. The checks (F88, the review of the run script):
#
#   trace           `bash -x` and SHELLOPTS=xtrace on the script with canary keys: no trace line holds a key.
#   stop-file-int   Ctrl-C (SIGINT to the whole process group, as a terminal sends it) 20 s into the tests, the
#   stop-tee-int    output in a file, and through `| tee` (tee ends at the same signal, so the script's next
#   stop-tee-hup    line goes into a dead pipe); the same with SIGHUP (the terminal is closed) and SIGTERM.
#   stop-file-term  After each: nothing is left under the prefix of the run, and no server of the run lives.
#   stop-dry-run    The same Ctrl-C on the dry run (`--minio`): the script's own MinIO must outlive the signal,
#                   or the cleanup has no service to talk to.
#   prefix-root     The test program with S3_TEST_PREFIX=/ : it must not start, and the objects of "someone else"
#   prefix-used     in the bucket stay. The same for a prefix that holds an object already.
#   permission      A credential that may not list unfinished uploads (the cleanup needs it): the script stops
#                   BEFORE the tests, says which permission is missing, and leaves nothing.
#
# The MinIO of the check runs in a session of its own (a signal to a script's group does not reach it) and is
# stopped by its pid at the end. A script under test is started as a terminal starts it: in a process group of
# its own, with the signals at their defaults (a command that a script starts in the background has SIGINT
# ignored, and bash cannot trap a signal that was ignored at its start).
set -uo pipefail
out=${1:-/dev/null}
: "${MINIO_BIN:?set MINIO_BIN to the minio binary}"
[ -x "$MINIO_BIN" ] || { echo "MINIO_BIN=$MINIO_BIN: no such program" >&2; exit 2; }
for tool in aws jq python3 cargo; do
  command -v "$tool" > /dev/null || { echo "$tool is not installed" >&2; exit 2; }
done
root=$(cd "$(dirname "$0")/../../.." && pwd)
script=$root/scripts/s3-real-run.sh
real_aws=$(command -v aws)
work=$(mktemp -d "${TMPDIR:-/tmp}/magpie-s3-check.XXXXXXXX") || exit 2
[ "$out" = /dev/null ] || : > "$out"

# Test values, clearly not real keys.
export AWS_ACCESS_KEY_ID=magpie-check-user AWS_SECRET_ACCESS_KEY=magpie-check-not-a-secret AWS_REGION=us-east-1
unset AWS_SESSION_TOKEN AWS_PROFILE AWS_ENDPOINT_URL AWS_ENDPOINT_URL_S3 S3_ENDPOINT S3_BUCKET S3_TEST_BUCKET S3_TEST_PREFIX S3_TEST_ENDPOINT
bucket=magpie-check
mkdir -p "$work/minio/$bucket"   # a folder in the data folder is a bucket
MINIO_ROOT_USER=$AWS_ACCESS_KEY_ID MINIO_ROOT_PASSWORD=$AWS_SECRET_ACCESS_KEY MINIO_BROWSER=off \
  python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' "$MINIO_BIN" server --address 127.0.0.1:0 "$work/minio" > "$work/minio.log" 2>&1 &
minio_pid=$!
trap 'kill "$minio_pid" 2> /dev/null; wait "$minio_pid" 2> /dev/null; rm -rf "$work"' EXIT
port=
for _ in $(seq 1 150); do
  port=$(sed -n 's/.*API: http:\/\/127\.0\.0\.1:\([0-9][0-9]*\).*/\1/p' "$work/minio.log" | head -n 1)
  [ -n "$port" ] && [ "$port" != 0 ] && break
  kill -0 "$minio_pid" 2> /dev/null || { cat "$work/minio.log" >&2; exit 2; }
  sleep 0.2
done
[ -n "$port" ] || { echo "the MinIO of the check did not name its port" >&2; exit 2; }
endpoint=http://127.0.0.1:$port

cli() { "$real_aws" --endpoint-url "$endpoint" --region us-east-1 --no-cli-pager --output json s3api "$@"; }
for _ in $(seq 1 100); do cli list-objects-v2 --bucket "$bucket" --max-items 1 > /dev/null 2>&1 && break; sleep 0.3; done

# How many objects, versions and unfinished uploads are under a prefix of the bucket.
under() {
  local v u
  v=$(cli list-object-versions --bucket "$bucket" --prefix "$1" | jq '[(.Versions // []), (.DeleteMarkers // [])] | add | length')
  u=$(cli list-multipart-uploads --bucket "$bucket" --prefix "$1" | jq '.Uploads // [] | length')
  echo $(( ${v:-0} + ${u:-0} ))
}
# The prefix that a run of the script named in its log.
prefix_of() { sed -n 's/.*the prefix of this run: s3:\/\/[^/]*\/\(magpie-real-[^/ ]*\)\/.*/\1/p' "$1" | head -n 1; }

# Starts a command as a terminal does, waits for a text in a file, waits some more, sends a signal to the whole
# process group, and prints the exit status of the command ("timeout": it did not end in 5 minutes and was killed).
cat > "$work/group.py" << 'EOF'
import os, signal, subprocess, sys, time
sig, delay, marker, log, cmd = sys.argv[1], float(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5]
def as_a_terminal():
    os.setsid()
    for s in (signal.SIGINT, signal.SIGHUP, signal.SIGTERM, signal.SIGPIPE):
        signal.signal(s, signal.SIG_DFL)
p = subprocess.Popen(["bash", "-c", cmd], preexec_fn=as_a_terminal)
end, seen = time.time() + 1200, False
while time.time() < end and p.poll() is None and not seen:
    try:
        seen = marker in open(log, errors="replace").read()
    except OSError:
        pass
    time.sleep(0.5)
if not seen:
    if p.poll() is None:
        os.killpg(p.pid, signal.SIGKILL)
    print("no-marker")
    sys.exit(0)
time.sleep(delay)
os.killpg(p.pid, getattr(signal, sig))
try:
    print(p.wait(timeout=300))
except subprocess.TimeoutExpired:
    os.killpg(p.pid, signal.SIGKILL)
    print("timeout")
EOF

failed=0
report() { # name, ok|FAILED, text
  printf 'check %s ... %s%s\n' "$1" "$2" "${3:+: $3}"
  [ "$2" = ok ] || failed=1
  jq -cn --arg check "$1" --arg result "$2" --arg detail "${3:-}" '{check: $check, result: $result, detail: $detail}' >> "$out"
}
wanted() { [ -z "${ONLY:-}" ] && return 0; case " $ONLY " in *" $1 "*) return 0 ;; esac; return 1; }

# ---------- trace ----------
if wanted trace; then
  canary=0
  for how in "bash -x" "env SHELLOPTS=xtrace bash"; do
    AWS_ACCESS_KEY_ID=AKIACHECKCANARY0001 AWS_SECRET_ACCESS_KEY=checkCanarySecretValue123 AWS_SESSION_TOKEN=checkCanaryToken456 S3_BUCKET=some-bucket \
      $how "$script" --endpoint http://127.0.0.1:9 > "$work/trace.out" 2>&1 < /dev/null
    canary=$((canary + $(grep -c -i 'canary' "$work/trace.out")))
  done
  if [ "$canary" = 0 ]; then report trace ok "no line of a trace holds a key, a secret or a token"
  else report trace FAILED "$canary lines of a shell trace hold a canary key, secret or token"; fi
fi

# ---------- a stop in the middle ----------
stop() { # name, signal, how the output is kept (file|tee), the flags of the script
  local name=$1 sig=$2 how=$3 flags=$4 log=$work/$1.log rc prefix left servers cmd
  wanted "$name" || return 0
  # (tee's own output goes nowhere: the pipe from the script to tee is what the check is about.)
  if [ "$how" = tee ]; then cmd="'$script' $flags --only crash_loop 2>&1 | tee '$log' > /dev/null"; else cmd="'$script' $flags --only crash_loop > '$log' 2>&1"; fi
  rc=$(S3_BUCKET=$bucket python3 "$work/group.py" "$sig" 20 "running the S3 tests" "$log" "$cmd" < /dev/null)
  prefix=$(prefix_of "$log")
  if [ -z "$prefix" ] || [ "$rc" = no-marker ] || [ "$rc" = timeout ]; then
    report "$name" FAILED "the run did not get to its tests, or did not end after the signal (status $rc)"; return
  fi
  sleep 3   # a request of a server that was stopped can still arrive
  servers=$(pgrep -f "s3://[^ ]*/$prefix/" | wc -l | tr -d ' ')
  case $flags in
    *--minio*)
      # The bucket went with the script's own MinIO: the script's own words say if the cleanup worked.
      if grep -q 'cleanup: done' "$log" && ! grep -q 'CLEANUP FAILED' "$log" && [ "$servers" = 0 ]; then
        report "$name" ok "after $sig to the group (output: $how): the script says its cleanup is done, no server left, status $rc"
      else
        report "$name" FAILED "after $sig to the group (output: $how): $(grep -c 'CLEANUP FAILED' "$log") CLEANUP FAILED lines, $(grep -c 'cleanup: done' "$log") cleanup-done lines, $servers servers left, status $rc"
      fi ;;
    *)
      left=$(under "$prefix/")
      if [ "$left" = 0 ] && [ "$servers" = 0 ]; then
        report "$name" ok "after $sig to the group (output: $how): 0 objects left under the prefix, no server left, status $rc"
      else
        report "$name" FAILED "after $sig to the group (output: $how): $left objects left under the prefix, $servers servers left, status $rc"
      fi ;;
  esac
}
stop stop-file-int SIGINT file "--endpoint $endpoint --time-scale 1"
stop stop-tee-int SIGINT tee "--endpoint $endpoint --time-scale 1"
stop stop-tee-hup SIGHUP tee "--endpoint $endpoint --time-scale 1"
stop stop-file-term SIGTERM file "--endpoint $endpoint --time-scale 1"
stop stop-dry-run SIGINT file "--minio $MINIO_BIN"

# ---------- the prefix of the test program ----------
harness() { # name, the prefix given, the keys of someone else that must stay
  local name=$1 given=$2 rc before after; shift 2
  wanted "$name" || return 0
  for key in "$@"; do cli put-object --bucket "$bucket" --key "$key" --body "$script" > /dev/null; done
  before=$(under "")
  (cd "$root" && S3_TEST_BUCKET=$bucket S3_TEST_ENDPOINT=$endpoint S3_TEST_PREFIX=$given S3_TESTS=require cargo test --release -p magpie-server --test s3 -- restore_refuses) > "$work/$name.log" 2>&1 < /dev/null
  rc=$?
  after=$(under "")
  if [ "$rc" != 0 ] && [ "$after" = "$before" ] && grep -q 'S3_TEST_PREFIX' "$work/$name.log" && ! grep -q '^test .* ok' "$work/$name.log"; then
    report "$name" ok "S3_TEST_PREFIX=$given is refused before any test (exit $rc); the $before objects of the bucket are there"
  else
    report "$name" FAILED "S3_TEST_PREFIX=$given: exit $rc, $before objects in the bucket before and $after after, $(grep -c '^test .* ok' "$work/$name.log") tests ran"
  fi
  for key in "$@"; do cli delete-object --bucket "$bucket" --key "$key" > /dev/null 2>&1; done
}
harness prefix-root / someone-else-1 someone-else/2 someone-else/deep/3
harness prefix-used used-prefix used-prefix/a-store/manifest/00000000000000000001.json

# ---------- a missing permission ----------
if wanted permission; then
  # An `aws` in front of the real one that refuses one call, as a policy with no s3:ListBucketMultipartUploads does.
  mkdir -p "$work/shim"
  cat > "$work/shim/aws" << EOF
#!/usr/bin/env bash
case " \$* " in
  *" list-multipart-uploads "*) echo "An error occurred (AccessDenied) when calling the ListMultipartUploads operation: Access Denied" >&2; exit 254 ;;
esac
exec "$real_aws" "\$@"
EOF
  chmod +x "$work/shim/aws"
  PATH=$work/shim:$PATH S3_BUCKET=$bucket "$script" --endpoint "$endpoint" --time-scale 1 --only restore_refuses > "$work/permission.log" 2>&1 < /dev/null
  rc=$?
  prefix=$(prefix_of "$work/permission.log")
  left=$(under "${prefix:-magpie-real-}")
  if [ "$rc" = 2 ] && ! grep -q 'running the S3 tests' "$work/permission.log" && grep -q 's3:ListBucketMultipartUploads' "$work/permission.log" && [ "$left" = 0 ]; then
    report permission ok "with no right to list unfinished uploads the script stops before the tests (exit 2), names the permission, and leaves 0 objects"
  else
    report permission FAILED "with no right to list unfinished uploads: exit $rc, the tests $(grep -q 'running the S3 tests' "$work/permission.log" && echo ran || echo 'did not run'), the permission is $(grep -q 's3:ListBucketMultipartUploads' "$work/permission.log" && echo named || echo 'not named'), $left objects left under the prefix"
  fi
fi

exit $failed
