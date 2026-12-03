#!/usr/bin/env bash
# One command for a Magpie demo: build magpie-server (release), start it on a new store in a temp folder, import a
# sample data set, send a few live agent runs, and open the viewer. Ctrl-C stops the server and deletes the store.
#
#   scripts/demo.sh                    # the made-up data set `dev` (1,331 spans; a few seconds)
#   scripts/demo.sh --data small       # the made-up data set `small` (809,982 spans, 1.1 GB of lines)
#   scripts/demo.sh --real wildchat    # a REAL public data set (real-wildchat, real-swe-smith, real-lmcache):
#                                      # private demos only; never publish a screenshot of it
#   scripts/demo.sh --empty            # no import: an empty store, for live traces only
# More: --port 4318 (gRPC on port-1), --no-open, --no-build, --keep (do not delete the store; say where it is).
# The data sets are in ./data (MAGPIE_DATA=<folder> for another); `node bench/gen.mjs dev|small` makes the made-up
# ones, bench/real/ the real ones (docs/agents/commands.md).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
data_dir=${MAGPIE_DATA:-$root/data}
set_name=dev port=4318 open=1 build=1 keep=0
while (($#)); do
  case $1 in
    --data) set_name=$2; shift 2 ;;
    --real) set_name=real-${2#real-}; shift 2 ;;
    --empty) set_name=; shift ;;
    --port) port=$2; shift 2 ;;
    --no-open) open=0; shift ;;
    --no-build) build=0; shift ;;
    --keep) keep=1; shift ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) echo "demo: unknown flag $1 (see --help)" >&2; exit 2 ;;
  esac
done
grpc=$((port - 1))
say() { printf '\033[1mdemo:\033[0m %s\n' "$*" >&2; }

file=
if [[ -n $set_name ]]; then
  file=$data_dir/$set_name/spans.ndjson
  if [[ ! -f $file ]]; then
    say "no data set at $file. Make one with: node bench/gen.mjs dev   (or run with --empty, or set MAGPIE_DATA)"
    exit 1
  fi
  [[ $set_name == real-* ]] && say "real data ($set_name): real chats or agent runs of real people. Private demos only."
fi
for p in "$port" "$grpc"; do
  if curl -s -o /dev/null --max-time 1 "http://127.0.0.1:$p/" 2>/dev/null || nc -z 127.0.0.1 "$p" 2>/dev/null; then
    say "port $p is in use. Stop what runs there, or give --port <another> (gRPC takes port-1)."
    exit 1
  fi
done

if ((build)); then
  # This Mac's default SDK is newer than its linker (AGENTS.md); harmless elsewhere.
  if [[ -z ${SDKROOT:-} && -d /Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk ]]; then
    export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
  fi
  say "building magpie-server (release)"
  (cd "$root" && cargo build --release -p magpie-server)
fi
bin=$root/target/release/magpie-server
[[ -x $bin ]] || { say "no binary at $bin: run without --no-build"; exit 1; }

base=${TMPDIR:-/tmp}
tmp=$(mktemp -d "${base%/}/magpie-demo.XXXXXX")
store=$tmp/store
pid=
cleanup() {
  local code=$?
  if [[ -n $pid ]] && kill -0 "$pid" 2>/dev/null; then
    say "stopping the server"
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  if ((keep)); then
    say "the store is kept: $store"
  else
    rm -rf "$tmp"
    say "the temp store is deleted"
  fi
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

if [[ -n $file ]]; then
  say "importing $set_name ($(du -h "$file" | cut -f1) of span lines) into $store"
  # The data sets of bench/ name the kind of a span `spanType`; the store's span JSON names it `kind`. Only the
  # first match per line is changed: that key comes before the texts, and a quote inside a JSON text is escaped.
  sed 's/"spanType":/"kind":/' "$file" | "$bin" import --dir "$store" --format magpie --memory-mb 1024 - > "$tmp/import.json"
  say "import done: $(cat "$tmp/import.json")"
fi

say "starting magpie-server on 127.0.0.1:$port (OTLP/HTTP, API, viewer) and 127.0.0.1:$grpc (OTLP/gRPC)"
"$bin" --dir "$store" --http-addr "127.0.0.1:$port" --grpc-addr "127.0.0.1:$grpc" &
pid=$!
for _ in $(seq 1 300); do
  curl -sf -o /dev/null "http://127.0.0.1:$port/healthz" && break
  kill -0 "$pid" 2>/dev/null || { say "the server did not start"; exit 1; }
  sleep 0.1
done

say "sending 3 live agent runs (session demo-session-1), one with a failed tool call"
"$root/scripts/send-trace.sh" --url "http://127.0.0.1:$port" --session demo-session-1 --user user-demo > /dev/null
"$root/scripts/send-trace.sh" --url "http://127.0.0.1:$port" --session demo-session-1 --user user-demo \
  --text "The refund for order 1042 has not arrived after 10 days. Where is it?" > /dev/null
"$root/scripts/send-trace.sh" --url "http://127.0.0.1:$port" --session demo-session-1 --user user-demo --fail \
  --text "Please cancel order 1042 and close my account." > /dev/null

url=http://127.0.0.1:$port/
cat >&2 <<EOF

  Magpie is running.   Viewer: $url
  Send traces from any OpenTelemetry SDK:
    OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:$port OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
  More live runs:   scripts/send-trace.sh --url http://127.0.0.1:$port --count 20
  The API:          curl -s http://127.0.0.1:$port/v1/traces/find -d '{"anySpan": [{"text": {"phrase": "arrived damaged"}}], "limit": 3}'
  Ctrl-C stops the server and deletes the store.

EOF
if ((open)); then
  if command -v open > /dev/null; then open "$url"; elif command -v xdg-open > /dev/null; then xdg-open "$url"; fi
fi
wait "$pid"
