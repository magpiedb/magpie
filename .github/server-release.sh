#!/bin/sh
# The downloads of magpie-server: the 4 archives for GitHub Releases and the Docker image (docs/RELEASE.md, step 6).
# .github/workflows/server-release.yml runs these commands, and a person can run them by hand the same way.
#
#   build <platform>                    a release build: prints the path of the binary on its last line. <platform>:
#                                       macos-arm64, macos-x64 (cargo, macOS 11.0 and newer), linux-x64, linux-arm64
#                                       (cargo zigbuild for glibc 2.17: the binary runs on most Linux systems since
#                                       2014; zig and cargo-zigbuild on the PATH). Symbols stripped.
#   pack <platform> <binary> <dir>      <dir>/magpie-server-<version>-<platform>.tar.gz (.github/server-release.py)
#   test <archive>                      `inspect` (the checks of the publish gate on this archive), then unpack it into a
#                                       new temp folder and `smoke` the binary there
#   smoke <binary>                      start it on a new store and ports it picks, `smoke-url`, stop it with SIGTERM
#                                       (exit 0), start it again on the same store (the trace is still there), stop.
#                                       Only sh, curl, sed, grep, mktemp: it also runs in an old system (CentOS 7)
#   smoke-url <url>                     against a running server: /healthz, send a trace (OTLP/JSON), find it by
#                                       text and by a failed tool call, the viewer at /
#   image-test <image> [<platform>]     run the image (docker, --cidfile: only that container is removed), wait for its
#                                       health check, check the user, `smoke-url`, stop (exit 0), start again (the store
#                                       is kept), then the same with TLS on another port (the health check follows)
#   sums <dir> | check <ref> <dir> | inspect <archive> | ref <ref> | version     see .github/server-release.py
#   --self-test                         the archive cases of .github/server-release.py (no build, no server)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
py() { python3 -I "$here/server-release.py" "$@"; }
fail() { echo "server-release: $*" >&2; exit 1; }

# The trace of docs/guide/quick-start.md: a model call, and a tool call that failed.
TRACE='{"resourceSpans": [{"resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "support-bot"}}]},
 "scopeSpans": [{"spans": [
  {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174", "name": "chat gpt-4o",
   "startTimeUnixNano": "1764500000000000000", "endTimeUnixNano": "1764500002000000000",
   "attributes": [{"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}},
    {"key": "gen_ai.request.model", "value": {"stringValue": "gpt-4o"}},
    {"key": "gen_ai.prompt", "value": {"stringValue": "What is your refund policy?"}}]},
  {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b175", "parentSpanId": "eee19b7ec3c1b174",
   "name": "execute_tool lookup_order", "startTimeUnixNano": "1764500000500000000", "endTimeUnixNano": "1764500001000000000",
   "status": {"code": 2, "message": "order service timeout"},
   "attributes": [{"key": "gen_ai.operation.name", "value": {"stringValue": "execute_tool"}}]}]}]}]}'

# count <url>: the answer of the text count (the trace has the phrase once).
count() { curl -sS "$1/v1/count" -d '{"filter": {"text": {"phrase": "refund policy"}}}'; }

# wait_count <url>: the trace is found after the next commit (0.5 s, and the commit itself): wait up to 30 s.
wait_count() {
  i=0
  while [ "$(count "$1")" != '{"count":1}' ]; do
    i=$((i + 1))
    [ "$i" -le 60 ] || fail "$1: the trace was not found in 30 s: $(count "$1")"
    sleep 0.5
  done
}

smoke_url() {
  u=$1
  h=$(curl -sS "$u/healthz") || fail "$u/healthz: no answer"
  [ "$h" = ok ] || fail "$u/healthz answered '$h', want ok"
  a=$(printf '%s' "$TRACE" | curl -sS "$u/v1/traces" -H 'content-type: application/json' --data-binary @-)
  [ "$a" = '{}' ] || fail "$u/v1/traces answered '$a', want {} (every span stored)"
  wait_count "$u"
  f=$(curl -sS "$u/v1/traces/find" -d '{"anySpan": [{"kind": "tool_call", "hasError": true}], "limit": 10}')
  case "$f" in
    '{"count":1,"traces":[{"traceId":"5b8efff798038103d269b633813fc60c"'*) ;;
    *) fail "$u/v1/traces/find answered '$f', want the trace" ;;
  esac
  v=$(curl -sS -o /dev/null -w '%{http_code} %{content_type}' "$u/")
  case "$v" in
    "200 text/html"*) ;;
    *) fail "$u/: the viewer answered '$v', want 200 text/html" ;;
  esac
  echo "server-release: $u: healthz ok, trace stored, found by text and by the failed tool call, viewer 200"
}

# start <binary> <store> <log>: start the server in the background on ports it picks (sets pid and url).
start() {
  "$1" --dir "$2" --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 2> "$3" &
  pid=$!
  i=0 port=
  while [ -z "$port" ]; do
    port=$(sed -n 's/.*OTLP\/HTTP and query API on http:\/\/127\.0\.0\.1:\([0-9][0-9]*\),.*/\1/p' "$3")
    [ -n "$port" ] && break
    kill -0 "$pid" 2> /dev/null || { cat "$3" >&2; fail "$1 stopped at its start"; }
    i=$((i + 1))
    [ "$i" -le 120 ] || { kill "$pid"; fail "$1 printed no start line in 60 s"; }
    sleep 0.5
  done
  url=http://127.0.0.1:$port
}

# stop: SIGTERM, then the exit code must be 0 (the store is closed).
stop() {
  kill -TERM "$pid"
  code=0
  wait "$pid" || code=$?
  [ "$code" = 0 ] || { cat "$log" >&2; fail "the server ended with $code after SIGTERM, want 0"; }
}

smoke() {
  bin=$1
  [ -x "$bin" ] || fail "no program $bin"
  "$bin" --help > /dev/null || fail "$bin --help failed: the program does not start on this system"
  t=$(mktemp -d)
  log=$t/server.log
  start "$bin" "$t/traces" "$log"
  smoke_url "$url"
  stop
  start "$bin" "$t/traces" "$log"
  c=$(count "$url")
  [ "$c" = '{"count":1}' ] || fail "after a restart the store answered '$c', want {\"count\":1}"
  stop
  rm -rf "$t"
  echo "server-release: smoke of $bin passed (start, write, find, viewer, stop, restart with the data, stop; exit 0 each)"
}

build() {
  case "$1" in
    macos-arm64) target=aarch64-apple-darwin ;;
    macos-x64) target=x86_64-apple-darwin ;;
    linux-x64) target=x86_64-unknown-linux-gnu ;;
    linux-arm64) target=aarch64-unknown-linux-gnu ;;
    *) fail "unknown platform '$1': macos-arm64, macos-x64, linux-x64 or linux-arm64" ;;
  esac
  cd "$root"
  # Without the symbol table the binary is about a third of the size; panics still name the file and line.
  export CARGO_PROFILE_RELEASE_STRIP=symbols
  case "$1" in
    macos-*) MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked -p magpie-server --target "$target" >&2 ;;
    # zig links against the glibc 2.17 symbols: the binary needs no newer glibc than that (checked by `pack`).
    linux-*) cargo zigbuild --release --locked -p magpie-server --target "$target.2.17" >&2 ;;
  esac
  echo "${CARGO_TARGET_DIR:-$root/target}/$target/release/magpie-server"
}

test_archive() {
  a=$1
  py inspect "$a"
  t=$(mktemp -d)
  tar -xzf "$a" -C "$t"
  name=$(basename "$a" .tar.gz)
  bin=$t/$name/magpie-server
  (cd "$t/$name" && smoke "$bin")
  rm -rf "$t"
}

# health <cid>: wait up to 90 s for the health check of the image to pass.
health() {
  i=0
  while :; do
    s=$(docker inspect -f '{{.State.Health.Status}}' "$1")
    [ "$s" = healthy ] && break
    i=$((i + 1))
    [ "$i" -le 90 ] || { docker logs "$1" >&2; fail "the container is $s after 90 s, want healthy"; }
    sleep 1
  done
}

image_test() {
  image=$1
  plat=${2:-}
  t=$(mktemp -d)
  trap 'if [ -s "$t/cid" ]; then docker rm -f -v "$(cat "$t/cid")" > /dev/null; fi; if [ -s "$t/cid-tls" ]; then docker rm -f -v "$(cat "$t/cid-tls")" > /dev/null; fi; rm -rf "$t"' EXIT
  user=$(docker image inspect -f '{{.Config.User}}' "$image")
  [ "$user" = magpie ] || fail "$image runs as '$user', want magpie (not root)"
  # The health check runs every 2 s here (30 s in the image): the test does not wait for nothing.
  docker run -d --cidfile "$t/cid" ${plat:+--platform "$plat"} --health-interval 2s -p 127.0.0.1::4318 "$image" > /dev/null
  cid=$(cat "$t/cid")
  health "$cid"
  uid=$(docker exec "$cid" id -u)
  [ "$uid" = 10001 ] || fail "the server runs as uid $uid, want 10001"
  url=http://$(docker port "$cid" 4318/tcp | head -1)
  smoke_url "$url"
  docker stop -t 30 "$cid" > /dev/null
  code=$(docker inspect -f '{{.State.ExitCode}}' "$cid")
  [ "$code" = 0 ] || { docker logs "$cid" >&2; fail "the container ended with $code after docker stop, want 0"; }
  docker start "$cid" > /dev/null
  health "$cid"
  url=http://$(docker port "$cid" 4318/tcp | head -1)
  c=$(count "$url")
  [ "$c" = '{"count":1}' ] || fail "after a restart the store in the volume answered '$c', want {\"count\":1}"
  docker stop -t 30 "$cid" > /dev/null
  code=$(docker inspect -f '{{.State.ExitCode}}' "$cid")
  [ "$code" = 0 ] || fail "the container ended with $code after the second docker stop, want 0"
  # TLS on another port: the health check reads the flags of the server and speaks TLS to the new port.
  mkdir "$t/tls"
  openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=localhost -keyout "$t/tls/key.pem" -out "$t/tls/cert.pem" 2> /dev/null
  chmod 755 "$t/tls" && chmod 644 "$t/tls/key.pem" "$t/tls/cert.pem" # a test key: the container's user must read it
  docker run -d --cidfile "$t/cid-tls" ${plat:+--platform "$plat"} --health-interval 2s -p 127.0.0.1::8443 -v "$t/tls:/tls:ro" "$image" \
    --http-addr 0.0.0.0:8443 --tls-cert /tls/cert.pem --tls-key /tls/key.pem > /dev/null
  cid=$(cat "$t/cid-tls")
  health "$cid"
  h=$(curl -sSk "https://$(docker port "$cid" 8443/tcp | head -1)/healthz")
  [ "$h" = ok ] || fail "TLS: /healthz answered '$h', want ok"
  docker stop -t 30 "$cid" > /dev/null
  code=$(docker inspect -f '{{.State.ExitCode}}' "$cid")
  [ "$code" = 0 ] || fail "TLS: the container ended with $code after docker stop, want 0"
  echo "server-release: image-test of $image${plat:+ ($plat)} passed (user magpie 10001, healthy, write, find, viewer, stop exit 0, restart with the data, TLS on port 8443 healthy)"
}

case "${1:-}" in
  build) [ $# = 2 ] || fail "usage: build <platform>"; build "$2" ;;
  test) [ $# = 2 ] || fail "usage: test <archive>"; test_archive "$2" ;;
  smoke) [ $# = 2 ] || fail "usage: smoke <binary>"; smoke "$2" ;;
  smoke-url) [ $# = 2 ] || fail "usage: smoke-url <url>"; smoke_url "$2" ;;
  image-test) [ $# -ge 2 ] && [ $# -le 3 ] || fail "usage: image-test <image> [<platform>]"; image_test "$2" "${3:-}" ;;
  pack | sums | check | inspect | ref | version) py "$@" ;;
  --self-test) py self-test ;;
  *) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
