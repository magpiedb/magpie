# Start in 5 minutes

This guide starts the server, sends one trace, and asks four questions about it. Every command and every answer on this page was run on 2026-11-30 (macOS, the code of `main`).

Magpie is not released yet: you build it from this repo. You need Rust (stable) and `curl`.

## 1. Build and start the server

```sh
cargo build --release -p magpie-server
target/release/magpie-server --dir ./traces
```

The server prints one line and waits:

```
magpie-server: store ./traces, 0 spans; no API keys; no price table; no mask policy. OTLP/HTTP and query API on http://127.0.0.1:4318, OTLP/gRPC on 127.0.0.1:4317. GenAI mapping v2 (semantic-conventions-genai v0.1.0).
```

`./traces` is the store: one folder with all the data. Without API keys the server accepts local connections only.

## 2. Send a trace

An app with an OpenTelemetry SDK needs two environment variables and no code change:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
```

To try it without an app, save this as `trace.json`. It is one trace with two steps: a model call, and a tool call that failed.

```json
{"resourceSpans": [{
  "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "support-bot"}}]},
  "scopeSpans": [{"spans": [
    {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174",
     "name": "chat gpt-4o", "startTimeUnixNano": "1764500000000000000", "endTimeUnixNano": "1764500002000000000",
     "attributes": [
       {"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}},
       {"key": "gen_ai.request.model", "value": {"stringValue": "gpt-4o"}},
       {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "120"}},
       {"key": "gen_ai.usage.output_tokens", "value": {"intValue": "40"}},
       {"key": "user.id", "value": {"stringValue": "user-7"}},
       {"key": "gen_ai.prompt", "value": {"stringValue": "What is your refund policy?"}},
       {"key": "gen_ai.completion", "value": {"stringValue": "You can get a refund within 30 days."}}]},
    {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b175", "parentSpanId": "eee19b7ec3c1b174",
     "name": "execute_tool lookup_order", "startTimeUnixNano": "1764500000500000000", "endTimeUnixNano": "1764500001000000000",
     "status": {"code": 2, "message": "order service timeout"},
     "attributes": [
       {"key": "gen_ai.operation.name", "value": {"stringValue": "execute_tool"}},
       {"key": "gen_ai.tool.call.arguments", "value": {"stringValue": "{\"order\": 4411}"}}]}
  ]}]}]}
```

```sh
curl -s localhost:4318/v1/traces -H 'content-type: application/json' -d @trace.json
```

The answer `{}` means that every span was stored. The server commits on a timer: wait two seconds before the first question.

## 3. Ask questions

**Find text.** How many steps have the phrase "refund policy"?

```sh
curl -s localhost:4318/v1/count -d '{"filter": {"text": {"phrase": "refund policy"}}}'
```
```json
{"count":1}
```

**Ask about a whole trace.** Which traces have a tool call that failed?

```sh
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"kind": "tool_call", "hasError": true}], "limit": 10}'
```
```json
{"count":1,"traces":[{"traceId":"5b8efff798038103d269b633813fc60c","rootSpanId":"eee19b7ec3c1b174","startedAt":1764500000000,"endedAt":1764500002000,"name":"chat gpt-4o","userId":"user-7","sessionId":null,"spanCount":2,"errorCount":1,"inputTokens":120,"outputTokens":40,"costNanos":0}],"nextCursor":null}
```

**Add up numbers.** Tokens per model:

```sh
curl -s localhost:4318/v1/aggregate -d '{"groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens"]}'
```
```json
{"rows":[{"count":1,"key":null,"sums":[0,0]},{"count":1,"key":"gpt-4o","sums":[120,40]}]}
```

The row with `"key": null` is the tool call: it has no model.

**Search the errors.** How many steps failed with "timeout" in the error message?

```sh
curl -s localhost:4318/v1/count -d '{"filter": {"errorText": {"words": "timeout"}}}'
```
```json
{"count":1}
```

**Read the trace.** Every step, with its text:

```sh
curl -s localhost:4318/v1/traces/5b8efff798038103d269b633813fc60c
```

## 4. Where to go next

| You want | Read |
|---|---|
| Every route, API keys, TLS, one store per customer, keep data N days, a price table | `crates/server/README.md` |
| Bring in old traces from files | `crates/server/README.md`, "Import old traces" |
| No server: the engine inside a Node.js app | `bindings/node/README.md` |
| No server: the engine inside a Python app | `bindings/python/README.md` |
| No server: the engine inside a Rust app | `README.md`, "Use" |
| What is measured, and the limits | `docs/FINDINGS.md` |

## Limits of this guide

- The Node and Python packages are built from this repo; they are not on npm or PyPI yet.
- The guide uses OTLP as JSON so that the trace is readable. SDKs send protobuf by default; both work.
- Stop the server with Ctrl-C: it closes the store. The data stays in `./traces`.
