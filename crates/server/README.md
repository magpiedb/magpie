# magpie-server

One process that takes OpenTelemetry traces over OTLP and writes them to one Magpie store, or to one store per tenant (section "Tenants"). It also serves a JSON query API.

Why: a store has one writer. When many app instances send traces, this server is that one writer.

## Run it

```sh
cargo build --release -p magpie-server
target/release/magpie-server --dir ./traces
```

| flag | default | meaning |
|---|---|---|
| `--dir` | (one of the two) | The store directory. Made if it does not exist. |
| `--tenants-dir` | (one of the two) | One store per tenant, in `<dir>/<tenant id>`. See "Tenants". |
| `--max-open-tenants` | `100` | Tenants: stores open at once. |
| `--tenant-idle-secs` | `300` | Tenants: a store that no request used for this long is closed. |
| `--http-addr` | `127.0.0.1:4318` | OTLP/HTTP (`POST /v1/traces`) and the query API. |
| `--grpc-addr` | `127.0.0.1:4317` | OTLP/gRPC. |
| `--durability` | `disk` | What an accepted export survives. `disk`: a machine crash. `os`: a crash of the server process. `none`: nothing after the last commit. |
| `--max-body-bytes` | `16777216` | The largest request body, before and after gzip decoding. Larger: `413`. |

New spans are searchable at the next commit, about 0.5 s after they arrive (`Options::commit_interval` in magpie-core).
SIGINT or SIGTERM stops both listeners, waits for requests in progress, and closes the store (a final commit).

The default addresses accept local connections only. There is no TLS and no authentication: to accept traces from other machines, use `--http-addr 0.0.0.0:4318` on a private network only.

## Send traces to it

Any OpenTelemetry SDK, with the standard environment variables:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf   # or http/json
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317 OTEL_EXPORTER_OTLP_PROTOCOL=grpc
```

An OpenTelemetry Collector, as one more exporter:

```yaml
exporters:
  otlphttp/magpie:
    endpoint: http://magpie-host:4318     # the exporter adds /v1/traces
  otlp/magpie:                            # or gRPC
    endpoint: magpie-host:4317
    tls: { insecure: true }
service:
  pipelines:
    traces:
      exporters: [otlphttp/magpie]
```

What is tested: the OpenTelemetry JS exporters for protobuf, JSON and gRPC (`e2e/`), and Rust clients (`tests/server.rs`). A Collector binary was not tested; it speaks the same protocol.

OTLP behavior:
- Bodies: protobuf (`application/x-protobuf`) and JSON (`application/json`), plain or gzip. gRPC accepts gzip.
- The response has the content type of the request. A span that cannot be stored (bad ids, no start time, end before start) is refused alone: the response is `200` with `partialSuccess` (`rejectedSpans`, `errorMessage`), and the other spans are stored.
- A body that cannot be decoded: `400` with a `google.rpc.Status` body. Do not retry. Unknown content type or encoding: `415`.
- The store cannot write (for example, the disk is full): `503`, gRPC `UNAVAILABLE`. OTLP clients retry these.
- Spans are written with `upsert`: a batch that arrives twice (a retry) is stored once.

## Query API

All bodies are JSON. They are the magpie-core types in their JSON shape, the same as in the Node package (`bindings/node/index.d.ts` has the types): field names are the Rust names in camelCase, and `null` is the same as a missing field. Unknown fields are refused, so a typo is a `400` that names the field, not a filter that matches everything. `testdata/query-examples.json` has examples with their answers. Every error is `{"error": "message"}` with `400` (bad request), `404` or `500`. An empty body is `{}`.

| request | body | response |
|---|---|---|
| `POST /v1/search` | `{filter, sort, limit, cursor, previewChars}` | `{"spans": [{traceId, spanId, startedAt}], "nextCursor": c}` |
| `POST /v1/count` | `{filter}` | `{"count": n}` |
| `POST /v1/traces/find` | `{filter: traceFilter, anySpan: [filter], anyScore: [scoreFilter], sort, limit, cursor, previewChars}` | `{"count": n, "traces": [trace], "nextCursor": c}` (`count`: all matches, not only the returned ones) |
| `POST /v1/aggregate` | `{filter, groupBy, metrics, percentiles, sort, limit}` | `{"rows": [{key, count, sums, percentiles}]}` |
| `GET /v1/traces/:id` | | `{"spans": [span]}`, or `404` when the trace has no spans |
| `GET /v1/traces/:id/scores` | | `{"scores": [score]}` |
| `POST /v1/scores` | `{"scores": [score]}` | `{"written": n}` |
| `POST /v1/sessions/find` | `{filter: {userId, from, to}, sort, limit}` | `{"count": n, "sessions": [session]}`, newest first (ties by session id) |
| `GET /v1/sessions/:id` | | `{"session": session, "traces": [trace]}` (traces oldest first), or `404` when no trace has this session id |
| `GET /healthz` | | `ok` |

- `filter` (all set fields must hold, on one span): `text`, `traceId`, `kind`, `model`, `userId`, `sessionId`, `name`, `service`, `environment`, `tag`, `hasError`, `from`, `to` (ms, `from <= startedAt < to`), `rootOnly`, `attributes`.
  - `text`: `{"words": "refund policy"}` (every word, in input or output) or `{"phrase": "refund policy"}` (next to each other).
  - `attributes`: exact match, `{"path": value}` or `[["path", value]]`. A dot in a key is a path step, so the flat OpenTelemetry key and a nested object match the same path: `{"gen_ai.tool.name": "lookup_order"}`. Resource attributes are under `resource`: `"resource.host.name"`.
- `traceFilter`: `traceId`, `userId`, `sessionId`, `name` (of the root span), `hasError`, `from`, `to`, `tag`, `service`, `environment`.
- `scoreFilter`: `name` (required), `min`, `max`, `label`, `source`.
- `sort`: `"newest"` (default) or `"oldest"`. Ties: `spanId`, then `traceId` (spans); `traceId` (traces). `limit`: default 50, at most 10000. `limit: 0` with `/v1/traces/find` returns only the count.
- `cursor`: the `nextCursor` of the page before; `nextCursor` is `null` on the last page. A cursor is a position in the sort order (the key of the last row), not a saved result: each page is read as of its own call, and costs about as much as page 1 (no offset). A row whose sort key does not change is returned exactly once, in order, also while writes go on; a new row that sorts before the position (with `"newest"`: newer than page 1) is not returned and does not shift later pages; a new row that sorts after it comes on a later page. A trace whose start moves during the walk (an earlier span arrives) can come twice or not at all. A cursor given with another `sort`, or to the other list, is an error, and so is a string that is not a cursor.
- `previewChars`: every row gets `inputPreview` and `outputPreview`: the first `previewChars` characters of each span's `input` and `output` (search); of the root span's `input` and of the `output` of the span that ended last among those with an output (ties: earlier start, then smaller span id) (traces). Read from the stored spans: one stored span per search row, one or two per trace. Without it, rows have no such fields.
- `groupBy`: `"all"` (default), `{"field": "traceId" | "kind" | "model" | "userId" | "sessionId" | "name"}`, or `{"time": {"bucketMs": 3600000}}`. `metrics` (exact sums): `"inputTokens"`, `"outputTokens"`, `"totalTokens"`, `"costNanos"`, `"durationMs"`, `"errorCount"` (failed spans). `sums` are in the order of `metrics`.
  - `percentiles` of span duration: `[{"p": 95}, {"p": 99.9, "approx": true}]` (p from 0 to 100, at most 4 decimals). Exact: the nearest-rank rule. `approx`: a sketch, at most 1% off, small memory for any span count. Spans that have not ended do not count; a group where none has ended gets `null`. The row has `percentiles` (in the order asked) only when the query asks for some. A query with percentiles reads every matching span (saved sums hold no durations).
  - `sort`: `{"by": "count" | {"sum": i} | {"percentile": i}, "order": "desc" | "asc"}` (default `"desc"`; `i` indexes the row's `sums` or `percentiles`). Ties by key; `null` values last. `limit`: keep that many rows after the sort (default: all). Top 10 users by cost: `{"groupBy": {"field": "userId"}, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 10}`. `key`: the value (`"gpt-4o"`), the bucket start (`1764000000000`), or `null` (groupBy `"all"`, or spans with no value for the field).
- `trace`: `traceId`, `rootSpanId`, `startedAt`, `endedAt`, `name`, `userId`, `sessionId`, `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `costNanos`.
- `session`: `sessionId`, `userId`, `startedAt`, `endedAt`, `traceCount`, `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `costNanos`, `firstTraceId`, `lastTraceId`, `firstInput`, `lastOutput`. A trace's session is the `sessionId` of its root span, or else of its earliest span that has one. Sums are over the session's traces; `startedAt` is its first trace's start; `userId` is of its earliest trace that has one. `firstInput`: the first 200 characters of the root span input of the first trace (earliest start, ties by `traceId`); `lastOutput`: the same of the root span output of the last trace (latest start, ties by `traceId` ascending). Session `filter`: `userId`, `from`, `to` (ms, `from <= session start < to`). `limit: 0` returns only the count.
- `span` and `score`: the magpie-core `Span` and `Score` types (`traceId`, `spanId`, `parentSpanId`, `startedAt`, `endedAt`, `inputTokens`, `status`: `"unset" | "ok" | "error"`, ...). In `POST /v1/scores`, `at` may be left out: it is then the time the server receives the score.

Example:

```sh
curl -s localhost:4318/v1/traces/find -d '{"filter": {"hasError": true}, "anySpan": [{"text": {"words": "refund"}}], "limit": 10}'
```

## Tenants

For a company that keeps the traces of many customers (ANU-34). With `--tenants-dir`, each tenant has its own store, in its own folder: no query can see another tenant's spans, a tenant can be deleted by deleting its folder, and the same trace id in two tenants is two traces.

- Every request names its tenant in the header `x-magpie-tenant` (gRPC: the metadata key `x-magpie-tenant`): OTLP exports, queries and scores. Without it: `400`. A server with `--dir` refuses the header (`400`), so a caller never thinks its data is apart when it is not.
- The server trusts the header. Put it behind a proxy or an OpenTelemetry Collector that authenticates the caller and sets the header (the Collector's `headers_setter` extension). The tenant is not read from the spans' resource attributes: those come from the client, and one export could then mix tenants.
- A tenant id is 1 to 64 characters of `a-z`, `0-9`, `_` and `-`. Lower case only: on a file system that ignores case (macOS by default), `Acme` and `acme` would be one folder.
- A write (OTLP export, `POST /v1/scores`) makes the tenant's store if it has none. A query of a tenant with no store is a `404`, and no folder is made.
- A tenant's store opens at its first request and closes after `--tenant-idle-secs` without requests. When `--max-open-tenants` stores are open, the one used longest ago closes first; if every open store is in use by a request, the request gets `503` (OTLP clients retry). A close commits; with durability `os` or `disk`, what a failed close did not commit is replayed from the write log at the next open.
- Why a limit: an open store holds 21 threads and about 7 MB of memory with no data, 11 to 25 MB after small writes (`bench/tenants`, `results/tenants-*.json`). The Mac of that test allows 6,144 threads per process (`sysctl kern.num_taskthreads`): the 293rd open store failed, and the next commit of an open store failed too. Each tenant store gets a 32 MB writer heap and a 32 MB queue (one store alone gets 256 MB each). By magpie-core's rule (`Options::max_queued_bytes`: 2 to 3 times the queue plus the heap) a store that takes writes then holds about 100 to 130 MB at most; not measured.
- Shutdown closes every tenant store.

## Mapping: OpenTelemetry span -> Magpie span

`src/genai.rs`, `MAPPING_VERSION = 1`. It follows the OpenTelemetry GenAI semantic conventions, `open-telemetry/semantic-conventions-genai` release v0.1.0 (2026-11-21). These are still marked "Development", so the mapping has its own version, and every stored span has `magpie.mapping: 1` in its attributes. It also reads older GenAI names and a few clear names of the Vercel AI SDK and OpenInference. The first name found wins.

| Magpie field | taken from |
|---|---|
| `traceId`, `spanId`, `parentSpanId` | the OTLP ids, as lowercase hex. An all-zero parent is no parent. |
| `startedAt`, `endedAt` | the OTLP times, ns -> ms (rounded down). End time 0: still running (`endedAt` null). |
| `name` | the span name |
| `kind` | `gen_ai.operation.name`: `chat`, `generate_content`, `text_completion`, `realtime_inference` -> `model_generation`; `execute_tool` -> `tool_call`; `invoke_agent` -> `agent_run`; other operations as they are (`embeddings`, `retrieval`, `invoke_workflow`, ...). Without it: the first word of the span name if it is one of those operations; else OpenInference `openinference.span.kind` (`LLM`, `TOOL`, `AGENT`, `EMBEDDING`, else lowercase); else Vercel `ai.operationId` (`*.doGenerate`, `*.doStream` -> `model_generation`, `*.doEmbed` -> `embeddings`, `ai.toolCall` -> `tool_call`, else the id); else the OTel span kind (`internal`, `server`, `client`, `producer`, `consumer`). |
| `model` | `gen_ai.response.model`, `gen_ai.request.model`, `llm.model_name`, `ai.response.model`, `ai.model.id` |
| `inputTokens` | only for `model_generation` and `embeddings` spans: `gen_ai.usage.input_tokens`, `gen_ai.usage.prompt_tokens`, `llm.token_count.prompt`, `ai.usage.inputTokens`, `ai.usage.promptTokens`, `ai.usage.tokens` |
| `outputTokens` | same rule: `gen_ai.usage.output_tokens`, `gen_ai.usage.completion_tokens`, `llm.token_count.completion`, `ai.usage.outputTokens`, `ai.usage.completionTokens` |
| `input` | `gen_ai.system_instructions` + `gen_ai.input.messages`; else `gen_ai.tool.call.arguments`, `gen_ai.retrieval.query.text`, `gen_ai.prompt`, `ai.prompt.messages`, `ai.prompt`, `ai.toolCall.args`, `ai.toolCall.input`, `input.value`; else OpenLLMetry `gen_ai.prompt.N.*`; else span events: `gen_ai.client.inference.operation.details`, `gen_ai.content.prompt`, `gen_ai.{system,user,assistant,tool}.message` |
| `output` | `gen_ai.output.messages`; else `gen_ai.tool.call.result`, `gen_ai.completion`, `ai.response.text`, `ai.response.object`, `ai.toolCall.result`, `ai.toolCall.output`, `ai.response.toolCalls`, `output.value`; else `gen_ai.completion.N.*`; else events `gen_ai.client.inference.operation.details`, `gen_ai.content.completion`, `gen_ai.choice` |
| `userId` | span `user.id`, `enduser.id`, `ai.telemetry.metadata.userId`; else the same on the resource |
| `sessionId` | span `session.id`, `gen_ai.conversation.id`, `ai.telemetry.metadata.sessionId`; else the same on the resource |
| `service` | resource `service.name` |
| `environment` | resource `deployment.environment.name`, `deployment.environment` |
| `status`, `error` | status `ERROR` -> `error`, with the status message, else the first exception event (`exception.type: exception.message`), else `error.type`. Status unset with an exception event: `error` is set (the span counts as failed). Status `OK`: no error. |
| `attributes` | every span attribute not used above, with its OTel key; resource attributes not used above under `resource`; `otel.scope.name`, `otel.scope.version`; `magpie.mapping`. `gen_ai.operation.name` and `gen_ai.request.model` (when the response model is used) stay. |
| `events` | every span event: `{"name", "time" (ms), "attributes"}` |

`input` and `output` are readable text, not JSON. A message becomes `role: text`, one line each; other objects become `key: value` lines. Why: it is easier to read, and real line breaks keep every word a word. (The core also indexes a word after a JSON escape like `\nRefund` as `refund`, so JSON text is found too.)

Why tokens come from model calls only: an `invoke_agent` span reports the sum of the model calls under it (the conventions say so). Counting both would count the same tokens twice in trace totals and sums. The agent's own numbers stay in its attributes.

## Limits

- No TLS, no authentication, no rate limit. Use it on a private network.
- One store, one directory. A second writer on the same directory is refused. With `--tenants-dir`, one store per tenant; one server per tenants folder.
- Tenants: a lock is held while a tenant store opens or closes, so other tenants' first requests wait for it (ms; longer if a close waits for a merge). Each active tenant commits on its own 0.5 s timer, so commits (and disk flushes) grow with the number of tenants that write at the same time.
- Not stored: span links, `traceState`, flags, dropped counts, scope attributes, schema URLs.
- `cost` and `tags` are not set: OpenTelemetry has no standard names for them.
- The GenAI conventions are still in development. When they change, the mapping changes, and `MAPPING_VERSION` goes up. Spans already stored keep the old mapping.
- Numbers in JSON responses are plain JSON numbers. `costNanos` sums above 2^53 lose precision in JavaScript.
- At most 16 export requests are decoded and written at the same time; others wait. This bounds memory, not speed.
- Speed was not measured. Do not read numbers from the tests.

## Tests

```sh
cargo test --release -p magpie-server                  # mapping unit tests, OTLP HTTP/gRPC + query API (tests/server.rs), shared JSON examples (tests/examples.rs), tenants (tests/tenants.rs)
cargo build --release -p magpie-server && cd crates/server/e2e && npm ci && npm test
```

`e2e/run.mjs` starts the server on free ports, sends one fake agent run (an agent span, two model calls with prompts, a failing tool call) through each of the OpenTelemetry JS exporters (protobuf, JSON, gRPC), finds each run through the HTTP API by a word from its prompt, checks the spans and the trace summary, then stops the server with SIGTERM and checks that it closed the store. No real model is called: the spans and their GenAI attributes are made up in the script.
