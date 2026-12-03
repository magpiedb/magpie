#!/usr/bin/env bash
# Sends made-up agent runs to a magpie-server over OTLP/HTTP (JSON), as an OpenTelemetry SDK would: an agent span,
# a model call with the GenAI attributes (prompt, answer, model, tokens), and a tool call. No model is called.
#
#   scripts/send-trace.sh                                   # one run to http://127.0.0.1:4318
#   scripts/send-trace.sh --text "Where is my refund?" --user u-42 --session s-7
#   scripts/send-trace.sh --count 200 --fail                # 200 runs, each with a failing tool call
#   scripts/send-trace.sh --url https://host:4318 --key mgp_...   # a server with --auth keys (and TLS)
#
# Prints one line per run that the server accepted (HTTP 200) and the total at the end. Needs bash and curl.
set -euo pipefail

url=http://127.0.0.1:4318 text="My order 1042 arrived damaged. Can I get a refund or a new one?" user=user-demo session=
count=1 fail=0 key=${MAGPIE_KEY:-} model=made-up-large
while (($#)); do
  case $1 in
    --url) url=$2; shift 2 ;;
    --text) text=$2; shift 2 ;;
    --user) user=$2; shift 2 ;;
    --session) session=$2; shift 2 ;;
    --model) model=$2; shift 2 ;;
    --count) count=$2; shift 2 ;;
    --key) key=$2; shift 2 ;;
    --fail) fail=1; shift ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "send-trace: unknown flag $1" >&2; exit 2 ;;
  esac
done

hex() { od -An -tx1 -N"$1" /dev/urandom | tr -d ' \n'; }
# A JSON string body: backslash, quote and the usual control characters escaped.
esc() {
  local s=${1//\\/\\\\}
  s=${s//\"/\\\"}; s=${s//$'\n'/\\n}; s=${s//$'\r'/\\r}; s=${s//$'\t'/\\t}
  printf '%s' "$s"
}
attr() { printf '{"key":"%s","value":{"stringValue":"%s"}}' "$1" "$(esc "$2")"; }
iattr() { printf '{"key":"%s","value":{"intValue":"%s"}}' "$1" "$2"; }

auth=()
[[ -n $key ]] && auth=(-H "authorization: Bearer $key")
accepted=0
for ((i = 1; i <= count; i++)); do
  trace=$(hex 16) root=$(hex 8) llm=$(hex 8) tool=$(hex 8)
  t0=$(($(date +%s) * 1000000000))
  answer="I am sorry about the damage. Order 1042 qualifies for a refund under the 30-day policy. I started it: refund id R-$((RANDOM % 9000 + 1000))."
  # The GenAI conventions keep the messages as a JSON text in one attribute: escaped once for that text, once for the body.
  in_msgs="[{\"role\":\"user\",\"parts\":[{\"type\":\"text\",\"content\":\"$(esc "$text")\"}]}]"
  out_msgs="[{\"role\":\"assistant\",\"parts\":[{\"type\":\"text\",\"content\":\"$(esc "$answer")\"}]}]"
  user_attrs="$(attr user.id "$user")"
  [[ -n $session ]] && user_attrs+=",$(attr session.id "$session")"
  if ((fail)); then
    tool_status='{"code":2,"message":"lookup_order: timeout after 5000 ms"}'
  else
    tool_status='{"code":1}'
  fi
  body=$(cat <<EOF
{"resourceSpans":[{"resource":{"attributes":[$(attr service.name support-bot),$(attr deployment.environment.name demo)]},
 "scopeSpans":[{"scope":{"name":"send-trace.sh"},"spans":[
  {"traceId":"$trace","spanId":"$root","name":"invoke_agent support-bot","kind":1,
   "startTimeUnixNano":"$t0","endTimeUnixNano":"$((t0 + 2400000000))",
   "attributes":[$(attr gen_ai.operation.name invoke_agent),$(attr gen_ai.agent.name support-bot),$user_attrs,
     $(attr gen_ai.input.messages "$in_msgs"),$(attr gen_ai.output.messages "$out_msgs")]},
  {"traceId":"$trace","spanId":"$llm","parentSpanId":"$root","name":"chat $model","kind":3,
   "startTimeUnixNano":"$((t0 + 100000000))","endTimeUnixNano":"$((t0 + 1500000000))",
   "attributes":[$(attr gen_ai.operation.name chat),$(attr gen_ai.request.model "$model"),$user_attrs,
     $(iattr gen_ai.usage.input_tokens $((RANDOM % 900 + 100))),$(iattr gen_ai.usage.output_tokens $((RANDOM % 300 + 20))),
     $(attr gen_ai.input.messages "$in_msgs"),$(attr gen_ai.output.messages "$out_msgs")]},
  {"traceId":"$trace","spanId":"$tool","parentSpanId":"$root","name":"execute_tool lookup_order","kind":1,
   "startTimeUnixNano":"$((t0 + 1600000000))","endTimeUnixNano":"$((t0 + 2300000000))","status":$tool_status,
   "attributes":[$(attr gen_ai.operation.name execute_tool),$(attr gen_ai.tool.name lookup_order),$user_attrs,
     $(attr gen_ai.tool.call.arguments '{"order_id": "1042"}'),$(attr gen_ai.tool.call.result '{"status": "delivered", "damaged": true}')]}
 ]}]}]}
EOF
)
  code=$(curl -s -o /dev/null -w '%{http_code}' ${auth[@]+"${auth[@]}"} -H 'content-type: application/json' --data-binary "$body" "$url/v1/traces" || true)
  if [[ $code == 200 ]]; then
    accepted=$((accepted + 1))
    ((count <= 10)) && echo "accepted: trace $trace"
  else
    echo "refused or failed: trace $trace (HTTP $code)" >&2
  fi
done
echo "send-trace: $accepted of $count runs accepted"
