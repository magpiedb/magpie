#!/usr/bin/env bash
# The upgrade in place against a PUBLISHED release (ANU-118, gates N and C; the format step of 0.5.0, ANU-157): the
# old side of this test is the binary that users have, not a build of this repository.
#
#   scripts/upgrade-from-release.sh <new magpie-server> [<work folder>]
#
# <new magpie-server>: a build of this repository. The normal build has format 15 and upgrades a store of a release
# up to 0.4.0 (format 14) by a relink; a build with the test format (16) upgrades it by a rebuild:
#
#   cargo build --release -p magpie-server && scripts/upgrade-from-release.sh target/release/magpie-server
#
# MAGPIE_OLD_VERSION (default 0.4.0): the release of the old side. MAGPIE_OLD_SERVER=<its magpie-server>: use this
# binary (it must say that version); else the script downloads it for this machine from the GitHub release (`gh`)
# and checks its SHA-256 against the SHA256SUMS of the release. Then:
#   1. the old server makes a store and takes runs over OTLP (scripts/send-trace.sh);
#   2. the new `upgrade --check` says that the store needs an upgrade, and changes no file;
#   3. the new server does not start on it, and changes no file;
#   4. an upgrade killed after each of its steps before the last: the old server opens the store and answers every span;
#   5. the upgrade: every span is there; the old server is now refused, and changes no file;
#   6. the new server answers every span and takes a new run;
#   7. `--undo --lose-writes`: the old server opens the store and answers the spans of step 1.
# Exit code 0: every check passed. Needs bash, curl, shasum or sha256sum, tar (and gh for the download). Linux
# x64/arm64 and macOS arm64.
set -euo pipefail

fail() { echo "upgrade-from-release: FAILED: $*" >&2; exit 1; }
new=${1:?usage: scripts/upgrade-from-release.sh <new magpie-server> [<work folder>]}
[ -x "$new" ] || fail "no program $new"
new=$(cd "$(dirname "$new")" && pwd)/$(basename "$new")
here=$(cd "$(dirname "$0")" && pwd)
work=${2:-$(mktemp -d)}
mkdir -p "$work"
work=$(cd "$work" && pwd)
store=$work/store

ver=${MAGPIE_OLD_VERSION:-0.4.0}
if [ -n "${MAGPIE_OLD_SERVER:-}" ]; then
  [ -x "$MAGPIE_OLD_SERVER" ] || fail "MAGPIE_OLD_SERVER: no program $MAGPIE_OLD_SERVER"
  old=$(cd "$(dirname "$MAGPIE_OLD_SERVER")" && pwd)/$(basename "$MAGPIE_OLD_SERVER")
else
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) asset=magpie-server-$ver-macos-arm64.tar.gz ;;
    Linux-x86_64) asset=magpie-server-$ver-linux-x64.tar.gz ;;
    Linux-aarch64) asset=magpie-server-$ver-linux-arm64.tar.gz ;;
    *) fail "no magpie-server $ver for $(uname -s)-$(uname -m)" ;;
  esac
  if [ ! -x "$work/old/magpie-server" ]; then
    mkdir -p "$work/download" "$work/old"
    gh release download "v$ver" --repo magpiedb/magpie --dir "$work/download" --pattern "$asset" --pattern SHA256SUMS --clobber
    want=$(awk -v a="$asset" '$2 == a || $2 == "*" a { print $1 }' "$work/download/SHA256SUMS")
    if command -v sha256sum > /dev/null; then got=$(sha256sum "$work/download/$asset" | awk '{print $1}'); else got=$(shasum -a 256 "$work/download/$asset" | awk '{print $1}'); fi  # (the tool is chosen again below)
    [ -n "$want" ] && [ "$want" = "$got" ] || fail "$asset: SHA-256 $got, and SHA256SUMS of the release says '$want'"
    tar -xzf "$work/download/$asset" -C "$work/old"
    found=$(find "$work/old" -type f -name magpie-server | head -n 1)
    [ -n "$found" ] || fail "no magpie-server in $asset"
    [ "$found" = "$work/old/magpie-server" ] || mv "$found" "$work/old/magpie-server"
  fi
  old=$work/old/magpie-server
fi
"$old" --version | grep -qF "$ver" || fail "$old --version does not say $ver: $("$old" --version)"
echo "upgrade-from-release: old: $("$old" --version | head -n 1)"
echo "upgrade-from-release: new: $("$new" --version | head -n 1)"

pid= url= log=
# start <binary> <log> [flags]: the server in the background on ports it picks (sets pid and url).
start() {
  local bin=$1; log=$2; shift 2
  : > "$log"  # there before the first look below, also when the background job starts late
  "$bin" --dir "$store" --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 "$@" 2> "$log" &
  pid=$!
  local i=0 port=
  while [ -z "$port" ]; do
    # The start message of this build, or the start line of the old one.
    port=$(sed -En 's!.*http://127\.0\.0\.1:([0-9]+)( \(OTLP/HTTP\)|, OTLP/gRPC).*!\1!p' "$log")
    [ -n "$port" ] && break
    kill -0 "$pid" 2> /dev/null || { cat "$log" >&2; fail "$bin stopped at its start"; }
    i=$((i + 1))
    [ "$i" -le 240 ] || { kill "$pid"; fail "$bin printed no start line in 120 s"; }
    sleep 0.5
  done
  url=http://127.0.0.1:$port
}
stop() {
  kill -TERM "$pid"
  local code=0
  wait "$pid" || code=$?
  [ "$code" = 0 ] || { cat "$log" >&2; fail "the server ended with $code after SIGTERM, want 0"; }
}
# refused <binary> <log> [flags]: the server must not start; its message is in <log>.
refused() {
  local bin=$1 out=$2; shift 2
  if "$bin" --dir "$store" --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 "$@" > /dev/null 2> "$out"; then fail "$bin started on the store, want a refusal"; fi
}
count() { curl -fsS -X POST "$url/v1/count" -H 'content-type: application/json' -d '{"filter":{}}' | sed -n 's/.*"count":\([0-9][0-9]*\).*/\1/p'; }
# A commit comes 0.5 s after a write: wait until the count is what was sent.
wait_count() {
  local want=$1 i=0 c=
  while :; do
    c=$(count)
    [ "$c" = "$want" ] && return 0
    i=$((i + 1))
    [ "$i" -le 120 ] || fail "the server at $url has $c spans, want $want"
    sleep 0.5
  done
}
# Every file of the store folder with its SHA-256, but the lock files (a start touches them).
if command -v sha256sum > /dev/null; then sha="sha256sum"; else sha="shasum -a 256"; fi
sums() {
  (cd "$store" && find . -type f ! -name '.magpie-writer.lock' ! -name '.tantivy-*.lock' -print0 | sort -z | xargs -0 $sha)
}
same() { [ "$1" = "$(sums)" ] || fail "$2: a file of the store folder changed"; }

rm -rf "$store"
# 1. The $ver server makes the store.
start "$old" "$work/old-1.log"
"$here/send-trace.sh" --url "$url" --count 20 --fail > /dev/null
"$here/send-trace.sh" --url "$url" --count 5 --text "the kettle of order 7 leaks" > /dev/null
sleep 1.5
spans=$(count)
[ -n "$spans" ] && [ "$spans" -gt 0 ] || fail "the $ver server has no span after 25 runs"
stop
echo "upgrade-from-release: 1. the $ver server stored $spans spans"

# 2. The check of the new build.
before=$(sums)
"$new" upgrade --check --dir "$store" > "$work/check.json" 2> "$work/check.err" || { cat "$work/check.err" >&2; fail "upgrade --check failed"; }
if grep -q '"needed":false' "$work/check.json"; then
  echo "upgrade-from-release: SKIPPED from step 2: $new has the store format of $ver (nothing to upgrade)."
  exit 0
fi
grep -q '"needed":true' "$work/check.json" && grep -q '"from":14' "$work/check.json" || fail "upgrade --check: $(cat "$work/check.json")"
head -n 1 "$work/check.err" | grep -q "needs an upgrade" || fail "the first line of --check: $(head -n 1 "$work/check.err")"
same "$before" "upgrade --check"
echo "upgrade-from-release: 2. --check: needs an upgrade, no file changed"

# 3. The new server does not start.
refused "$new" "$work/new-refused.log"
grep -q "magpie-server upgrade --dir $store" "$work/new-refused.log" || { cat "$work/new-refused.log" >&2; fail "the refused start does not name the command"; }
same "$before" "the refused start of the new server"
echo "upgrade-from-release: 3. the new server does not start, names the command, no file changed"

# 4. An upgrade killed after each step before the one that moves the record (12 steps: scripts cannot read the list,
# crates/core/tests/upgrade_relink.rs holds it): the old server opens the store and answers every span, each time.
for step in 1 2 3 4 5 6 7 8 9 10 11 12; do
  MAGPIE_UPGRADE_ABORT_AT_STEP=$step "$new" upgrade --dir "$store" > /dev/null 2> "$work/killed.err" && fail "the upgrade with MAGPIE_UPGRADE_ABORT_AT_STEP=$step ended well"
  [ "$step" -lt 2 ] || ls "$store" | grep -q '^gen-' || fail "the upgrade killed at step $step left no gen- folder (the step numbers changed?)"
  start "$old" "$work/old-2.log"
  wait_count "$spans"
  stop
done
echo "upgrade-from-release: 4. after an upgrade killed at each of 12 steps the $ver server answers $spans spans"

# 5. The upgrade. (It removes the folder of the killed one first.)
"$new" upgrade --dir "$store" > "$work/upgrade.json" 2> "$work/upgrade.err" || { cat "$work/upgrade.err" >&2; fail "the upgrade failed"; }
grep -Eq '"kind":"(relink|rebuild)"' "$work/upgrade.json" || fail "the answer of the upgrade: $(cat "$work/upgrade.json")"
head -n 1 "$work/upgrade.err" | grep -q "upgraded:" || fail "the first line of the upgrade: $(head -n 1 "$work/upgrade.err")"
after=$(sums)
refused "$old" "$work/old-refused.log"
same "$after" "the refused start of the $ver server"
echo "upgrade-from-release: 5. upgraded; the $ver server is refused ($(head -c 160 "$work/old-refused.log" | tr '\n' ' ')...), no file changed"

# 6. The new server.
start "$new" "$work/new-1.log"
wait_count "$spans"
"$here/send-trace.sh" --url "$url" --count 1 > /dev/null
sleep 1.5
more=$(count)
[ "$more" -gt "$spans" ] || fail "the new server took no new run ($more spans)"
stop
echo "upgrade-from-release: 6. the new server answers $spans spans and took a run ($more spans)"

# 7. Back to the old release.
"$new" upgrade --undo --dir "$store" > /dev/null 2> "$work/undo-refused.err" && fail "--undo with later writes ended well without --lose-writes"
grep -q -- "--lose-writes" "$work/undo-refused.err" || fail "the refused undo does not name --lose-writes"
"$new" upgrade --undo --lose-writes --dir "$store" > "$work/undo.json" 2> "$work/undo.err" || { cat "$work/undo.err" >&2; fail "the undo failed"; }
start "$old" "$work/old-3.log"
wait_count "$spans"
stop
echo "upgrade-from-release: 7. after --undo --lose-writes the $ver server answers $spans spans"
echo "upgrade-from-release: OK"
