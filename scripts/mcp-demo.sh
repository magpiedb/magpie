#!/usr/bin/env bash
# "Ask your traces" through the MCP server of magpie-server, as a coding agent does it, with plain HTTP calls and no
# model: a search finds the few bad runs among 17 made-up agent runs, then only those runs are read.
#
#   scripts/mcp-demo.sh                          # builds magpie-server (release) first
#   MAGPIE_BIN=<path> scripts/mcp-demo.sh --no-build
#
# The runs are in scripts/mcp-demo-runs.jsonl (made up: 12 good runs, one failed run, a tool error the agent
# swallowed, an empty answer, a loop of one tool call, and a cost spike). The searches are the steps of the MCP
# prompts find_silent_failures and why_did_this_run_fail, read from the prompts themselves. Needs bash, curl and jq.
# The server runs on ports it chooses, on a temp store that is deleted at the end.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
build=1
while (($#)); do
  case $1 in
    --no-build) build=0; shift ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "mcp-demo: unknown flag $1 (see --help)" >&2; exit 2 ;;
  esac
done
say() { printf '\n== %s\n' "$*"; }
for tool in curl jq; do
  command -v "$tool" > /dev/null || { echo "mcp-demo: needs $tool" >&2; exit 1; }
done

if ((build)); then
  if [[ -z ${SDKROOT:-} && -d /Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk ]]; then
    export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
  fi
  (cd "$root" && cargo build --release -p magpie-server)
fi
bin=${MAGPIE_BIN:-$root/target/release/magpie-server}
[[ -x $bin ]] || { echo "mcp-demo: no binary at $bin: run without --no-build" >&2; exit 1; }

base=${TMPDIR:-/tmp}
tmp=$(mktemp -d "${base%/}/magpie-mcp-demo.XXXXXX")
pid=
cleanup() {
  local code=$?
  if [[ -n $pid ]] && kill -0 "$pid" 2>/dev/null; then
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$tmp"
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

"$bin" import --dir "$tmp/store" --format magpie "$root/scripts/mcp-demo-runs.jsonl" > "$tmp/import.json" 2> "$tmp/import.log" ||
  { echo "mcp-demo: the import failed:" >&2; cat "$tmp/import.log" >&2; exit 1; }
: > "$tmp/server.log"  # there before the first look below, also when the background job starts late
"$bin" --dir "$tmp/store" --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 --no-ui 2> "$tmp/server.log" &
pid=$!
port=
for _ in $(seq 1 600); do
  port=$(sed -n 's/.*http:\/\/127\.0\.0\.1:\([0-9]*\) (OTLP\/HTTP).*/\1/p' "$tmp/server.log" | head -n 1)
  [[ -n $port ]] && break
  kill -0 "$pid" 2>/dev/null || { echo "mcp-demo: the server did not start:" >&2; cat "$tmp/server.log" >&2; exit 1; }
  sleep 0.1
done
[[ -n $port ]] || { echo "mcp-demo: no start line from the server" >&2; exit 1; }
url=http://127.0.0.1:$port/mcp

# One JSON-RPC request to the MCP server; prints its result. A protocol error stops the demo.
n=0
rpc() {
  n=$((n + 1))
  local body answer
  body=$(jq -cn --arg m "$1" --argjson p "$2" --argjson id "$n" '{jsonrpc: "2.0", id: $id, method: $m, params: $p}')
  answer=$(curl -sS --max-time 60 -H 'content-type: application/json' -H 'accept: application/json, text/event-stream' \
    -H 'mcp-protocol-version: 2025-11-25' --data-binary "$body" "$url")
  if jq -e '.error' > /dev/null <<< "$answer"; then
    echo "mcp-demo: $1 failed: $(jq -c '.error' <<< "$answer")" >&2
    exit 1
  fi
  jq -c '.result' <<< "$answer"
}
# A tool call; prints the tool's answer (JSON). A tool error stops the demo.
call() {
  local r
  r=$(rpc tools/call "$(jq -cn --arg t "$1" --argjson a "$2" '{name: $t, arguments: $a}')")
  if [[ $(jq -r '.isError' <<< "$r") == true ]]; then
    echo "mcp-demo: $1 gave an error: $(jq -r '.content[0].text' <<< "$r")" >&2
    exit 1
  fi
  jq -r '.content[0].text' <<< "$r"
}
# The arguments of step $2 of the prompt text $1, as JSON.
step() { grep '^arguments: ' <<< "$1" | sed -n "${2}p" | sed 's/^arguments: //'; }

rpc initialize '{"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "mcp-demo", "version": "1"}}' > /dev/null
say "What the agent sees"
echo "tools: $(rpc tools/list '{}' | jq -r '[.tools[].name] | join(", ")')"
echo "prompts: $(rpc prompts/list '{}' | jq -r '[.prompts[].name] | join(", ")')"
total=$(call query '{"call": "findTraces", "query": {"limit": 0}}' | jq -r '.count')
echo "runs in the store: $total"

say "find_silent_failures: the searches of the prompt"
plan=$(rpc prompts/get '{"name": "find_silent_failures"}' | jq -r '.messages[0].content.text')
swallowed=$(call query "$(step "$plan" 1)" | jq -r '[.traces[].traceId] | join(" ")')
echo "swallowed tool errors (step 1): ${swallowed:-none}"
empty=$(call query "$(step "$plan" 3)" | jq -r '[.traces[].traceId] | join(" ")')
echo "empty answers (step 3): ${empty:-none}"
# Step 5: tool calls per run; a run with 3 times the median count of the others is a loop.
loops=$(call query "$(step "$plan" 5)" | jq -r '[.rows[].count] as $c | ($c | sort | .[(length / 2 | floor)]) as $median | [.rows[] | select(.count >= 3 * $median) | .key] | join(" ")')
echo "loops (step 5): ${loops:-none}"

say "Read only the runs the searches found"
read_runs=0
for t in $swallowed $empty $loops; do
  read_runs=$((read_runs + 1))
  call get_trace "$(jq -cn --arg t "$t" '{traceId: $t, limit: 50, textChars: 120}')" |
    jq -r '"\(.traceId): \(.count) steps; tool calls: \([.spans[] | select(.kind == "tool_call") | .name] | group_by(.) | map("\(.[0]) x\(length)") | join(", ")); last output: \(.spans[-1].output | tojson)"'
done

say "why_did_this_run_fail: the newest failed run"
plan=$(rpc prompts/get '{"name": "why_did_this_run_fail"}' | jq -r '.messages[0].content.text')
failed=$(call query "$(step "$plan" 1)" | jq -r '.traces[0].traceId')
read_runs=$((read_runs + 1))
first=$(call query "$(step "$plan" 3 | jq -c --arg t "$failed" '.query.filter.traceId = $t')" | jq -r '.spans[0].spanId')
call get_span "$(jq -cn --arg t "$failed" --arg s "$first" '{traceId: $t, spanId: $s, textChars: 300}')" |
  jq -r '"\(.traceId): the first failed step is \(.spanId) (\(.kind) \(.name)): \(.error)"'

say "Done"
echo "read $read_runs of $total runs"
