---
name: magpie
description: Add Magpie tracing to a project, and query a running magpie-server to find why an AI agent run failed. Use when the user mentions Magpie, magpiedb or magpie-server; wants to store, search or view the traces of an AI agent or LLM app; wants to send OpenTelemetry traces to Magpie; or asks why an agent run, a tool call or a model call failed, or how many tokens or how much money the runs used.
license: Apache-2.0
compatibility: Needs curl and a running magpie-server (default http://127.0.0.1:4318). The setup also needs git and stable Rust, because Magpie is not on crates.io, npm or PyPI yet.
---

# Magpie

Magpie is a trace store for AI agents. `magpie-server` takes OpenTelemetry traces (OTLP over HTTP on port 4318, over gRPC on port 4317) and answers JSON queries over HTTP on port 4318. It also serves a read-only viewer at `http://127.0.0.1:4318/`. Docs: https://docs.magpiedb.com (add `.md` to the address of a page to get Markdown).

## Rules

- Use only the commands, routes and JSON fields in this skill, in `references/queries.md` and on docs.magpiedb.com. The server refuses an unknown field with `400`.
- Ask the user before you install anything, change a file, or call a route that writes or deletes (`/v1/traces/delete`, `/v1/purge`, `/v1/scores`).
- Do not print or store a secret (API keys, tokens, `.env` values, Magpie keys `mgp_...`).
- Traces hold the prompts and answers of real users. Quote only the parts that the user needs.

## Job 1: add Magpie tracing to a project

Fetch https://docs.magpiedb.com/agent-setup.md and follow its steps in order. It has the rules for the user's consent, the tested OpenTelemetry setup for each framework, and the checks. In short:

1. Check `cargo`, `git` and `curl`. Magpie is not published yet: do not run `cargo add magpiedb`, `npm install magpiedb` or `pip install magpiedb`.
2. Build: `git clone https://github.com/intojhanurag/magpie ~/src/magpie`, then `cd ~/src/magpie && cargo build --release -p magpie-server`.
3. Start: `~/src/magpie/target/release/magpie-server --dir ~/magpie-traces`. Then `curl -s localhost:4318/healthz` answers `ok`.
4. Add the setup for the app's framework, or set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` and `OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf` for an app with an OpenTelemetry SDK.
5. Send the test trace of the page, check that it arrived, and tell the user to open `http://127.0.0.1:4318/`.

## Job 2: find why an agent run failed

All queries are `POST` with a JSON body, except the `GET` routes to read a trace. A new span can be found after the next commit (about 1 s).

### Step 0: reach the server

```sh
curl -s localhost:4318/healthz
```

The answer must be `ok`. No answer (`curl` exit code 7): the server does not run. Ask the user to start it (`magpie-server --dir <store folder>`), or ask for its address. If the server has API keys, ask the user to put a key with the `read` right in the variable `MAGPIE_KEY`, and add `-H "authorization: Bearer $MAGPIE_KEY"` to each request. Do not print the key.

### Step 1: find the run

`POST /v1/traces/find` returns traces, newest first, each with its totals. `count` is every match.

```sh
# the newest runs, with the first characters of their input and output
curl -s localhost:4318/v1/traces/find -d '{"limit": 10, "previewChars": 80}'
# runs with a failed span
curl -s localhost:4318/v1/traces/find -d '{"filter": {"hasError": true}, "limit": 10, "previewChars": 80}'
# runs with a word, or a phrase, in a prompt or an answer
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"text": {"words": "refund"}}], "previewChars": 80}'
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"text": {"phrase": "refund policy"}}]}'
# failed runs with a word
curl -s localhost:4318/v1/traces/find -d '{"filter": {"hasError": true}, "anySpan": [{"text": {"words": "refund"}}], "limit": 10}'
# runs of one user, of one session, or in a time range (Unix ms, from <= start < to)
curl -s localhost:4318/v1/traces/find -d '{"filter": {"userId": "user-7"}, "limit": 10}'
curl -s localhost:4318/v1/traces/find -d '{"filter": {"sessionId": "chat-42"}, "limit": 10}'
curl -s localhost:4318/v1/traces/find -d '{"filter": {"from": 1764499999000, "to": 1764500001000}}'
```

An answer:

```json
{"count":1,"traces":[{"traceId":"5b8efff798038103d269b633813fc60c","rootSpanId":"eee19b7ec3c1b174","startedAt":1764500000000,"endedAt":1764500002000,"name":"chat gpt-4o","userId":"user-7","sessionId":null,"spanCount":2,"errorCount":1,"inputTokens":120,"outputTokens":40,"costNanos":0}],"nextCursor":null}
```

When `nextCursor` is not `null`, send it back as `"cursor"` with the same body to get the next page.

### Step 2: find the failed steps

```sh
# runs with a tool call that failed
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"kind": "tool_call", "hasError": true}], "limit": 10}'
# the failed tool calls themselves (spans)
curl -s localhost:4318/v1/search -d '{"filter": {"kind": "tool_call", "hasError": true}, "limit": 10, "previewChars": 80}'
# the failed spans of one trace
curl -s localhost:4318/v1/search -d '{"filter": {"traceId": "5b8efff798038103d269b633813fc60c", "hasError": true}, "limit": 50}'
# spans whose error message has a word (text does not look in errors; errorText does)
curl -s localhost:4318/v1/search -d '{"filter": {"errorText": {"words": "timeout"}}, "limit": 10}'
curl -s localhost:4318/v1/count -d '{"filter": {"errorText": {"words": "timeout"}}}'
```

`/v1/search` answers `{"spans": [{"traceId", "spanId", "startedAt", "inputPreview", "outputPreview"}], "nextCursor": c}`; the previews come only with `previewChars`. The kinds of a span: `agent_run`, `model_generation`, `tool_call`. Other kinds keep the name that the app sent.

### Step 3: read the trace

Read the tree first. It has no text, so it stays small for a long run:

```sh
curl -s 'localhost:4318/v1/traces/5b8efff798038103d269b633813fc60c/spans?limit=200'
```

Each span has `spanId`, `parentSpanId`, `name`, `kind`, `model`, `startedAt`, `endedAt`, `hasError`, `inputTokens`, `outputTokens` and `cost`. Then read the spans that matter, with every field (`input`, `output`, `error`, `status`, `attributes`, `events`):

```sh
curl -s localhost:4318/v1/traces/5b8efff798038103d269b633813fc60c/spans/eee19b7ec3c1b175
```

```json
{"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b175","parentSpanId":"eee19b7ec3c1b174","name":"execute_tool lookup_order","kind":"tool_call","model":null,"userId":null,"sessionId":null,"service":"support-bot","environment":null,"tags":[],"startedAt":1764500000500,"endedAt":1764500001000,"inputTokens":0,"outputTokens":0,"cost":null,"status":"error","error":"order service timeout","input":"order: 4411","output":"","attributes":{"gen_ai.operation.name":"execute_tool","magpie.mapping":2},"events":null}
```

`GET /v1/traces/<traceId>` returns every span with its text in one answer. Use it only for a short trace: a trace of an agent that ran for hours can be hundreds of MB.

To find the cause, read: the `error` and the `input` (the tool arguments) of the failed span, its parent, and the model call before it (its `output` asked for the tool). A span with `endedAt: null` has not ended.

### Step 4: tokens and cost

`POST /v1/aggregate` gives exact sums. `sums` come in the order of `metrics`.

```sh
# one trace: tokens, cost and failed spans
curl -s localhost:4318/v1/aggregate -d '{"filter": {"traceId": "5b8efff798038103d269b633813fc60c"}, "metrics": ["inputTokens", "outputTokens", "totalTokens", "costNanos", "errorCount"]}'
# tokens per model (spans with no model have the key null)
curl -s localhost:4318/v1/aggregate -d '{"groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens"]}'
# the user with the highest cost
curl -s localhost:4318/v1/aggregate -d '{"groupBy": {"field": "userId"}, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 1}'
```

The first one answers `{"rows":[{"count":2,"key":null,"sums":[120,40,160,0,1]}]}`. Cost is in nano-dollars: 1,000,000,000 is one dollar. A cost of `0` or `null` means that no cost came in: the server computes cost only with a price table (`--prices`), or reads it from the span (`gen_ai.usage.cost`, OpenInference `llm.cost.*`).

### Step 5: tell the user

Give the trace id and its viewer page (`http://127.0.0.1:4318/#/trace/<traceId>`), the failed step (name, kind, error), what came before it, and the tokens and cost of the run. Say what you did not check.

## When a query fails

| answer | meaning |
|---|---|
| `400` `{"error": "bad request body: ..."}` | a wrong field or type; the message gives the place and the names it takes |
| `401` | the server has API keys: send a key (step 0) |
| `403` | the key has no `read` right |
| `404` | no trace or span with this id (`{"error":"no spans with this trace id"}` for a trace) |
| `curl` exit code 7 | nothing listens at this address |

Every field of each query, sums over time, percentiles, sessions and scores: [references/queries.md](references/queries.md).
