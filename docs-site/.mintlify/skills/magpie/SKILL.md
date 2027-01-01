---
name: magpie
description: Add Magpie tracing to a project, and query a running magpie-server to find why an AI agent run failed. Use when the user mentions Magpie, magpiedb or magpie-server; wants to store, search or view the traces of an AI agent or LLM app; wants to send OpenTelemetry traces to Magpie; or asks why an agent run, a tool call or a model call failed, or how many tokens or how much money the runs used.
license: Apache-2.0
compatibility: Needs curl and a running magpie-server (default http://127.0.0.1:4318). The server comes from the install script or the Docker image ghcr.io/magpiedb/magpie-server; building it from source needs git and stable Rust.
---

# Magpie

Magpie is a trace store for AI agents. `magpie-server` takes OpenTelemetry traces (OTLP over HTTP on port 4318, over gRPC on port 4317) and answers JSON queries over HTTP on port 4318. It also serves a read-only viewer at `http://127.0.0.1:4318/`. Docs: https://docs.magpiedb.com (add `.md` to the address of a page to get Markdown).

## Rules

- Use only the commands, routes and JSON fields in this skill and on docs.magpiedb.com. The server refuses an unknown field with `400`.
- Ask the user before you install anything, change a file, or call a route that writes or deletes (`/v1/traces/delete`, `/v1/purge`, `/v1/scores`).
- Do not print or store a secret (API keys, tokens, `.env` values, Magpie keys `mgp_...`).
- Traces hold the prompts and answers of real users. Quote only the parts that the user needs.

## Job 1: add Magpie tracing to a project

Fetch https://docs.magpiedb.com/agent-setup.md and follow its steps in order. It has the rules for the user's consent, the tested OpenTelemetry setup for each framework, and the checks. In short:

1. Get the server: `curl -fsSL https://magpiedb.com/install.sh | sh` (macOS and Linux; it checks the checksum and puts `magpie-server` in `~/.local/bin`). If the installer prints an `export PATH` line, run it in this terminal. Or Docker, in the background: `docker run -d --rm --name magpie -p 127.0.0.1:4318:4318 -p 127.0.0.1:4317:4317 -v magpie-data:/data ghcr.io/magpiedb/magpie-server:0.5.0`. Other ways: https://docs.magpiedb.com/install.md.
2. Start it (not needed with Docker): `magpie-server --dir ~/magpie-traces`.
3. Check: `magpie-server doctor` prints `All 5 checks passed.` (with Docker: `curl -s localhost:4318/healthz` answers `ok`). A failed check prints a `fix` line.
4. Add the setup for the app's framework. On the same machine an app needs no address: Magpie listens on the standard OpenTelemetry ports. If the app sends to another place today, set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` and `OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf`.
5. Send the test trace of the page, check that it arrived, and tell the user to open `http://127.0.0.1:4318/`.

## Job 2: find why an agent run failed

If the user connected the Magpie MCP server (https://docs.magpiedb.com/guides/mcp.md), use its tools: `find_traces`, `search_spans`, `get_trace`, `get_span`, `find_sessions`, `aggregate`. `find_traces`, `search_spans`, `find_sessions` and `aggregate` take the same JSON bodies as the routes below. Else use `curl` as below.

Two more questions, since 0.2.0:

- **Compare the failed run with a run of the same agent that worked.** Call the tool `diff_traces` (or `POST /v1/traces/diff`) with `{"a": "<traceId that worked>", "b": "<traceId that failed>"}`. `firstDifference.summary` names the first step where they differ.
- **See what MANY failed runs have in common.** Call the tool `why_traces` (or `POST /v1/traces/why`) with `{"a": {"filter": {"hasError": true}}}`. `facts` lists what they had before the failure and the other runs did not, each with two example runs. `errors` says how they fail. It shows what goes together: read the example runs before you say why.
- **Check a rule on the traces.** Call `check_contract` (or `POST /v1/contracts/check`) with a JSON contract. The answer is `PASS`, `FAIL` or `UNKNOWN`. `UNKNOWN` is not a pass. See https://docs.magpiedb.com/queries/contracts.md.

All queries are `POST` with a JSON body, except the `GET` routes to read a trace. A new span can be found after the next commit (about 1 s).

### Step 0: reach the server

```sh
curl -s localhost:4318/healthz
```

The answer must be `ok`.

- **No answer** (`curl` exit code 7): the server does not run. Ask the user to start it (`magpie-server --dir <store folder>`), or ask for its address.
- **The server has API keys:** ask the user to put a key with the `read` right in the variable `MAGPIE_KEY`, and add `-H "authorization: Bearer $MAGPIE_KEY"` to each request. Do not print the key.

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
{"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b175","parentSpanId":"eee19b7ec3c1b174","name":"execute_tool lookup_order","kind":"tool_call","model":null,"userId":null,"sessionId":null,"service":"support-bot","environment":null,"tags":[],"startedAt":1764500000500,"endedAt":1764500001000,"inputTokens":0,"outputTokens":0,"cost":null,"status":"error","error":"order service timeout","input":"order: 4411","output":"","attributes":{"gen_ai.operation.name":"execute_tool","magpie.mapping":3},"events":null}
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
| `404` | no trace or span with this id (`{"error":"no spans with this trace id"}` for a trace); or the tenant of the key has no store yet (`{"error":"this tenant has no data"}`) |
| `curl` exit code 7 | nothing listens at this address |

## Query reference

Every field of each query, sums over time, percentiles, sessions and scores.

The fields of each query of `magpie-server`, from the docs pages "Queries" and "HTTP API" (https://docs.magpiedb.com/queries/overview.md and https://docs.magpiedb.com/reference/http-api.md). Every body is JSON. A field that is not in this section or on those pages does not exist: the server answers `400`. `null` is the same as a missing field. Times are Unix milliseconds.

### Routes

| route | body | answer |
|---|---|---|
| `POST /v1/search` | `{filter, sort, limit, cursor, previewChars}` | `{"spans": [{traceId, spanId, startedAt}], "nextCursor": c}` |
| `POST /v1/count` | `{filter}` | `{"count": n}` |
| `POST /v1/traces/find` | `{filter: traceFilter, root: filter, anySpan: [filter], anyScore: [scoreFilter], sort, limit, cursor, previewChars}` | `{"count": n, "traces": [trace], "nextCursor": c}` |
| `POST /v1/aggregate` | `{filter, groupBy, thenBy, metrics, percentiles, sort, limit}` | `{"rows": [{key, key2, count, sums, percentiles}]}` |
| `GET /v1/traces/:id` | | `{"spans": [span]}` with text, or `404` |
| `GET /v1/traces/:id/spans?limit=n&cursor=c` | | `{"count": n, "spans": [lightSpan], "nextCursor": c}`: no text, oldest first |
| `GET /v1/traces/:id/spans/:spanId` | | one `span` with every field, or `404` |
| `GET /v1/traces/:id/scores` | | `{"scores": [score]}` |
| `POST /v1/sessions/find` | `{filter: {userId, from, to}, sort, limit, cursor}` | `{"count": n, "sessions": [session], "nextCursor": c}`, newest first |
| `GET /v1/sessions/:id` | | `{"session": session, "traces": [trace]}`, traces oldest first |
| `POST /v1/export` | `{filter}` | JSON Lines: one `span` per line, oldest first |
| `GET /healthz` | | `ok` while the server takes writes |
| `GET /v1/storage` | | `{"mode": "local", "spans": n, "traces": n, "diskBytes": n}` |

Routes that write or delete (`POST /v1/scores`, `POST /v1/traces/delete`, `POST /v1/purge`) need `-H 'content-type: application/json'`. Ask the user before you call one.

### Span filter

Every field that you set must hold on one span.

| field | matches |
|---|---|
| `text` | the `input` and `output` of the span: `{"words": "a b"}` (every word, any order), `{"phrase": "a b"}` (next to each other, in order), `{"contains": "efun"}` (a piece inside a word, like `LIKE '%efun%'`), `{"prefix": "look"}` (whole words, the last may go on) |
| `inputText`, `outputText` | only the chosen field, with the same four kinds. For model replies put `kind: "model_generation"` and `outputText` in one span filter. Delete filters refuse both keys. |
| `errorText` | the error message, with the same four kinds. `text` does not look in errors. |
| `traceId`, `kind`, `model`, `userId`, `sessionId`, `name`, `service`, `environment`, `tag` | the exact value |
| `hasError` | `true`: status `error`, or an error message |
| `from`, `to` | the start time in ms: `from <= startedAt < to` |
| `rootOnly` | `true`: spans with no parent |
| `attributes` | exact values at attribute paths: `{"gen_ai.tool.name": "lookup_order"}`. A dot is a step in the path. Resource attributes are under `resource` (`"resource.host.name"`). |
| `and`, `or`, `not` | `and: [filter]` (every one holds), `or: [filter]` (at least one holds), `not: filter` (it does not hold) |

Kinds from OpenTelemetry: `gen_ai.operation.name` `chat` and other model calls are `model_generation`, `execute_tool` is `tool_call`, `invoke_agent` is `agent_run`. Other names stay as they are.

A span with no value for a field does not have that value: `{"not": {"model": "gpt-x"}}` also matches the spans with no model.

### Trace query (`/v1/traces/find`)

| field | matches the trace when |
|---|---|
| `anySpan: [filter]` | for each filter in the list, some span of the trace matches it (two filters can match two different spans) |
| `root: filter` | the root span matches |
| `anyScore: [scoreFilter]` | for each entry, some score of the trace matches (`name`, `min`, `max`, `label`, `source`) |
| `filter: traceFilter` | `traceId`, `userId`, `sessionId`, `name` (of the root), `hasError`, `from`, `to`, `tag`, `service`, `environment`, ranges of totals, and `and`, `or`, `not` |

Ranges of totals in `filter`: `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos` and `durationMs`, each `{"min": a, "max": b}`. Both ends are in the range; leave one out for no end. Traces that cost more than one dollar: `{"filter": {"costNanos": {"min": 1000000000}}}`.

Two conditions on two spans of one trace, a failed tool call and a model call of `gpt-x`:

```json
{"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "gpt-x"}], "limit": 10}
```

Traces with no tool call at all: `{"filter": {"not": {"anySpan": [{"kind": "tool_call"}]}}}`.

A trace row: `traceId`, `rootSpanId`, `startedAt`, `endedAt`, `name`, `userId`, `sessionId`, `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `costNanos`, and with `previewChars` also `inputPreview` (of the root) and `outputPreview` (of the span that ended last and has an output).

### Pages

- `sort`: `"newest"` (default) or `"oldest"`.
- `limit`: default 50, at most 10,000. `"limit": 0` on `/v1/traces/find` gives only the count.
- `cursor`: the `nextCursor` of the page before, with the same body and the same `sort`. `nextCursor` is `null` on the last page. A cursor of `GET /v1/traces/:id/spans` does not hold its trace id: give it only with the same trace.

### Sums (`/v1/aggregate`)

- `metrics`: `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs`, `errorCount`, `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `inputCostNanos`, `outputCostNanos`, `timeToFirstTokenMs`. `sums` come in the order of `metrics`.
- `groupBy`: `"all"` (the default), `{"field": "model"}` (also `traceId`, `kind`, `userId`, `sessionId`, `name`, `tag`), `{"attribute": "user.plan"}`, or `{"time": {"bucketMs": 3600000}}`. Buckets start at the Unix epoch; only buckets with a span come back.
- `thenBy`: a second field or attribute; `key` is the first group and `key2` the second.
- `filter`: a span filter.
- `sort`: `{"by": "count" | {"sum": i} | {"percentile": i}, "order": "desc" | "asc"}`, with `limit` for a top N.
- `percentiles`: `[{"p": 95}]` is the 95th percentile of the duration. `"of"` picks another value (`costNanos`, `totalTokens`, `inputTokens`, `outputTokens`, `timeToFirstTokenMs`). `"approx": true` uses a sketch (at most 1% off).

```sh
# cost per model per hour
curl -s localhost:4318/v1/aggregate -d '{"groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}'
# the slow 1 in 20 of the model calls, per model
curl -s localhost:4318/v1/aggregate -d '{"filter": {"kind": "model_generation"}, "groupBy": {"field": "model"}, "percentiles": [{"p": 95}]}'
```

Cost is in nano-dollars (`costNanos`); in a span, `cost` is in dollars.

### Sessions and scores

A session is a conversation: the traces with one `sessionId`.

```sh
curl -s localhost:4318/v1/sessions/find -d '{"filter": {"userId": "user-7"}, "limit": 10}'
curl -s localhost:4318/v1/sessions/chat-42
curl -s localhost:4318/v1/traces/5b8efff798038103d269b633813fc60c/scores
curl -s localhost:4318/v1/traces/find -d '{"anyScore": [{"name": "quality", "label": "fail", "source": "human"}]}'
```

A session row has `firstInput` and `lastOutput`. A score is a number, a yes or no, or a label on a trace, a span or a session, from a person, an LLM judge or a test.

### Errors

A query with an unknown field, or a value of the wrong type, gets `400` with the place and the names that the field takes. The message does not quote the request: it gives a short hash and a length for the part it cut out.
