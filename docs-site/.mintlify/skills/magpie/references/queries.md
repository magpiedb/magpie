# Magpie query reference

The fields of each query of `magpie-server`, from the docs pages "Queries" and "HTTP API" (https://docs.magpiedb.com/queries/overview.md and https://docs.magpiedb.com/reference/http-api.md). Every body is JSON. A field that is not on this page or on those pages does not exist: the server answers `400`. `null` is the same as a missing field. Times are Unix milliseconds.

## Routes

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

## Span filter

Every field that you set must hold on one span.

| field | matches |
|---|---|
| `text` | the `input` and `output` of the span: `{"words": "a b"}` (every word, any order), `{"phrase": "a b"}` (next to each other, in order), `{"contains": "efun"}` (a piece inside a word, like `LIKE '%efun%'`), `{"prefix": "look"}` (whole words, the last may go on) |
| `errorText` | the error message, with the same four kinds. `text` does not look in errors. |
| `traceId`, `kind`, `model`, `userId`, `sessionId`, `name`, `service`, `environment`, `tag` | the exact value |
| `hasError` | `true`: status `error`, or an error message |
| `from`, `to` | the start time in ms: `from <= startedAt < to` |
| `rootOnly` | `true`: spans with no parent |
| `attributes` | exact values at attribute paths: `{"gen_ai.tool.name": "lookup_order"}`. A dot is a step in the path. Resource attributes are under `resource` (`"resource.host.name"`). |
| `and`, `or`, `not` | `and: [filter]` (every one holds), `or: [filter]` (at least one holds), `not: filter` (it does not hold) |

Kinds from OpenTelemetry: `gen_ai.operation.name` `chat` and other model calls are `model_generation`, `execute_tool` is `tool_call`, `invoke_agent` is `agent_run`. Other names stay as they are.

A span with no value for a field does not have that value: `{"not": {"model": "gpt-x"}}` also matches the spans with no model.

## Trace query (`/v1/traces/find`)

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

## Pages

- `sort`: `"newest"` (default) or `"oldest"`.
- `limit`: default 50, at most 10,000. `"limit": 0` on `/v1/traces/find` gives only the count.
- `cursor`: the `nextCursor` of the page before, with the same body and the same `sort`. `nextCursor` is `null` on the last page.

## Sums (`/v1/aggregate`)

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

## Sessions and scores

A session is a conversation: the traces with one `sessionId`.

```sh
curl -s localhost:4318/v1/sessions/find -d '{"filter": {"userId": "user-7"}, "limit": 10}'
curl -s localhost:4318/v1/sessions/chat-42
curl -s localhost:4318/v1/traces/5b8efff798038103d269b633813fc60c/scores
curl -s localhost:4318/v1/traces/find -d '{"anyScore": [{"name": "quality", "label": "fail", "source": "human"}]}'
```

A session row has `firstInput` and `lastOutput`. A score is a number, a yes or no, or a label on a trace, a span or a session, from a person, an LLM judge or a test.

## Errors

A query with an unknown field, or a value of the wrong type, gets `400` with the place and the names that the field takes. The message does not quote the request: it gives a short hash and a length for the part it cut out.
