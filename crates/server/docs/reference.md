# magpie-server: the long reference

For people who change the server: every rule, with its reason and its test. Users read [docs.magpiedb.com](https://docs.magpiedb.com/reference/server).

One process that takes OpenTelemetry traces over OTLP and writes them to one Magpie store, or to one store per tenant (section "Tenants"). It also serves a JSON query API. API keys decide who may read and write which tenant (section "API keys"), and both ports can use TLS (section "TLS"). The one store can also be kept in an S3 bucket, and other servers can answer queries from the bucket (section "S3").

Why: a store has one writer. When many app instances send traces, this server is that one writer.

## Quick start

Build, start, send a trace and ask questions: [`docs/guide/quick-start.md`](../../../docs/guide/quick-start.md). How to send from an app or a framework: [`docs/guide/opentelemetry.md`](../../../docs/guide/opentelemetry.md) and the section "From an agent framework" below. Sample agent runs in the viewer in one command: `magpie-server demo` (section "Run it"). A whole demo on a bigger sample data set: `scripts/demo.sh` (`docs/DEMO.md`). In a container: section "Docker". From the terminal, `magpie-server setup` prints the setup for the app in a folder and `magpie-server doctor` checks a running server (section "Check and set up from the terminal"). This file is the reference of every flag and route.

## Run it

```sh
magpie-server --dir traces
```

That is a whole server: one store in the folder `traces`, for programs on this machine only. How to get the program: [`docs/guide/quick-start.md`](../../../docs/guide/quick-start.md). From the sources, `cargo build --release -p magpie-server` makes `target/release/magpie-server`.

Since 0.2.0 the server says at its start where to go (D594). More lines come only when there is a reason: API keys, retention, tenants, a price table, masking, a warning.

```text
magpie-server <version> is running. Stop it with Ctrl-C.
  Data         traces (9 spans)
  Viewer       http://127.0.0.1:4318/
  Send traces  http://127.0.0.1:4318 (OTLP/HTTP), 127.0.0.1:4317 (OTLP/gRPC)
```

The store format and the version of the GenAI mapping are in `magpie-server --version` and `GET /v1/version`, the mask rules in `GET /v1/mask`.

For many customers, with keys, TLS and other machines (first make the files: sections "API keys" and "TLS"):

```sh
magpie-server --tenants-dir tenants \
  --auth keys --keys-file keys.jsonl \
  --tls-cert cert.pem --tls-key key.pem \
  --http-addr 0.0.0.0:4318 --grpc-addr 0.0.0.0:4317
```

| other commands | section |
|---|---|
| `magpie-server keygen`: make an API key | "API keys" |
| `magpie-server import`: load old traces from files | "Import old traces" |
| `magpie-server doctor`, `magpie-server setup`: check a server, set up an app | "Check and set up from the terminal" |
| `magpie-server mask-test`: try a mask policy on a text | "Masking" |
| `magpie-server demo`: sample agent runs in a store of their own, then the server on it | below |
| `magpie-server backup`: a copy while the server runs | "Backup" |
| `magpie-server upgrade`: a store of an older release | "Upgrade a store in place" |

The store in a bucket, and servers that read it: section "S3".

With no `--dir`, the store is `magpie/traces` in the data folder of the user: `~/Library/Application Support` on macOS, `$XDG_DATA_HOME` or `~/.local/share` on Linux, `%LOCALAPPDATA%` on Windows; the start message names it. With no home folder (`HOME` not set) `--dir` is required, and `--s3` always needs `--dir`. `magpie-server demo` takes the flags of the server: it writes 22 made-up agent runs (sessions, tool calls, a retry loop, errors, tokens, costs, scores) into `magpie/demo` (or `--dir`), prints the viewer address first, and starts the server on that store. A second run replaces the samples. A `--dir` whose store has real traces and not the samples (a span with no environment `demo`, and no sample run) is refused, and nothing is written: the made-up runs would mix with real traces and their sums. A demo store keeps the traces sent to it (and the test span of `doctor`) when the demo runs again. When the server makes the data folder `magpie` itself, it is for the user alone (mode 700): traces hold prompts. With port 4318 or 4317 in use, it listens on free ports and says so. Not with `--tenants-dir`, `--s3` or `--no-ui`.

| flag | default | meaning |
|---|---|---|
| `--dir` | the data folder of the user | The store directory. Made if it does not exist. |
| `--tenants-dir` | (one of the two) | One store per tenant, in `<dir>/<tenant id>`. See "Tenants". |
| `--max-open-tenants` | `100` | Tenants: stores open at once. |
| `--tenant-idle-secs` | `300` | Tenants: a store that no request used for this long is closed. |
| `--http-addr` | `127.0.0.1:4318` | OTLP/HTTP (`POST /v1/traces`, and `/api/public/otel/v1/traces` for the Langfuse SDK; `/v1/logs` keeps GenAI events only; `/v1/metrics` is answered and not stored) and the query API. An IP address and a port (a host name is not looked up). |
| `--grpc-addr` | `127.0.0.1:4317` | OTLP/gRPC. An IP address and a port. |
| `--metrics-addr` | (none) | Also serve `GET /metrics` (Prometheus) on this address, alone and with no key: an address that only Prometheus reaches.  See "Metrics". |
| `--durability` | `disk` | What an accepted export survives. `disk`: a machine crash. `os`: a crash of the server process. `none`: nothing after the last commit. |
| `--min-free-mb` | 5% of the volume, at least `16`, at most `1024` | The free space that every store keeps on its volume: under it, new spans and scores are refused. `0`: no reserve. See "A full disk". |
| `--retention` | (keep everything) | Keep spans this long, in every store: a whole number and `s`, `m`, `h` or `d` (`30d`, `12h`). See "Retention". |
| `--tenant-settings` | (every tenant has `--retention`) |  With `--tenants-dir`: a JSON file with a retention per tenant, over `--retention`. Read again when it changes. See "Retention", "A retention per tenant". |
| `--prices` | the built-in table | A price table file (JSON); since 0.2.0: over the table in the box. The cost of a model call that comes with tokens and no cost is computed from it. Read again when it changes. See "Cost". |
| `--no-builtin-prices` | (off) |  No price table in the box: only `--prices`, or no cost is computed. |
| `--mask` | (nothing is masked) | A mask policy file (JSON). Private data is replaced in every span and score before it is stored. See "Masking". |
| `--pieces` | `on` | Keep a repeated piece of a long text once (a pointer), in every store. `--pieces off` writes every new text whole. A store opens with either value. Up to 0.3.0 the default was off. |
| `--store-block-kb` | `1024` | The stored spans are packed in blocks of about this size (4 to 16384), in every store. Smaller: faster reads of spans and previews, more disk. For new files only. Measured: `docs/FINDINGS.md` F189. |
| `--pack-after` | not set | Since 0.5.0. The texts of a trace go into a pack file when each of its spans started longer ago than this (`7d`), in every store. Not set: no pack is made. Not with `--read-only`. `docs-site/operations/tight-pack.mdx`. |
| `--pack-scan-mb` | `2048` | Since 0.5.0. The most packed text, in MiB, that one text search may open. A search over it gets `400`. Not with `--read-only`, which has the default. |
| `--max-body-bytes` | `67108864` | The largest request body, before and after gzip decoding: 64 MiB, the default that the OTLP spec recommends. An SDK's full batch (512 spans) of model calls of 50 KB each is about 26 MB. Larger: `413` (gRPC: `RESOURCE_EXHAUSTED`, also for a message on the wire; OTLP clients do not send it again). See "Limits". |
| `--allowed-host` | (none) | Answer requests sent to this host name too (`Host`, gRPC `:authority`); give it again for more. With no keys on a loopback address the server answers only to `localhost` and IP addresses; with no keys this flag turns that check on for any address. With keys there is no check. See "Host names". |
| `--cors-origin` | (none: no CORS header at all) | A web app on this origin (exact: scheme, host and port, such as `https://dashboard.example.com`) may call the HTTP API from the browser; give it again for more. Not `*`. Needs `--auth keys`. See "CORS". |
| `--cors-allow-no-keys` | (off) | `--cors-origin` on a server with no keys: those origins may then only read. See "CORS". |
| `--ingest-memory-mb` | `512` | What the decodes of the writes in flight may take at once (counted from the bytes before the decode: protobuf by its schema, JSON by every value in it; not below the real decode in any shape measured). A request that alone would take more: `413 DECODE_TOO_LARGE` (gRPC `RESOURCE_EXHAUSTED`); the others wait for it. See "Limits". |
| `--why-memory-mb` | a quarter of the memory of the container or the machine, at most `960` | What one question of `POST /v1/traces/why` may take. A question that needs more reads a sample of the runs, and its answer says so. |
| `--max-list-items` | `10000` | The most items of one list of a request, counted before the decode: OTLP attributes (of a span, the resource, the scope, an event, a link), events and links of a span, values of an array or a kvlist (also nested), resources, scopes; a JSON array of the query API, the words of a `words` text, the scores of one write (in OTLP/JSON only the spans of a scope are not counted). A protobuf field of one message that comes twice: `400`. More: `413 LIST_TOO_LONG` (gRPC `RESOURCE_EXHAUSTED`). The spans of a scope have their own cap. See "Limits". |
| `--max-spans-per-request` | `100000` | OTLP: the most spans in one request. More: `413` (gRPC `RESOURCE_EXHAUSTED`), counted before the decode (protobuf and JSON). See "Limits". |
| `--header-timeout` | `30s` | HTTP: the headers of a request must arrive in this time (`ms`, `s`, `m`, `h` or `d`); an idle keep-alive connection is closed after it; a gRPC connection must send its first request in it. See "Slow clients". |
| `--body-timeout` | `60s` | A request body must arrive in this time once it is read: else `BODY_TIMEOUT` and the connection closes (OTLP: `503` with `Retry-After`; other routes: `408`). gRPC: the whole export (wait, body, write), else `DEADLINE_EXCEEDED`. See "Slow clients". |
| `--max-connections` | `1024` | Connections at a time, on each port (TLS handshakes count). The next one waits in the system's queue until one closes. |
| `--grpc-max-connection-age` | `10m` | A gRPC connection is asked to close after this time (GOAWAY: the requests in progress end); clients open a new one. See "Slow clients". |
| `--max-mapped-bytes` | 2 x `--max-body-bytes` (128 MiB) | OTLP: the most bytes of one request's spans, each with a copy of its resource and scope. More: `413` (gRPC `RESOURCE_EXHAUSTED`), before any copy is made. See "Limits". |
| `--auth` | (none) | `keys`: reading or writing trace data needs an API key (`--keys-file`). `trusted-header`: tenants only, `x-magpie-tenant` is trusted. With `--tenants-dir`, one of the two is required. See "API keys". |
| `--keys-file` | | The key file, with `--auth keys`. |
| `--public-url` | (none: no browser login) |  With `--auth keys`: the MCP browser login (OAuth), so an agent connects to `<url>/mcp` by its URL alone and a person approves it once in the browser. The address the agents use: `https://...`, or `http://` only for `127.0.0.1`, `[::1]` or `localhost`; no path. See "MCP", "Log in from the browser". |
| `--logins-file` | `mcp-logins.json` next to `--keys-file` |  Where the MCP logins are kept (hashes only, mode 600). Only with `--public-url`. |
| `--trusted-proxy` | (none: no proxy is trusted, not even loopback) | With `--public-url`: a proxy in front of the server, an IP address or an aligned network in CIDR notation (`10.0.0.5`, `10.0.0.0/8`, `fd00::/8`). Repeat it for more. Its `X-Forwarded-For` or `Forwarded` names the caller that the login limits count. Not a host name, a port or `/0`. See "Log in from the browser". |
| `--tls-cert`, `--tls-key` | (none) | TLS on both ports: the certificate chain (PEM, the server's certificate first) and its private key (PEM). When the server's own certificate (the first) is not valid now, the server does not start; when it ends soon, or another certificate of the file is not valid, a warning. See "TLS". |
| `--no-ui` | (the viewer is on) | Do not serve the read-only web viewer at `/` and `/ui/*`. See "Viewer". |
| `--no-mcp` | (MCP is on) | Do not serve MCP at `POST /mcp` (read-only tools for AI agents). See "MCP". |
| `--s3` | (local disk only) | `s3://<bucket>/<prefix>`: the store is kept in a bucket. With `--dir`: this server is the writer. With `--read-only`: it answers queries from the bucket. Not with `--tenants-dir`. See "S3". |
| `--s3-endpoint` | `AWS_ENDPOINT_URL`, or AWS | Another S3 service, for example a MinIO: `http://127.0.0.1:9000`. It takes `http` with no variable. `AWS_ENDPOINT_URL_S3` wins over it. |
| `--s3-upload-interval` | `10s` | Writer: at most one upload per this time (`ms`, `s`, `m`, `h` or `d`). At most half of `--s3-lease`. |
| `--s3-lease` | `60s` | Writer: a new writer does not start while the newest manifest in the bucket is younger than the lease of the writer that made it. |
| `--s3-take-over` | (off) | Writer: start although another writer may hold the store. That writer then stops accepting writes. |
| `--s3-ack` | `disk` | Writer (since 0.5.0): when a write is answered. `disk`: when it is on the local disk. `bucket`: when it is in the bucket, so a lost disk takes no answered write with it. |
| `--s3-no-lifecycle-rule` | off | Writer (since 0.5.0), with `--s3-ack bucket`: you say that no lifecycle rule of the bucket deletes or moves objects under `<prefix>/cluster/`. For keys that may not read the rules. |
| `--s3-gc-grace` | `30m` | Writer: an object that the store no longer needs is deleted after this time. |
| `--s3-gc-interval` | `10m` | Writer: how often old objects are deleted. |
| `--read-only`, `--cache-dir` | | With `--s3` and no `--dir`: a read-only server on the bucket, with its block cache in this folder. |
| `--cache-mb` | `1024` | Read-only: the most megabytes in `--cache-dir`. |
| `--cache-block-kb` | `256` | Read-only: the bucket is read in blocks of this size. |
| `--s3-refresh` | `5s` | Read-only: how often the server looks for a newer manifest. At most half of the writer's `--s3-gc-grace`. |

`magpie-server --version` prints the build, the store format it reads and writes, and the version of the GenAI mapping: `magpie-server 0.5.0 (store format 15, GenAI mapping v4)`. `--help` prints every flag. A wrong flag prints its reason and one line that points to `--help`, with exit code 2 (D-ur-6).

New spans are searchable after the next commit. The store commits 0.5 s after the first write that waits for a commit (`Options::commit_interval` in magpiedb), and the commit itself takes time (with `--durability disk`, a full flush of the disk) before a query sees it. A later write can join the same commit and wait less than 0.5 s. A busy machine can take longer (`tests/searchable.rs`, F90).
SIGINT or SIGTERM stops both listeners, waits for requests in progress, and closes the store (a final commit). A slow client cannot hold that wait for long: its request ends at `--header-timeout` or `--body-timeout` (an export to a slow reader still has no limit, see "Limits").

The default addresses accept local connections only. To accept traces from other machines (`--http-addr 0.0.0.0:4318`), use API keys and TLS, or a private network.

## Send traces to it

Any OpenTelemetry SDK, with the standard environment variables:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
export OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
```

`http/json` works too, but the Python SDK does not have it. For gRPC:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317
export OTEL_EXPORTER_OTLP_PROTOCOL=grpc
```

With API keys and TLS, the key goes into a header (`%20` is the space). The last line is only for a certificate that no public CA signed: the certificate of your own CA, or the test certificate itself.

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=https://magpie-host:4318
export OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20mgp_..."
export OTEL_EXPORTER_OTLP_CERTIFICATE=ca.pem
```

The `grpc` setting works only when the SDK makes its exporter from these variables (for example the Node `NodeSDK` with no `traceExporter`, or Python's `opentelemetry-instrument`). An exporter made in the code speaks the protocol of its package, whatever these variables say. The Vercel AI SDK setup of "From an agent framework" below makes an HTTP exporter that reads the address from these variables: with it, use `http/protobuf` and port 4318, or no span is stored. The LangChain, LlamaIndex, OpenAI Agents and Mastra setups have the HTTP address in their code.

An OpenTelemetry Collector, as one more exporter:

```yaml
receivers:
  otlp:
    protocols: { grpc: {}, http: {} }
exporters:
  otlp_http/magpie:
    endpoint: https://magpie-host:4318    # the exporter adds /v1/traces
    headers: { authorization: "Bearer ${env:MAGPIE_KEY}" }
    tls: { ca_file: ca.pem }              # not needed for a certificate of a public CA
  otlp_grpc/magpie:                       # or gRPC
    endpoint: magpie-host:4317
    headers: { authorization: "Bearer ${env:MAGPIE_KEY}" }
    tls: { ca_file: ca.pem }              # without TLS on the server: tls: { insecure: true }
service:
  pipelines:
    traces:
      receivers: [otlp]
      exporters: [otlp_http/magpie]       # add it to the list of your other exporters
```

To a server with no TLS, the gRPC exporter needs `tls: { insecure: true }`: else the Collector tries TLS, logs `tls: first record does not look like a TLS handshake`, and drops the spans. An `http://` in the endpoint does not turn TLS off. The old names `otlphttp` and `otlp` work too, with a warning that they are deprecated.

What is tested: the OpenTelemetry JS exporters for protobuf, JSON and gRPC, with an API key and TLS from the environment variables above (`e2e/`), and Rust clients (`tests/server.rs`, `tests/auth.rs`). The Collector was run on 2026-12-07 (`otelcol` 0.166.0): over HTTP and gRPC, with no key and with a key and TLS.

**Metrics and logs are not stored, except GenAI events.** Magpie stores traces. The one exception: a log record that is a GenAI event of a span (`gen_ai.*.message`, `gen_ai.choice`, `gen_ai.client.inference.operation.details`) or a `gen_ai.evaluation.result` is stored ([GenAI events in logs](#genai-events-in-logs)); the rest of this paragraph is about every other log record. Some apps send metrics or logs to the same address too: OpenLIT sends metrics and events (logs) by default, and Claude Code sends its events as logs. `POST /v1/metrics`, `POST /v1/logs` and their gRPC services answer `200` (gRPC `OK`) with the OTLP partial success: every data point or log record is counted as rejected (`rejectedDataPoints`, `rejectedLogRecords`), and `errorMessage` starts with `Magpie stores traces only`. Nothing of the request is stored, and a client does not send it again. The request passes the same checks as `POST /v1/traces` (a key with the `write` right, the tenant, the body limit, `429 BUSY`), but no store opens for it. The server prints one line on stderr for the first metrics request and one for the first logs request (`src/signals.rs`, `tests/metrics_logs.rs`).

- Before, these routes answered `404` (gRPC `UNIMPLEMENTED`), and the OpenTelemetry Python SDK logged `Failed to export metrics batch code: 404, reason: Not Found` at every export. Now it logs nothing: run on 2026-12-06 with `opentelemetry-sdk` 1.46.1 (OTLP/HTTP and gRPC) and OpenLIT 1.45.0 (`openlit.init(otlp_endpoint=...)`, metrics and events on), whose traces were stored. The Python SDK does not read the body of a `200`; the JS SDK (`@opentelemetry/otlp-exporter-base` 0.302.0) gives a partial success to its `diag` logger as a warning.
- To stop sending them, turn the exporter off in the app: `OTEL_METRICS_EXPORTER=none`, `OTEL_LOGS_EXPORTER=none` (OpenLIT: `disable_metrics=True`, `disable_events=True`).

### From an agent framework

Each framework below sends OpenTelemetry spans; Magpie reads their GenAI attribute names (section "Mapping"). The setups are from each project's own docs (links). The Vercel AI SDK (2026-12-03), LangChain with LangGraph, LlamaIndex (both ways, 2026-12-06) and Mastra (2026-12-13) setups were run against Magpie with mock models. These runs used no API key and made no call to a provider. On 2026-12-07 the OpenAI Agents SDK (against a local mock of the OpenAI API) and the Claude Agent SDK (2 real runs and mock runs) were run too, and the ids of each framework (`userId`, `sessionId`) were checked. With API keys, add the header to each exporter (`authorization: Bearer mgp_...`), or set `OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20mgp_..."`.

**OpenAI Agents SDK (Python)**, through the OpenInference instrumentation ([its README](https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-openai-agents); the SDK's own tracing page lists such processors: [openai.github.io/openai-agents-python/tracing](https://openai.github.io/openai-agents-python/tracing/)). It writes OpenInference attributes (`openinference.span.kind`, `input.value`, `output.value`, `llm.model_name`). Tested on 2026-12-07 with `openai-agents` 0.26.2 and `openinference-instrumentation-openai-agents` 2.9.0, against a local mock of the OpenAI API: the run is found by a word of its prompt, with the model and the tokens on the model span (`model_generation`); the agent spans are `agent_run`.

```python
# pip install openai-agents openinference-instrumentation-openai-agents opentelemetry-sdk opentelemetry-exporter-otlp
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from openinference.instrumentation.openai_agents import OpenAIAgentsInstrumentor

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter("http://127.0.0.1:4318/v1/traces")))
OpenAIAgentsInstrumentor().instrument(tracer_provider=provider)
# ... then run your agents as usual
```

The ids of the trace: run the agents inside OpenInference's `using_session` and `using_user`. `RunConfig(group_id=...)` also gives the trace its `sessionId`; `RunConfig(trace_metadata=...)` is not sent.

```python
from openinference.instrumentation import using_session, using_user

with using_session("chat-42"), using_user("user-7"):   # the trace's sessionId and userId
    ...  # your agents, as usual
```

With the Responses API (the SDK's default), the `output` of each `response` span is the whole response object as `key: value` lines (`created_at:`, `model:`, `object: response`, ...), and the agent spans have no input or output. With Chat Completions, the `output` is the answer: call `set_default_openai_api("chat_completions")` (from `agents`).

**Vercel AI SDK** ([ai-sdk.dev/docs/ai-sdk-core/telemetry](https://ai-sdk.dev/docs/ai-sdk-core/telemetry)). The current SDK sends its spans to the global OpenTelemetry tracer when you call `registerTelemetry(new OpenTelemetry())` (`@ai-sdk/otel`); it writes the GenAI names (`gen_ai.input.messages`, `gen_ai.usage.input_tokens`, ...). AI SDK 5 and 6 use `experimental_telemetry: { isEnabled: true }` on each call instead ([v5 docs](https://ai-sdk.dev/v5/docs/ai-sdk-core/telemetry)) and the `ai.*` names, which Magpie reads too. The AI SDK docs show no exporter; the Node SDK below is the standard OpenTelemetry one (in Next.js: `@vercel/otel` in `instrumentation.ts`). Tested with this code as it is and the SDK's `MockLanguageModelV4` (`ai` 7.0.188, `@ai-sdk/otel` 1.0.188, `@opentelemetry/sdk-node` 0.302.0): a `generateText` run is found by a word of its prompt. It has three spans: `invoke_agent` (kind `agent_run`), `chat` (kind `model_generation`, with the model, the tokens, counted once, and the prompt and answer as text) and `step 1`. Keep `await sdk.shutdown()` at the end of a short script, or its spans are not sent.

```js
// npm install ai @ai-sdk/otel @opentelemetry/sdk-node @opentelemetry/exporter-trace-otlp-proto
// OTEL_SERVICE_NAME=my-app OTEL_METRICS_EXPORTER=none OTEL_LOGS_EXPORTER=none OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 node app.mjs
import { NodeSDK } from '@opentelemetry/sdk-node'
import { OTLPTraceExporter } from '@opentelemetry/exporter-trace-otlp-proto'
import { registerTelemetry, generateText } from 'ai'
import { OpenTelemetry } from '@ai-sdk/otel'

const sdk = new NodeSDK({ traceExporter: new OTLPTraceExporter() })   // reads OTEL_EXPORTER_OTLP_ENDPOINT
sdk.start()
registerTelemetry(new OpenTelemetry())
// ... then generateText / streamText as usual
await sdk.shutdown()   // before a short script ends: it sends the last spans
```

The ids of the trace and the reasoning tokens (AI SDK 7): give `OpenTelemetry` these options in place of `new OpenTelemetry()`, and pass the ids with each call (`generateText` is imported from `ai`). Tested on 2026-12-07 with `ai@7.1.1`, `@ai-sdk/otel@1.0.191` and the SDK's mock model, with `generateText` and with `streamText`: the trace has `userId` `user-7` and `sessionId` `chat-42`. Without `includeRuntimeContext` the ids stay empty.

```js
registerTelemetry(new OpenTelemetry({
  usage: true,   // also the reasoning tokens
  enrichSpan: ({ runtimeContext: c }) => ({ 'user.id': c?.userId, 'session.id': c?.sessionId }),
}))

// generateText / streamText as usual; these two lines give the trace its userId and sessionId
// model: the model of your app, for example openai('gpt-4o') from @ai-sdk/openai
await generateText({ model, prompt: 'Where is my parcel?',
  runtimeContext: { userId: 'user-7', sessionId: 'chat-42' },
  telemetry: { includeRuntimeContext: { userId: true, sessionId: true } } })
```

- `OTEL_SERVICE_NAME` names the service (else `unknown_service:node`). The Node SDK also sends metrics, which Magpie does not store: `OTEL_METRICS_EXPORTER=none` stops them.
- `streamText`: read the stream to its end before `sdk.shutdown()`, with `await result.consumeStream()` or a `for await` loop over `result.textStream`. A stream that is never read stores no span.
- Not read: AI SDK 7 sends the time to first chunk as `gen_ai.client.operation.time_to_first_chunk`. It stays in the attributes, and `timeToFirstTokenMs` is empty.
- With AI SDK 5 or 6 (`ai` before 7 has no `registerTelemetry`): `npm install ai@6 @opentelemetry/sdk-node @opentelemetry/exporter-trace-otlp-proto` (or `ai@5`). Leave out the imports of `registerTelemetry` and `OpenTelemetry` (`@ai-sdk/otel`) and the `registerTelemetry(...)` call. Pass `experimental_telemetry: { isEnabled: true, metadata: { userId: 'user-7', sessionId: 'chat-42' } }` to each `generateText` or `streamText` call. Tested with `ai` 6.0.343 and its `MockLanguageModelV3`: a search for a word of the prompt finds the run, with its tokens; on 2026-12-07 also with `ai@5.0.296`, with the ids. In AI SDK 6, `await result.text` or `await result.usage` of a `streamText` is not enough before the shutdown: the root span is lost. AI SDK 5 sends no cached or reasoning tokens with `generateText`; with `streamText` it sends them.

**LangChain and LangGraph (Python)**, through LangSmith's OpenTelemetry mode ([docs.langchain.com/langsmith/trace-with-opentelemetry](https://docs.langchain.com/langsmith/trace-with-opentelemetry), section "Configure alternate OTLP endpoints"). `LANGSMITH_OTEL_ONLY=true` sends to your endpoint only, not to LangSmith. Another way is the OpenInference instrumentation `openinference-instrumentation-langchain` ([README](https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-langchain)), set up like the OpenAI Agents one above. Tested with the LangSmith way, this code as it is and LangChain's `FakeListChatModel` in a prompt-and-model chain inside a one-node LangGraph graph (`langsmith` 0.16.8, `langchain` 1.5.2, `langchain-core` 1.9.1, `langgraph` 1.2.25): the run is found by a word of its prompt, with its 5 spans and their input and output as text, in 3 of 3 runs. Limits seen: the prompt-template step is stored with the kind `model_generation` (no tokens: a count of model spans is higher than the model calls, the token sums are right), the input of the model call is LangChain's serialized message list as lines of text, and the fake model has no model name (a real one sends `ls_model_name`; not checked).

Call `wait_for_all_tracers()` and then `provider.force_flush()` before a short script ends, in this order (the end of the code). LangSmith makes the spans in a thread of its own after the run (`langsmith/_internal/_background_thread.py`). Without the wait, `force_flush()` and then `shutdown()` stored 0 of 5 spans in 3 of 3 runs (2026-12-06). `from langsmith import wait_for_all_tracers` fails in `langsmith` 0.16.8: import it from `langchain_core`.

```python
# pip install "langsmith[otel]" langchain
# LANGSMITH_OTEL_ENABLED=true LANGSMITH_TRACING=true LANGSMITH_OTEL_ONLY=true python app.py
from opentelemetry import trace
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from langchain_core.tracers.langchain import wait_for_all_tracers

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter(endpoint="http://127.0.0.1:4318/v1/traces")))
trace.set_tracer_provider(provider)
# ... then run your chains and graphs as usual

# Before a short script ends: LangSmith makes the spans first, then the provider sends them.
wait_for_all_tracers()
provider.force_flush()
```

LangChain's `metadata` (`user_id`, `session_id`, `thread_id`) does not fill `userId` and `sessionId`: it stays in the attributes `langsmith.metadata.*`. For the ids, run the graph or chain inside a span of your own. The LangSmith spans become its children, in one trace. Tested on 2026-12-07 with `langsmith` 0.16.9 and `langgraph` 1.2.25, also with a chain alone.

```python
tracer = trace.get_tracer("app")
with tracer.start_as_current_span("chat-run", attributes={"user.id": "user-7", "session.id": "chat-42"}):
    graph.invoke(...)
```

**LlamaIndex (Python)**, through the OpenInference instrumentation ([its README](https://github.com/Arize-ai/openinference/tree/main/python/instrumentation/openinference-instrumentation-llama-index)). It writes OpenInference attributes (`openinference.span.kind`, `input.value`, `output.value`, `llm.model_name`). Tested with this code as it is and LlamaIndex's `MockLLM` and `MockEmbedding` (`llama-index-core` 0.14.26, `openinference-instrumentation-llama-index` 4.7.12, `opentelemetry-sdk` 1.46.1): a query engine over one document and a chat are each found by a word of their prompt, with the prompt and the answer of each model call as text, in 3 of 3 runs. Limit seen (2026-12-07): `predict` and the `complete` call inside it are both stored with the kind `model_generation`, and only one has the tokens, so a count of model spans is higher than the model calls; the token sums are right. Call `provider.shutdown()` before a short script ends. LlamaIndex's own package works too (below).

```python
# pip install openinference-instrumentation-llama-index opentelemetry-sdk opentelemetry-exporter-otlp
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from openinference.instrumentation.llama_index import LlamaIndexInstrumentor

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter("http://127.0.0.1:4318/v1/traces")))
LlamaIndexInstrumentor().instrument(tracer_provider=provider)
# ... then run your queries, chats and agents as usual
```

The ids of the trace: run the calls inside OpenInference's `using_session` and `using_user`.

```python
from openinference.instrumentation import using_session, using_user

with using_session("chat-42"), using_user("user-7"):   # the trace's sessionId and userId
    ...  # your queries, chats and agents, as usual
provider.shutdown()
```

The other way is LlamaIndex's own package `llama-index-observability-otel` ([PyPI](https://pypi.org/project/llama-index-observability-otel/)). It keeps the text in span events (`LLMChatStartEvent`, `QueryEndEvent`, ...), which mapping 3 reads (section "Mapping"). Tested with this code as it is, the same mock model and the same run (`llama-index-observability-otel` 0.8.0, `llama-index-core` 0.14.26): the query and the chat are each found by a word of their prompt, in 3 of 3 runs, with no flush call (the package's provider sends its last spans when Python exits). Its spans have no attributes, so each one has the kind `internal`, no model name and no token counts: for those, use OpenInference. With mapping 2, the same spans were stored but no word was found.

```python
# pip install llama-index-core llama-index-observability-otel opentelemetry-exporter-otlp
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
from llama_index.observability.otel import LlamaIndexOpenTelemetry
from llama_index.core.instrumentation.dispatcher import instrument_tags

LlamaIndexOpenTelemetry(
    service_name_or_resource="my-app",
    span_exporter=OTLPSpanExporter("http://127.0.0.1:4318/v1/traces"),
).start_registering()
with instrument_tags({"user.id": "user-7", "session.id": "chat-42"}):   # the trace's userId and sessionId
    ...  # your queries, chats and agents, as usual
```

Both ways for the ids were tested on 2026-12-07 (`llama-index-core` 0.14.26). Only the calls inside the `with` block get the ids. With `instrument_tags`, keep the keys with a dot: `user_id` is sent as `llamaindex.user_id`, which Magpie does not read.

**Mastra** uses its [OpenTelemetry exporter](https://mastra.ai/integrations/observability/opentelemetry) with a custom endpoint. Tested with `@mastra/core` 1.89.0, `@mastra/observability` 1.25.1, `@mastra/otel-exporter` 1.6.5 and the AI SDK's `MockLanguageModelV4` (`ai` 7.1.5). The agent answered directly, called a tool and ran in a workflow step. No live model was tested.

```ts
// npm install @mastra/observability @mastra/otel-exporter @opentelemetry/exporter-trace-otlp-proto
import { Mastra } from '@mastra/core'
import { Observability } from '@mastra/observability'
import { OtelExporter } from '@mastra/otel-exporter'

const exporter = new OtelExporter({
  provider: {
    custom: { endpoint: 'http://127.0.0.1:4318/v1/traces', protocol: 'http/protobuf' },
  },
  signals: { logs: false },
  metadataMapping: { userId: 'user.id' },
})

export const mastra = new Mastra({
  // ... your agents and workflows
  observability: new Observability({
    configs: { default: { serviceName: 'my-agent', exporters: [exporter] } },
  }),
})
```

Before a short script ends, call `await mastra.observability.flush()`. Without it, all 3 runs ended before any spans arrived.

Set `tracingOptions: { metadata: { userId: 'user-7', threadId: 'chat-42' } }` in the options of `agent.generate` or `run.start`. The exporter maps `threadId` to `gen_ai.conversation.id`, which Magpie reads as `sessionId`. Without `metadataMapping`, `userId` stays empty.

To keep the agent in the workflow trace, call `mastra.getAgent` on the step's own `mastra`.

Mastra adds a parent span of kind `model_generation` around the calls. Only the `chat` spans have the model and tokens.

A word of the prompt or answer found each run in 3 of 3 tries. The tool span kept every key in the arguments and result. A failed tool showed its error. The token sums counted each call once. The mock sent no cost. Magpie computed it with `--prices`.

**Claude Code and the Claude Agent SDK**, through Claude Code's own traces, a beta ([code.claude.com/docs/en/monitoring-usage](https://code.claude.com/docs/en/monitoring-usage), "Traces (beta)"; for the SDK: [code.claude.com/docs/en/agent-sdk/observability](https://code.claude.com/docs/en/agent-sdk/observability)). The Agent SDK runs the Claude Code CLI, and the CLI reads these variables from the environment of your app. You can also give them in the SDK's `env` option: in Python, `ClaudeAgentOptions(env={...})` adds them to the environment; in TypeScript, `env` replaces it, so add `...process.env`. Magpie reads the text of these spans with mapping 3 (the table of agent frameworks in "Mapping"). The mapping was checked with a capture of the Claude Agent SDK 0.2.190 (its CLI 2.1.337). This setup was tested on 2026-12-07 with `@anthropic-ai/claude-agent-sdk` 0.3.337 and `claude-agent-sdk` (Python) 0.2.190, with Claude Code 2.1.337 (2 real `query()` runs and mock runs).

```sh
export CLAUDE_CODE_ENABLE_TELEMETRY=1
export CLAUDE_CODE_ENHANCED_TELEMETRY_BETA=1   # the traces
export OTEL_TRACES_EXPORTER=otlp
export OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
export OTEL_LOG_USER_PROMPTS=1   # the prompt text
export OTEL_LOG_TOOL_DETAILS=1   # the command of a Bash tool
export OTEL_LOG_TOOL_CONTENT=1   # the output of a tool
```

Without `OTEL_LOG_USER_PROMPTS=1`, Claude Code sends the prompt as `<REDACTED>`: the span is stored, but a search does not find the prompt. Do not set `OTEL_METRICS_EXPORTER` or `OTEL_LOGS_EXPORTER` to `otlp`: Magpie does not store metrics and logs. The input and the answer of each model call come only with `ENABLE_BETA_TRACING_DETAILED=1` and `BETA_TRACING_ENDPOINT=http://127.0.0.1:4318` (the base address); Claude Code's docs say to use it for debugging only.

- `userId` is the `user.id` that Claude Code puts on every span: an id of the Claude Code install, not your user. For your own user id, set `OTEL_RESOURCE_ATTRIBUTES=enduser.id=alice` and find the runs with `{"root": {"attributes": {"enduser.id": "alice"}}}`.
- With `BETA_TRACING_ENDPOINT`, Claude Code also sends its logs. The server answers with a partial success and does not store them.
- Not read: Claude Code's time to first token, `ttft_ms`. It stays in the attributes, and `timeToFirstTokenMs` is empty.

OTLP behavior:
- Bodies: protobuf (`application/x-protobuf`) and JSON (`application/json`), plain or gzip. gRPC accepts gzip.
- The response has the content type of the request. A span that cannot be stored is refused alone: the response is `200` with `partialSuccess` (`rejectedSpans`, `errorMessage`), and the other spans are stored. That is a span with bad ids (not 16 or 8 bytes, all zero; in JSON also an id that is not hex), no start time, an end before its start, and in OTLP/JSON any value that is wrong for its field (a time that is no whole number from 0 to 2^64-1, an `intValue` that is no 64-bit integer, a `bytesValue` that is not base64, an item of `attributes` that is not an object, ...; D-ur-2, D-ur-3). The message names the span by its number in the request and the field by its path (`span 7: attributes[1].value.intValue is not a whole number of 64 bits ...`), never the value. A wrong value of a resource or a scope refuses the spans of that resource or scope. The whole request is refused (`400`) only when it is not JSON, or when its frame is not OTLP (`resourceSpans`, `scopeSpans` or `spans` that is not a list of objects).
- OTLP/JSON reads values as the proto3 JSON mapping writes them (D-ur-3): `"doubleValue": "NaN"`, `"Infinity"` and `"-Infinity"` are those doubles (the Go Collector writes them so; stored as the text `"NaN"`, as over protobuf), a number may come as a text, `kind` and `status.code` may be the names of their values (`"SPAN_KIND_CLIENT"`), and `null` is the default of any field.
- A text cut inside an emoji: JSON writers (`JSON.stringify`, Python's `json.dumps`) write the half of the UTF-16 surrogate pair that is left as an escape (`"...\ud83d"`). Each such half is stored as U+FFFD, what the protobuf exporters send for the same text, and the response is `200` with `partialSuccess`, `rejectedSpans` `0` and the count in `errorMessage` (the OTLP spec allows a warning so). The same holds for every JSON the server reads (the query API, `import`) and for the Node and Python packages (D-ur-1).
- The depth rule. A span has at most 64 levels, a filter at most 32. In `attributes` and `events` of a span, a list or an object is one level, and what is in it is one level deeper. In a filter, of a query or of a delete, each `and`, `or`, `not` and each span condition of a trace filter (`root`, `anySpan`) is one level deeper than the filter it is in, and a list or an object in a value of `attributes` counts on from there. A deeper span or filter is refused. The server answers `400` with the reason, for a query (`/v1/search`, `/v1/count`, `/v1/traces/find`, `/v1/aggregate`, `/v1/scores/aggregate`, `/v1/export`) and for a delete (`/v1/traces/delete`). A JSON text of 128 levels or more (a `not` is one of them, an `and` or an `or` is two) is a `400` too, with the reason of the reader (`recursion limit exceeded`); 127 levels pass. An OTLP body cannot bring a span that deep: its own readers stop a deeper value first (protobuf at 100 levels of its own, where a list in a list is two; JSON takes at most 127, where it is three), also with `400`; over gRPC the answer is `INTERNAL`, from the gRPC library, before the server sees the body.
- A body that cannot be decoded: `400` with a `google.rpc.Status` body. Do not retry. Unknown content type or encoding: `415`.
- The store cannot write: `503`, gRPC `UNAVAILABLE`. OTLP clients retry these. On a disk that is nearly full the text starts with `io: DISK_FULL:`; the export passes when there is room again, with no restart (section "A full disk").
- With API keys: no key or an unknown one: `401` (gRPC `UNAUTHENTICATED`); a key without the `write` right, or an `x-magpie-tenant` that is not the key's tenant: `403` (gRPC `PERMISSION_DENIED`). OTLP clients do not retry these.
- Over HTTP, an error body (but for a `415` of an unknown content type, which is plain text) is a `google.rpc.Status`, as `{"code":3,"message":"this API key may not write"}`. Read the HTTP status, not this `code`: the `code` is 14 for `429` and `503`, 8 for `413`, and 3 for the other `4xx` codes, also `401` and `403` (`otlp_error` in `src/lib.rs`).
- Spans are written with `upsert`: a batch that arrives twice (a retry) is stored once.

## Check and set up from the terminal

Two commands, for a person or a coding agent: `doctor` checks a running server, `setup` prints how an app sends its traces. Both print short lines, or one JSON object with `--json`, on stdout. Each has its own `--help`. A wrong flag: the reason on stderr and exit code 2. They follow the guidelines of [clig.dev](https://clig.dev/): results on stdout, an exit code that is not 0 on a failure, `--json` for programs, no secret in a flag.

### `magpie-server doctor`

```sh
magpie-server doctor                                    # the server at http://127.0.0.1:4318
export MAGPIE_KEY=mgp_...                               # the printed delete command reads it too
magpie-server doctor --url https://magpie-host:4318 --ca ca.pem --json
```

```text
magpie-server doctor 0.5.0: http://127.0.0.1:4318
PASS  server   it answers, and its store does not refuse writes (GET /healthz: ok)
PASS  auth     the server takes requests with no API key
PASS  version  0.5.0, the same as this doctor (store format 15, GenAI mapping v4)
PASS  send     1 test span taken over OTLP/HTTP (protobuf): trace b564193805658d50496957d2c43bc3f0
PASS  query    the test span is found by its word, 0.6 s after it was sent
All 5 checks passed.
The test span stays in the store (trace b564193805658d50496957d2c43bc3f0, service magpie-doctor). To delete it:
  curl -sS --noproxy '*' 'http://127.0.0.1:4318/v1/traces/delete' -H 'content-type: application/json' -d '{"traceIds":["b564193805658d50496957d2c43bc3f0"]}'
```

| check | passes when |
|---|---|
| `server` | `GET /healthz` answers `ok`: the server answers, and its store does not refuse writes (a nearly full disk: `503`). A read-only server on a bucket says `ok` too; its `send` fails with `405` |
| `auth` | the server needs no API key, or it takes the key given (`GET /v1/version` without and with the key) |
| `version` | `GET /v1/version` names the same version as the doctor |
| `send` | the server takes ONE test span over OTLP/HTTP with protobuf (the default of the SDKs), and refuses none |
| `query` | `POST /v1/search` finds the test span by a new random word of its input, within `--wait` (default `10s`) |

- **It changes nothing but the test span**: one span of a new trace, service `magpie-doctor`, input `magpie-server doctor test span magpiedoctor<12 random letters>`. The output gives the request that deletes it (`POST /v1/traces/delete` with its trace id), also as a curl command.
- A failed check has a `fix` line: what to do. A check that cannot run after a failed one is `skip`: with no answer, all the others; with no read right, `version` and `query`.
- The key and the test span go only to magpie-server: when `GET /v1/version` is missing (`404`) or does not answer as magpie-server does, `send` and `query` are `skip`. A server that refuses the key (`401`, `403`) still gets the test span, so that `send` says what the key may do.
- Exit code: `0` every check passed, `1` a check failed, `2` wrong flags (or a `--ca` file that cannot be read).
- The key: the variable `MAGPIE_KEY`, or `--key-file <file>` (a file with the key, not the server's `--keys-file`). For an app key with only `write`, give a key with `read` in `MAGPIE_READ_KEY` or `--read-key-file`. There is no `--key`: a key on the command line is seen in `ps` and kept in the shell's history. The output never shows a key; the delete command names `$MAGPIE_KEY` or `$(cat '<file>')`, and its key needs the `write` right. With the key set only for the doctor (`MAGPIE_KEY=... magpie-server doctor`), the delete command answers `{"error":"Authorization must be: Bearer <key>"}`, and curl still ends with exit code 0: `export` the key.
- `--tenant <id>` sends `x-magpie-tenant` (a server with `--tenants-dir --auth trusted-header`). With API keys, leave it out: the tenant comes from the key, and another tenant is refused (`403`). `--ca <pem>`: for TLS with a private CA; then only that CA is trusted, as with `OTEL_EXPORTER_OTLP_CERTIFICATE`. Without it, the system's roots: an `https://` URL needs the system's CA certificates (Debian, Ubuntu: the package `ca-certificates`), since 0.2.0 an `http://` URL needs none, and with none and no `--ca`, `server` fails an `https://` URL and says what to install.
- `--url` takes a value of `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` too (`/v1/traces` is taken off). It does not read that variable by itself: pass it, `--url "$OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"`. The doctor speaks OTLP/HTTP only: give the HTTP port (`4318`), not the gRPC port.
- Proxies: a server on this machine (`localhost`, `127.0.0.0/8`, `::1`) gets the requests with no proxy. For another host the doctor uses `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY`; when one is set and there is no answer, the `fix` line names it (never its value).
- `--json` prints `{"ok", "url", "doctorVersion", "server", "checks", "testSpan"}`: `server` is the answer of `GET /v1/version` (or `null`), `checks` is always the five checks above in that order, each `{"name", "status", "message", "fix"}` with `status` `pass`, `fail` or `skip` and `fix` `null` unless it failed, and `testSpan` is `{"traceId", "spanId", "word", "service", "delete": {"method", "path", "body", "curl"}}` once the server took the span, else `null`.
- Tested in `tests/doctor.rs` with the real binary: a server with no keys (the span is the only change, and the delete of the report deletes it), API keys (no key, a wrong key, a key with `write` only, the right key, a key from a file), tenants, TLS with and without `--ca`, a system with no CA certificates (`http://`, and on Linux `https://` and `--ca`), a server that is down, and fake servers (another version; one that never finds the span; another program). Not tested: a read-only server on a bucket (`send` fails with `405` and says so) and a full disk (`server` and `send` fail with the server's reason).

### `magpie-server setup`

```sh
magpie-server setup --dir ./my-app                      # the folder of the app (default: the current folder)
magpie-server setup --dir ./my-app --url https://magpie-host:4318 --auth keys --json
```

It reads four files of the folder (not its sub-folders) and finds the language and the agent framework by the packages the project names:

| file | framework, by its package |
|---|---|
| `package.json` (`dependencies`, `devDependencies`, `peerDependencies`, `optionalDependencies`) | Vercel AI SDK: `ai`. Mastra: `@mastra/...`. With neither: the OpenAI SDK `openai`, the Anthropic SDK `@anthropic-ai/sdk` |
| `pyproject.toml`, `requirements.txt` | OpenAI Agents SDK: `openai-agents`. LangChain and LangGraph: `langchain`, `langgraph`, `langsmith`, `langchain-...`, `langgraph-...`. LlamaIndex: `llama-index`, `llama-index-...`. With none of them: the OpenAI SDK `openai`, the Anthropic SDK `anthropic` |
| `Cargo.toml` | none (the plain setup) |

For each framework it finds, `setup` prints the install line, environment variables, first code block, test status and link to the project's docs.

A project with none of them (or no project file) gets the plain OpenTelemetry variables of [`docs/guide/opentelemetry.md`](../../../docs/guide/opentelemetry.md), with a pointer to the tested code of its language. It never writes a file and never connects to anything; exit code `0`, or `2` for wrong flags or a `--dir` that is not a folder.

- `--url` goes into the variables and the code. `--auth keys` (the server has API keys) adds `OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20mgp_..."`; an `https://` address adds `OTEL_EXPORTER_OTLP_CERTIFICATE=ca.pem`.
- The end of the output is the doctor command that checks the server.
- `--json` prints `{"dir", "url", "files": [{"file", "language", "problem"}], "frameworks": [{"framework", "package", "versionSpec", "file"}], "setups": [{"id", "title", "language", "tested", "testedNote", "install", "env": [{"name", "value"}], "code", "codeLanguage", "notes", "source", "docs"}], "notes", "check"}`. `id` is `openai-agents`, `vercel-ai-sdk`, `langchain`, `llamaindex`, `mastra`, `opentelemetry` (the plain setup), or since 0.2.0 `openai-python`, `anthropic-python`, `openai-js`, `anthropic-js` (an app that calls the SDK itself: the OpenInference setups of `docs-site/agent-setup.mdx`, run by `e2e/sdk/run.mjs`; with an agent framework of the same language only the framework's setup, and a note).
- The setups are copied from this README, word for word, and `src/setup.rs` `every_setup_is_in_the_docs` fails when the two differ. To change a setup: run the new one against Magpie, change it here, then in `src/setup.rs`.
- Tested in `tests/setup.rs`: a folder for each framework, a plain Python, Rust, empty and broken project, `--url` and `--auth keys`; the folder is checked to be the same, byte for byte, after each run.

## Import old traces

`magpie-server import` loads traces from files into a store (ANU-32, `src/import.rs`). It is for a company that moves to Magpie and wants its old traces too.

```sh
magpie-server import --dir traces --format otlp old-traces.json
```

Give as many files as you have. The three formats:

| files | command |
|---|---|
| OTLP/JSON of the OpenTelemetry Collector's `file` exporter | `magpie-server import --dir traces --format otlp old-traces.json` |
| LangSmith runs, one run per line, here as gzip | `magpie-server import --dir traces --format langsmith runs.jsonl.gz` |
| Magpie's own export: span lines and score lines, in one file or in many, in any order (section "Backup") | `magpie-server import --dir traces --format magpie spans.ndjson scores.ndjson` |

Into the store of one tenant: `--tenants-dir tenants --tenant acme` in the place of `--dir traces`. From a pipe: `-` as the file.

| flag | default | meaning |
|---|---|---|
| `--dir`, or `--tenants-dir` with `--tenant` | (required) | The store. Made if it does not exist. With tenants: the store `<tenants-dir>/<tenant>`. |
| `--format` | (required) | `magpie`, `otlp` or `langsmith`: see "Formats" below. |
| files | (at least one) | Read in the order given. `-` is the standard input. A name that ends in `.gz` is read as gzip. |
| `--memory-mb` | a quarter of the memory of the machine or of its container, 1024 to 2048 | The memory limit of the import, at least 64. See "Memory". |
| `--temp-dir` | next to the store | Where the temporary folder `<store name>.import-tmp` goes. |
| `--strict` | off | Stop at the first bad line. |
| `--durability` | `none` | As for the server. `none` is right for an import: after a crash, run it again. |
| `--prices` | the built-in table | The price table of the server (`--prices` there); since 0.2.0: over the table in the box. A span that comes with tokens and no cost gets the cost that live ingest gives it, with `costComputed`; a span that comes with a cost keeps it. |
| `--no-builtin-prices` | (off) |  As the server's flag: only the `--prices` file. |
| `--mask` | (none) | The mask policy of the server (`--mask` there). Old traces are then masked as live ingest masks them, before they are stored. See "Masking". |
| `--pieces` | `on` | As the server's `--pieces`: keep a repeated piece of a long text once (a pointer). `off`: every new text whole. A store opens with either value. Up to 0.3.0 the default was off. A file named `on` or `off` right after `--pieces`: write `--pieces=on ./off`. |
| `--store-block-kb` | `1024` | As the server's flag: the size of the blocks of the stored spans. |

**The server must not run on the same store.** A store has one writer, and the import is a writer: with a server on the store, the import ends with an error and writes nothing. Stop the server, import, start it again. Or import into a new store, and point the server at it after.

**Time order.** A store is fast when each of its files holds one stretch of time: lists stop early, a time filter skips files, and old data goes as whole files (FINDINGS F28, F29). So the import writes the spans in the order of their start times, whatever the order in the files. It reads every line once and sorts the spans in pieces that fit the memory limit, each piece in a temporary file; then it merges the pieces and writes them to the store. Inside one minute the spans of one trace follow each other, so a short trace is written whole. A trace that is longer than a minute comes in pieces, as in live traffic, and is one trace with the right totals at the end.

**Safe to run again.** Every span is written with `upsert`: it replaces the stored span with the same trace id and span id. A score replaces the one with the same target, name, source, author and eval id. So:
- An import that stopped (a crash, Ctrl-C, a full disk) is run again with the same command. Nothing is stored twice. It starts from the first line again: there is no resume.
- A file with spans that the store already has (from live traffic, or from an earlier import) replaces them.
- The same span twice in the input: the copy with the later start time stays; of copies with one start time, the later one in the input.

**Bad lines.** A line that is not JSON, is of another format, or holds a span the store refuses (no ids, no start time, an end before the start, `attributes` or `events` nested deeper than 64 levels) is skipped. A store that was made by a build from before the depth rule can hold spans with `attributes` or `events` of 65 to 126 levels: such a store opens, answers and exports as before (and as before, a store with no pieces that has a span of 124 to 126 levels in its write log does not open after a crash: its log record is deeper than the reader of JSON goes), but an import of its export skips those lines (they are counted and named, as every skipped line). No such store is known: nothing is published. The import goes on, counts it, and names the first 10 with file, line number and reason in its summary. In an OTLP line a refused span is skipped alone, as in live ingest. With `--strict` the first bad line ends the import. Bad lines are found while the files are read, before the store is written to; only a score that the store refuses is found later, when it is written.

**Output.** Progress goes to stderr, one line per second: lines, bytes and spans read (pass 1), then spans written and the time up to which every span is written (pass 2). Since 0.2.0 the last line there says the result in words (D592): `magpie-server import: imported 9 spans from 2 files in 0.03 s. The store now has 9 spans in 3 traces.` At the end one line of JSON goes to stdout, its keys in alphabetical order:

```json
{
  "bytes": 1228119427,
  "commits": 25,
  "files": 1,
  "firstProblems": [],
  "format": "magpie",
  "from": 1790899266272,
  "lines": 809982,
  "refused": 0,
  "replacedCharacters": 0,
  "runs": 10,
  "scores": 0,
  "skippedLines": 0,
  "spans": 809982,
  "spansInStore": 809982,
  "tempBytes": 1283198203,
  "to": 1793491199889,
  "tracesInStore": 90000
}
```

The numbers come from `results/import-small.json`. That run predates `replacedCharacters`. This example adds that key and leaves out `seconds`. A bad line is `{"file": "export.ndjson", "line": 17, "reason": "not JSON: ..."}` in `firstProblems`. `skippedLines`: lines that gave nothing. `refused`: spans and scores refused inside lines that were read. `replacedCharacters`: in `otlp` lines, halves of UTF-16 surrogate pairs (a text cut inside an emoji), stored as U+FFFD, as live ingest does. `from`, `to`: the earliest and the latest start time (ms) of the spans written. `runs`: temporary files. `tempBytes`: the most bytes the temporary folder held. `seconds`: how long the import took. Exit code 0: done (also with skipped lines; they are in the JSON). 1: an error, or no line could be imported (then check `--format`). 2: wrong flags. 130: stopped by SIGINT or SIGTERM.

**Memory.** `--memory-mb` is the limit of the whole import, the store that it writes too. While the files are read, half of it holds the spans. In the second pass three quarters of it (seven eighths with less than about 1.2 GB) are for the store, which takes the spans as a bulk load (ANU-131, D603, `Options::load_memory_bytes`): more memory means more threads that write, up to three quarters of the CPUs. With less than about 1 GB the store writes on one thread, with a quarter of the limit each for its index writer and its write queue. One line must fit in memory several times (an OTLP line is a whole request).

Measured on 809,982 spans, 1.13 GB of lines, on an AWS machine with 16 CPUs and 64 GB (F155, `results/anu131-groups/last/import.jsonl`). The peak is the memory of the process without the files that it reads, in MiB:

| import | time, no `--memory-mb` (2,048) | peak | time, `--memory-mb 1024` | peak |
|---|---|---|---|---|
| into an empty store | 9.6 s | 1,929 | 21.7 s | 1,114 |
| one half of the lines, into a store that has the other half (most spans join a trace that the store has) | 17.7 s | 1,886 | 20.9 s | 1,240 |
| the same file a second time (every span replaces a stored span) | 29.7 s | 2,216 | 34.6 s | 1,271 |

The limit is what the import plans with. The process took up to a quarter more of it at 1,024 MB and up to 8% more at 2,048, most when the import replaces stored spans: the allocator of the system keeps some memory that was freed, and each replaced span is a delete that the index holds until its next commit. The import before this change, with its default of 1,024: 39.6 s and 1,033 MiB, 36.3 s and 1,953, 65.7 s and 1,801. With `--memory-mb 256` (one thread writes): 38.3 s and 303 MiB, 26.0 s and 403, 50.6 s and 441.

**Disk.** The temporary folder holds every span once as JSON: about the size of the input (for `otlp` and `langsmith`: of the spans after the mapping). With more than 64 temporary files, 64 of them are first merged into one, and the folder holds that one twice for a moment. The folder is removed at the end, also after an error or Ctrl-C. After a kill it stays; the next import of the same store removes it. The import never removes a folder that holds anything but its own files.

**A store that already has data.** The import gives the right answers on any store. What changes is how well the store's files follow time. Measured on 809,982 spans, after the merges that follow a load (`results/anu131-groups/segments.jsonl`, made by `results/anu131-groups/scripts/segments.sh`): the number of span files that cover one moment, as a mean over the time range (1.00 is the best) and at most.

| store | span files | files that cover one moment: mean (most) |
|---|---|---|
| a plain load in the order of the file (traces at random times) | 3 | 3.00 (3) |
| the same spans, shuffled, imported into an empty store | 4 | 1.00 (1) |
| the newer half of the time range imported, then the older half | 5 | 1.00 (1) |
| one half of the lines imported, then the other half (the same time range) | 5 | 1.03 (2) |
| the whole file imported two times | 4 | 1.00 (1) |

- Right after the import there are 24 to 26 span files. The next writer of the store joins them in the background: the server, some seconds after its start.
- Into an empty store: every moment is in one file.
- In this test, importing the newer half first and the older half second left one file per point in time, just as in an empty store. A bulk load holds off merges until the index has 200 segments. With the default memory that is about 11 GB of text, an estimate. The largest load in F155 was 4.8 GB.
- Data of the time range that the store already has: two files cover a part of the time.
- So for a large history: **import first, into an empty store, then go live.** If the server is live already: export the live store, import the history and that export into a new store, and point the server at the new store. An import into the live store works and loses nothing; lists and time filters on the stretches with two files read both.
- The server's `--retention` holds for imported spans too: spans older than the limit are dropped when the server opens the store.

### Formats

- `magpie`: the lines of `POST /v1/export` and `POST /v1/export/scores` (FINDINGS F36): one span or one score per line, in the JSON shape of `span` and `score`. Span lines and score lines can be in one file. Every field of a span comes back as it was exported: also `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `timeToFirstTokenMs`, `inputCost`, `outputCost`, and a cost that the first store computed from its price table (`costComputed` stays `true`, and no price table is needed for the import).
- `otlp`: OTLP/JSON, one `ExportTraceServiceRequest` (`{"resourceSpans": [...]}`) per line. That is what the OpenTelemetry Collector's `file` exporter writes by default (`format: json`, no compression). The OTLP/JSON rules hold: ids as hex text (upper or lower case), 64-bit numbers as text, enums as numbers, unknown fields ignored; tested with the example file of the OpenTelemetry project (`tests/samples/otlp-trace.json`). The format of the exporter's file is taken from its README; a Collector binary was not run. Each line goes through the code of `POST /v1/traces` with a JSON body (`genai::spans`), so a span from a file is equal to the span of live ingest of the same request (the mapping below, with its usage fields). For the same computed costs give the import the server's `--prices` file. A request that is printed over many lines must be made one line first: `jq -c . trace.json`. Else every line is skipped, and the import ends with exit 1 and `nothing was imported: ... Is --format otlp right?`: the format is right, the lines are not.
- `langsmith`: LangSmith runs, one run per line, with the field names of LangSmith's "Run (span) data format" (docs.langchain.com/langsmith/run-data-format). The runs API returns them, and the bulk export writes the same fields as Parquet (make JSON lines from it first with a Parquet tool; such a file was not tested here). The mapping table is at the top of `src/import/langsmith.rs`. In short: `id`, `trace_id`, `parent_run_id` are the ids; `run_type` `llm` is `model_generation` and `tool` is `tool_call`; tokens and cost (`total_cost`, and `prompt_cost` and `completion_cost` as `inputCost` and `outputCost`) are taken from `llm` and `embedding` runs only (LangSmith puts the totals of a trace on its parent runs); `timeToFirstTokenMs` is `first_token_time` minus `start_time`; cached and reasoning tokens are not set (the run format has no field for them); the model is `extra.metadata.ls_model_name`; the session is `extra.metadata.session_id` or `thread_id` (the run's own `session_id` is the project and becomes an attribute); `feedback_stats` gives one score per key with the average as its value.

Why LangSmith and not Langfuse, Phoenix, Opik, Helicone or MLflow: it is the one export format with a sample in public docs that a test can read (`tests/samples/langsmith-run.json` is that sample). Langfuse writes JSON lines with a documented list of fields, but its docs show no line of such a file; a mapping for it needs a real export file first.

### Limits of the import

- Each span is read as JSON twice (once for its place in the order and the checks, once for the write).
- `--memory-mb` is a plan, not a wall: see the peaks in "Memory". Give a container a quarter more than the limit, and at least 200 MB more.
- No resume: an import that stopped starts again from the first line. The spans it wrote before are replaced, which takes the time and the memory of the row "the same file a second time".
- When merges run during an import, files can overlap in time. This can also happen with too little memory for a bulk load.
- Not through the server: there is no HTTP route, and the server must be stopped. Only the `magpie-server` binary has it: not the `magpiedb` crate, nor the Node and Python packages. Inside this repo it is a library call of the `magpie-server` crate, which is not published: `magpie_server::import::import(&store, inputs, &options, &mut progress)`.
- LangSmith: a score is the average of a run's feedback; the single feedback rows are another export and are not read. The sample of LangSmith's docs has empty inputs and outputs. The text of LangChain messages was checked with the runs that the SDKs of Python and JavaScript send to LangSmith (`tests/samples/langsmith-langchain.jsonl`), not with a file that LangSmith exported.
- A span with a wrong time (year 1970, year 3000) is written as it is. It makes one file of the store cover a long time.
- One span per trace id and span id: a file from a tool that uses the same span id for two spans of one trace keeps the later one. A store of `magpie-server` has only one copy of a span (it writes with `upsert`). A store that the library's `write` filled can hold two; its export has both, and the import keeps one, so the new store has fewer spans and other sums. A copy of the stopped folder keeps both.

## Backup

`magpie-server backup` copies a store into a new folder while a server runs on it and takes writes, or while none runs (ANU-114, `src/backup.rs`; the copy itself is `magpiedb::backup`, `crates/core/src/backup.rs`; D: D425 to D431 in `docs/PLAN.md`).

```sh
magpie-server backup --dir traces --to backup-1
```

The copy is a store: to restore, start a server on it (`magpie-server --dir backup-1`). For a job that runs every night, put the date in the name: `--to "backups/$(date +%F)"`. With tenants, copy all of them (into `tenants-backup/<tenant>`) or one:

```sh
magpie-server backup --tenants-dir tenants --to tenants-backup
magpie-server backup --tenants-dir tenants --tenant acme --to acme-backup
```

| flag | default | meaning |
|---|---|---|
| `--dir` | the default store (as the server with no `--dir`) | The store to copy. |
| `--tenants-dir` | | Every tenant of the folder (each folder with a valid tenant id), into `<to>/<tenant>`, each at its own last commit. A folder of a tenant with no store yet is listed in `noStore`. |
| `--tenant` | | With `--tenants-dir`: that tenant only, into `<to>` (a store). |
| `--to` | (required) | A folder that is not there, or is empty (names that start with a dot are allowed). Not inside the store folder or the tenants folder. |
| `--min-free-mb` | 5% of the volume, at least `16`, at most `1024` | When `--to` is on the volume of the store: the free space that the store keeps there. Give the `--min-free-mb` of the server (the backup cannot read it). |

- What the copy is: the last commit of the store when the backup reads it (both indexes at one write-log number), as a store of its own: it opens with `magpie-server --dir <copy>`, the library (also read-only), and takes writes. Every write that the store had committed is in it, and none after. Not copied: the write log (every record up to the commit is in the indexes), the spool, locks, and the note of an S3 writer. Masked data stays masked, and a trace deleted or purged before the commit is not in the copy.
- How: it reads both `meta.json`, opens every file they name, and copies from the open files. A merge of the server can delete those files meanwhile: on Linux and macOS an open file stays readable. It writes nothing in the store folder and never holds a lock that the server needs, so it never blocks or changes the store, also when it is killed. Linux and macOS only: on another system it refuses.
- Order of the copy (as the S3 download, D254): the file `backup-unfinished` and the folder are flushed first; then the files, both `.managed.json` and `meta.json`, a flush, the record `store.json`, and then the file `backup-unfinished` goes. Every open of a store refuses a folder with that file, and a folder with files and no `store.json`: a backup that is killed never leaves a folder that looks whole. At the end it opens the copy read-only and counts it; a copy that does not open is deleted and is an error.
- Output: one JSON object on stdout: `from`, `to`, `walSeq`, `spans`, `traces`, `files`, `bytes`, `seconds`; with `--tenants-dir`: `tenants` (one object per tenant), `failed` (`tenant`, `error`), `noStore`. Exit code 0: the copy is whole; 1: no copy (the reason on stderr; with tenants, the JSON too); 2: a wrong flag.
- Errors: a full disk is `DISK_FULL:`. Before the first byte it compares the size of the commit with the free space of the target volume; on the volume of the store it also keeps the reserve of the store free (`--min-free-mb`: give the server's value; by default 5% of the volume, at most 1 GiB), so that the copy does not make the store refuse writes. A full disk during the copy, or any other error, deletes what this backup made (and only that). A folder with `backup-unfinished`: delete it and run again.
- A server that was killed (a crash, `kill -9`) with writes that it accepted but had not committed: they are only in its write log, and only the next writer applies them. A backup with no server running then ends with exit 1 (`N accepted writes are only in the write log`) and copies nothing: start the server on the store once (it applies the log at its start), then back it up (D431). With `--tenants-dir` the server opens a tenant's store at the first request for that tenant: after the restart, send one request for that tenant (for example `POST /v1/count` as that tenant), then back it up.
- A busy server: one commit of a store is two commits on disk, and between the two there is no whole commit to copy. The backup waits for it, up to 10 minutes, and says so on stderr after 2 s and then every 30 s (`waits for a whole commit, 2 s so far: ...`); stdout stays the JSON. A server that was killed between the two leaves a store that nothing but the next writer makes whole: with no server running the backup ends at once with exit 1 (`no writer runs`), and the way out is the same: start the server on the store once, then back it up (ANU-136, D545, D546).
- Open files: the copy holds every file of the commit open at once (6 per segment of each index), so that a merge cannot take one away. The command raises its soft limit of open files to the hard limit (on macOS at most 10240); if that is still too few, it ends with exit 1 and says so (D431).
- Tenants: the folder `<to>` holds `backup-unfinished` until every tenant is copied. A tenant that fails does not stop the others: it is in `failed`, the exit code is 1, and the file stays; a server refuses that folder as `--tenants-dir`. The tenant folders that were copied are whole stores.
- Rights (D: D428): the command reads the store folder, so it runs on the machine of the store as a user who can read the folder, and needs no API key. There is no backup route in the API: a key holder cannot make files on the server's disk. With `--auth keys` nothing changes.
- S3: back up the `--dir` of the writer (a whole local store; the copy is not a writer of the bucket). The `--cache-dir` of a read-only server is not a store: refused, nothing made. The bucket is a copy too (section "S3").
- Limits: each backup copies the whole store (no incremental backup). While it copies, files that a merge removes keep their disk space until it ends. Its speed was not measured.

## Upgrade a store in place

`magpie-server upgrade` moves a store that an older release wrote (an older file format) to the format of this build, in its folder, with no export and import (ANU-118, `src/upgrade.rs`; the work itself is `magpiedb::upgrade`, `crates/core/src/store/upgrade.rs`). Release 0.2.0 reads the format of 0.1.0 (14), so it has nothing to upgrade yet: the command does its work at the first release that changes the format. It was tested with a test format (15) on stores made by the code of release 0.1.0 (`tests/upgrade.rs`). The guide for an operator: `docs-site/operations/upgrade.mdx`.

First see what it takes. This only reads, also while a server runs:

```sh
magpie-server upgrade --check --dir traces
```

Then stop the server and upgrade. The old files stay as the old copy:

```sh
magpie-server upgrade --dir traces
```

Start the server. When you are sure, remove the old copy with `--finalize`. To go back to it, use `--undo`:

```sh
magpie-server upgrade --finalize --dir traces
```

For every tenant, one after another: `--tenants-dir tenants` in the place of `--dir traces`. Or let the server upgrade at its start, with no old copy and no undo: `magpie-server --dir traces --upgrade auto`.

| flag | default | meaning |
|---|---|---|
| `--check` | | What the upgrade would do: the format numbers, the bytes, the room it needs and the room that is free, the old copy or the leftover of an earlier upgrade. No lock, no file. |
| (no flag) | | The upgrade. |
| `--finalize` | | Removes the old copy. After it there is no undo. |
| `--undo` | | Goes back to the old copy and removes the new files. Text that was deleted after the upgrade comes back too. Refused when the store took writes after the upgrade, unless `--lose-writes`. |
| `--dir` | the default store | The store. |
| `--tenants-dir` | | Every tenant of the folder, one after another. `--tenant <id>`: that one. |
| `--min-free-mb` | 5% of the volume, at least `16`, at most `1024` | The free space that the store keeps. Give the value of the server. |
| `--pieces` | `on` | Taken as the server's flag, and changes nothing here. A store that ever had pieces is written with pieces again, also with `off`, and may share other texts than before. A store that never had them gets none. |
| `--durability` | `disk` | `disk` or `os`: how the upgrade flushes what it applies from the write log. |

- Output: the first line on stderr says what happened and what to do now, in plain words (with `--tenants-dir`: one line for the folder, then one per tenant). Stdout has one JSON object. `--check`: `from`, `to`, `needed`, `kind`, `generation`, `sourceBytes`, `tailBytes`, `tailRecords`, `deletesByFilter`, `queriesChange`, `needBytes`, `freeBytes`, `enoughRoom`, `needBytesWithCopies` (on a volume that makes no hard link), `oldCopyBytes`, `oldCopySinceMs`, `leftovers`. The upgrade: `from`, `to`, `kind` (`relink`, `rebuild`, or `none` for a store that has the format already), `generation`, `spans`, `scores`, `traces`, `sourceBytes`, `tailBytes`, `tailRecords`, `deletesByFilter`, `deletesNotRun`, `walSeq`, `oldCopyBytes`. `--finalize`: `format`, `generation`, `freedBytes` (the lengths of the old files: after a `relink` the store uses the same files, so little room comes free). `--undo`: `from`, `to`, `generation`, `writesLost`, `removedBytes`. Each with `action`, `dir`, `seconds`. With `--tenants-dir`: `tenants` (one object per tenant), `failed` (`tenant`, `error`), `noStore`; `--check` adds `needUpgrade`, `oldCopiesBytes`, `needBytesWithOldCopies`. Exit code 0: done; 1: a store failed and is as it was (no JSON for one store); 2: wrong flags.
- What the upgrade does: under the writer lock of the store (a store that a server has open is refused), it asks for room before the first byte (2 times the files, 3 times the write log, the reserve), reads every live span and score and writes it into `gen-<number>/` inside the store folder, checks the counts and a sum of every line against the old files, applies the write log, and moves the record `store.json` to the new folder in one rename. Until the rename the store is the old files, untouched: a failure removes the new folder, a kill leaves it for the next command.
- The old copy: after the upgrade the old files stay in the store folder until `--finalize`. After a `relink` (from format 14) they are the files of the store under a second name and take room only as the store writes files again; after a `rebuild` they are a full copy. They hold text that was deleted or dropped since the upgrade: finalize before your retention period ends. `POST /v1/purge` removes the old copy too. The server writes one log line a day while a store has one. A store keeps one old copy at most.
- A killed upgrade leaves a folder `gen-<number>` with a copy of text of the store. `--check` names it; the next `upgrade`, `--finalize`, `--undo` or start of a server of this build removes it (a folder that cannot be removed is an error that names it). Before you go back to an older release after a killed upgrade, run `--finalize` once, or delete the folder by hand.
- The server and an older store: with no `--upgrade auto` the server does not start, changes nothing, and its message has the commands (a path that a shell would split is in quotes). With `--tenants-dir`, a tenant that needs an upgrade answers `503` with the fixed text `UPGRADE: the store of this tenant needs an upgrade: run magpie-server upgrade`, the log has one line for it, and the other tenants work.
- `--upgrade auto` with one store (`src/upgrading.rs`): both ports open at once, also with TLS. Until the store is ready every request is answered `503` with `Retry-After: 5` (gRPC `UNAVAILABLE`), in the shape of its route, with `UPGRADE: the store is being upgraded, step 2 of 5 (copying the spans and scores), 41% of it done: send the request again later`. `GET /healthz` gives the same as one plain line, and a browser gets a page that loads itself again. The log has a line at the start, one every 30 s and one at the end. Reads are refused too: the query code of this build cannot read the older format. No old copy is kept: there is no undo. What cannot begin (no room on the disk, an old copy of an earlier upgrade) stops the start before a port opens.
- A stop (SIGTERM, Ctrl-C) ends the upgrade at once and leaves the store as it was; a kill leaves the folder `gen-<number>`, which the next start removes. Each start that did not come to its end is counted in `.magpie-upgrade-starts.json` in the store folder: after 3 the upgrade does not start by itself again, so a limit on the time of a start cannot make an endless loop. The server then stays up, answers `503` (`UPGRADE: the upgrade of the store failed: see the log of the server`), and its log has the command. The same after any failed upgrade. When a person ran the command, the server sees it and goes on with its start.
- `--upgrade auto` with tenants: the upgrade starts at the first request of a tenant, one at a time in the server; the tenant answers `503` with `UPGRADE: the store of this tenant is being upgraded: send the request again later` until it is done, and `503` after a failure until the server starts again. The store that is upgraded counts as one open store of `--max-open-tenants`, but it never takes the last place.
- A delete of the write log that the upgrade did not run (only when the new format changes what a query means) is a `WARNING` line in the log, and `deletesNotRun` in the JSON of the command.
- **With `--s3`.** The folder of a writer: `--upgrade auto`, or the command on its `--dir` and then a start. No lease is held while the upgrade runs, and nothing of the bucket changes before it is done: the old read-only servers go on. Then the writer claims the bucket with the OLD store once more (a manifest with the old content), and the first manifest of the new files is the one step to the new format; it names only files that are there. The whole store goes up once more, and the lease is kept meanwhile. An older reader keeps the manifest that it shows (`refused` in `GET /v1/storage`) until the cleanup deletes its files (`--s3-gc-grace`, 30 min after the new files are there): then its queries fail, they are never wrong. A newer reader on the older store does not start: `Upgrade the writer first`. An empty `--dir` and an older store in the bucket: refused before the first byte, or with `--upgrade auto` downloaded, upgraded and then claimed. If another writer took the bucket during the upgrade, the start is refused and nothing is uploaded. The way back: `docs/S3.md`, "Go back after an upgrade".
- Rights: as `backup`, the command works on the folder, on the machine of the store, as a user who can write it. It needs no API key, and there is no route for it. As root, the files that it makes get the owner of the store (of `store.json`), so the server of that user opens them.
- Threads: with 4 CPUs or more, the command and a server with one store read, prepare and index the store on several threads; with fewer CPUs, for a store that has pieces and for tenants on one. Times, memory and disk: `docs/FINDINGS.md` F161.
- Limits: the store takes no writes and no reads during the upgrade. Tested with a test format only: no release changed the format yet. With a bucket: on MinIO, not on Amazon S3.

## Query API

A span filter searches both input and output with `text`. Use `inputText` or `outputText` to search just one field, or `errorText` for the error. Each takes the same four operators. Conditions in one span filter must all hold on that span. Delete filters refuse `inputText` and `outputText`.

All bodies are JSON. They are the magpiedb types in their JSON shape, the same as in the Node package (the types are in `index.d.ts` of the npm package `magpiedb`, here `bindings/node/index.d.ts`): field names are the Rust names in camelCase, and `null` is the same as a missing field. Unknown fields are refused, so a typo is a `400` with its place (line and column) and the names the field takes, not a filter that matches everything. `testdata/query-examples.json` has examples with their answers. An error is `{"error": "message"}` with `400` (bad request), `401` or `403` (API keys, see there), `404` or `500`. A wrong method gets `405` with no body, except for `GET /v1/traces` since 0.2.0. A path that is not a route gets `404` with no body. An empty body is `{}`. Since 0.2.0 a JSON answer, an error too, ends with a newline (D589), so the prompt of a terminal does not stand behind the answer of curl; the OTLP and MCP answers have none.

Since 0.2.0: what a person types is taken too (ANU-100, `src/input.rs`; the library takes the full shape only). A body is first read as it is; only when that fails is it read again with: `q`, a text in the search syntax of the web viewer (`refund model:gpt-x user:u1 is:error`, the same meaning as `web/viewer/src/lib/search.ts`; on `/v1/search`, `/v1/count`, `/v1/aggregate`, `/v1/export` every part holds on one span, on `/v1/traces/find` as in the viewer; added to `filter` with `and`); a time in `from` and `to` as a text (`"now"`, `"15m"`, `"1h"`, `"7d"`, `"2w"`, `"1h ago"`, `"2026-12-10"`, `"2026-12-10T09:30:00Z"`, `"2026-12-10T15:00:00+05:30"`; no offset is UTC); `"text": "refund"` for `{"words": "refund"}` (also `inputText`, `outputText` and `errorText`); and a condition of the filter at the top of the body (`{"text": "refund", "from": "1h"}`; on `/v1/traces/find` a condition of one span becomes an `anySpan`). A `400` of a body that cannot be read ends with an example body of the route. With `filter` next to a condition at the top, both must hold: `{"userId": "ana", "filter": {"userId": null}}` finds the sessions of `ana` (a `null` is a missing field), and two different users find nothing. `GET /v1/traces` answers `405` with a message that names `POST /v1/traces/find` (with or without keys). `magpie-server query '<search>'` sends `q` to a running server and prints one line per trace.

Since 0.2.0: answers add, next to the raw numbers, `startedAtIso`, `endedAtIso` (UTC, with ms) and `costUsd`, `inputCostUsd`, `outputCostUsd` (US dollars, left out when 0) in the lists (`traces`, `spans`, `sessions`, the `session` of `GET /v1/sessions/:id`) and in the spans of `GET /v1/traces/:id`, `/v1/traces/:id/spans` and `/v1/traces/:id/spans/:spanId` (there next to `cost`, `inputCost`, `outputCost`, which are dollars too). The raw fields stay as they were.

An error never quotes the request (D262): not a value, a name, a key of an attribute, a text of a filter, a header. The text of a client can be private (a prompt, an email), and an answer also goes to logs and proxies. So a `400` gives a fixed reason, the line and column (or the number of the score or span) and what was expected, and for what it cut out the first 16 hex characters of its SHA-256 and its length: `bad request body: a value of the wrong type, expected u64 at line 1 column 30 (detail sha256=3a8eebab395d1728, 61 bytes)`. A score that breaks a rule (a boolean of 2) gets the rule only, with no number. The hash can confirm a guess of the text; it cannot give the text back. A refused OTLP span is named by its number in the request (`span 0: traceId must be 16 bytes ...`), not by its name. The rule fails closed (D267): a message of the engine is shown only in a shape the server knows (`src/redact.rs`), with the value cut out (`invalid query: text has no searchable words (detail sha256=…)`); a message it does not know is `refused (a reason that is not shown)` with its hash. A number of the request is a value too (`{"attributes": 987654321012345}` came back before). The gRPC port refuses an unknown `grpc-encoding` itself (`UNIMPLEMENTED`), without quoting it. The same rule holds for the problems of an `import` (its report and its stderr), also with `--mask`. The library (Node, Python, Rust) keeps the full messages: there the caller has the data.

The routes that write (`POST /v1/scores`, `POST /v1/traces/delete`, `POST /v1/purge`) need `Content-Type: application/json`, also with an empty body: else `415`. With curl: `-H 'content-type: application/json'` (`-d` alone sends a form type). A request from a page of another site is refused (`403`, `CROSS_SITE`; D260): every request but `GET`, `HEAD` and `OPTIONS` must have `Sec-Fetch-Site: same-origin` (or `none`) when it has that header, else an `Origin` with the request's own host (`Host`) when it has that header. Browsers send these headers and a page cannot change them; curl, the OpenTelemetry SDKs and other programs send neither, and pass. Why: with no keys, a page of any site that a person on this machine opens could send a POST to `127.0.0.1:4318/v1/traces/delete` (seen: `200`, before this rule). With keys, the key is not sent by a browser by itself, but the rule holds the same. The rule is the one of Go's `http.CrossOriginProtection`. The gRPC port has the same rule (the host is `:authority` there), and it reads a request only with the content type `application/grpc` (also `+proto`): else HTTP `415`. A page can send `text/plain` with any bytes and no preflight; before this rule such a request wrote a span through the gRPC port (D265). A proxy that changes `Host` breaks it only for browsers that send no `Sec-Fetch-Site` (before 2023). With `--cors-origin`, a page of an origin it names passes too (section "CORS").

Since 0.2.0: `GET /v1/openapi.json` serves an OpenAPI 3.1 document of every route of the HTTP port (`crates/server/openapi.json`, the same file; D418, D419): the bodies, the answers, the errors, the right each route needs (`x-magpie-right`), the cursors and the limits. With keys it needs the `read` right, as `GET /v1/version`. Make types for a TypeScript app with `npx openapi-typescript@7.13.0 http://127.0.0.1:4318/v1/openapi.json -o magpie.d.ts` (with keys, download it first with the key, then run the tool on the file). The document describes the answers as open (a client must take a new field), the bodies as closed (an unknown field is a `400`). Tests keep it true: every route of the code is in it and the other way round (`src/openapi.rs`), every example of `testdata/query-examples.json` fits its body schema when the server takes it and does not fit when the server refuses its shape, and real answers of a test server fit their schemas with no field left out (`tests/openapi.rs`).

| request | body | response |
|---|---|---|
| `POST /v1/search` | `{filter, sort, limit, cursor, previewChars}` | `{"spans": [{traceId, spanId, startedAt}], "nextCursor": c}` |
| `POST /v1/count` | `{filter}` | `{"count": n}` |
| `POST /v1/traces/find` | `{filter: traceFilter, root: filter, anySpan: [filter], anyScore: [scoreFilter], steps: [step], sort, limit, cursor, previewChars}` | `{"count": n, "traces": [trace], "nextCursor": c}` (`count`: all matches, not only the returned ones) |
| `POST /v1/traces/stats` | `{"query": {filter, root, anySpan, anyScore}, "bars": 49}` | `{"count", "scanned", "complete", "failed", "ended", "durationP50Ms", "durationP95Ms", "inputTokens", "outputTokens", "costNanos", "bucketMs", "from", "to", "buckets": [{at, count, failed, inputTokens, outputTokens, costNanos}]}`: the numbers of the viewer's summary strip for the traces of a trace query; see below |
| `POST /v1/traces/diff` | `{a, b, maxSteps, previewChars, thresholds}` | `{"firstDifference", "counts", "a", "b", "alignment", "thresholds"}`: two runs lined up step by step, and the first step where they differ; see below |
| `POST /v1/traces/why` | `{a: group, b: group, compare, limit, maxRuns, timeLimitMs}` | `{"summary", "errors", "facts", "nothingElse", "notLookedAt", "notes", "compared", "a", "b", "sample", "lookedAt", "work"}`: what the runs of group `a` have and the runs of group `b` do not; see below |
| `POST /v1/contracts/check` | a contract: `version`, `scope`, `mode`, `predicate` | `{"verdict", "scopedTraces", "failures", "unknowns", ...}`: `PASS`, `FAIL` or `UNKNOWN` |
| `POST /v1/contracts/verify` | `{contract, knownFailures, knownSuccesses, heldOut}` | `{"verdict", "check", "caught", "missed", "falsePositives", ...}` |
| `POST /v1/aggregate` | `{filter, groupBy, thenBy, metrics, percentiles, sort, limit}` | `{"rows": [{key, key2, count, sums, percentiles}]}` |
| `GET /v1/traces/:id` | | `{"spans": [span]}`, or `404` when the trace has no spans |
| `GET /v1/traces/:id/scores` | | `{"scores": [score]}` |
| `GET /v1/traces/:id/spans?limit=n&cursor=c` | | `{"count": n, "spans": [lightSpan], "nextCursor": c}`: the spans of the trace without their text, oldest first (`count`: all spans of the trace) |
| `GET /v1/traces/:id/spans/:spanId` | | `span` (every field), or `404` when there is no such span |
| `POST /v1/export` | `{filter}` | JSON Lines (`application/x-ndjson`): one `span` per line, oldest first. Sent in chunks while it is made |
| `POST /v1/export/scores` | `{from, to}` | JSON Lines: one `score` per line, in no promised order |
| `POST /v1/scores` | `{"scores": [score]}` | `{"written": n}` |
| `POST /v1/scores/aggregate` | `{score: scoreFilter, traces: traceFilter, groupBy, thenBy, percentiles, sort, limit}` | `{"rows": [{key, key2, count, avg, percentiles, labels}]}`: sums of the scores with one name; see below |
| `GET /v1/sessions/:id/scores` | | `{"scores": [score]}`: the scores on the session itself |
| `POST /v1/sessions/find` | `{filter: {userId, from, to}, sort, limit, cursor}` | `{"count": n, "sessions": [session], "nextCursor": c}`, newest first (ties by session id) |
| `GET /v1/sessions/:id` | | `{"session": session, "traces": [trace]}` (every trace, oldest first; for a very large session, page `/v1/traces/find` with `filter.sessionId`), or `404` when no trace has this session id |
| `POST /v1/traces/delete` | one of `{"userId": id}`, `{"sessionId": id}`, `{"traceIds": [id]}`, `{"filter": traceFilter}` | `{"tracesDeleted", "spansDeleted", "scoresDeleted", "segmentsTouched", "segmentsWithDeleted"}`. Deletes whole traces for privacy; see below. None of these fields (`{}`) or two of them: `400`; since 0.2.0 the message names the four fields |
| `POST /v1/purge` | | `{"segmentsRewritten", "docsRewritten", "docsRemoved", "segmentsWithDeleted", "bytesBefore", "bytesAfter"}`. Takes the bytes of deleted data off the disk; see below |
| `GET /v1/storage` | | Where the store is and how big: `{"mode": "local", "spans": n, "traces": n, "diskBytes": n}`, or with `--s3` the uploader's or the reader's state too (section "S3"). With tenants: the request's tenant's store |
| `GET /v1/mask` | | `{"enabled", "rules": [{"name", "masked"}], "droppedAttributes"}`: what the mask policy replaced since the store opened. Counts only (section "Masking") |
| `GET /v1/version` | | `{"name": "magpie-server", "version": "0.5.0", "storeFormat": 15, "genaiMapping": 4}`: the build, as `--version` prints it. With keys it needs the `read` right. `magpie-server doctor` reads it (section "Check and set up from the terminal") |
| `GET /v1/openapi.json` | | The OpenAPI 3.1 document of the HTTP API (see above). With keys it needs the `read` right. Since 0.2.0 |
| `GET /healthz` | | `200` `ok` while the server takes writes. `503` with one line of text while it refuses them: `writes are refused: the disk is nearly full` or `writes are refused: the store cannot write` (section "A full disk"). Queries can still answer then. While a server with `--upgrade auto` upgrades its store: `503` and how far it is (section "Upgrade a store in place"). A server that is read-only by its flags says `ok`. |

- `filter` (all set fields must hold, on one span): `text`, `traceId`, `kind`, `model`, `userId`, `sessionId`, `name`, `service`, `environment`, `tag`, `hasError`, `from`, `to` (ms, `from <= startedAt < to`), `rootOnly`, `attributes`, and the tree fields `and`, `or`, `not`.
  - `and: [filter]` (every one holds), `or: [filter]` (at least one holds; an empty list matches nothing), `not: filter` (it does not hold). They hold filters of the same shape and are conditions like the other fields: `{"kind": "tool_call", "or": [{"name": "a"}, {"name": "b"}], "not": {"hasError": true}}` is a tool call named a or b that did not fail. A span with no value for a field does not have that value: `{"not": {"model": "x"}}` also matches the spans with no model. There is no query language as text: a saved view or an alert keeps this JSON.
  - `text`: `{"words": "refund policy"}` (every word, in input or output) or `{"phrase": "refund policy"}` (next to each other). In `words`, a space makes two words free of each other; characters with no space between them are found together, in their order: `e-mail` is `e` next to `mail`, `user@example.com` is that address, and a run of Thai, Korean or Chinese characters is that run. Thai, Lao, Khmer, Burmese and Korean are found as pairs of characters, so `words` and `phrase` do not find one character inside a longer run (`{"words": "반"}` does not find `반갑습니다`): use `contains`.
  - `text` inside a word: `{"contains": "fund pol"}` is the string as you type it for `LIKE '%...%'`. One piece is found anywhere in a word: `und` finds `refund`, `funding`, `REFUNDED`. With a space or a sign in it, the first piece is the end of a word, the last piece is the start of a word, the pieces between are whole words, and all are next to each other: `fund pol` finds `refund policy`. `{"prefix": "refund pol"}`: whole words, and the last one may go on (`refund` finds `refunded`). One character of Thai or Korean finds the runs that have it. It is not a byte-for-byte `LIKE`: signs and spaces are not in the index, so `a-b`, `a b` and `a,b` are the same; a word of 256 bytes or more and the `error` text are not searched, and a text of only such long words is a `400` (`text has no searchable words`). The cost follows the number of different words in the store, not the amount of text: a piece of one or two letters matches most words and is slow. A text of several pieces whose pieces match more than 16,384 different words in one segment answers 400 with a message that says so: make the first or the last piece longer. A phrase of 4,096 positions or more is refused (400): a position is a word, or a word too long to index (256 bytes or more) between two words. A phrase with 64 or more words too long to index in a row between two of its words is refused too (63 are searched). `phrase`, `contains` and `prefix` are one phrase each; in `words` each part between spaces is a phrase of its own, so `words` takes any number of words.
  - `attributes`: exact match, `{"path": value}` or `[["path", value]]`. A dot in a key is a path step, so the flat OpenTelemetry key and a nested object match the same path: `{"gen_ai.tool.name": "lookup_order"}`. Resource attributes are under `resource`: `"resource.host.name"`.
- `traceFilter` (all set fields must hold, on one trace): `traceId`, `userId`, `sessionId`, `name` (of the root span), `hasError`, `from`, `to`, `tag`, `service`, `environment`, the ranges of totals, `root`, `anySpan`, `anyScore`, and `and`, `or`, `not` (trace filters, as in `filter`).
  - Ranges of the totals of the trace: `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs`, each `{"min": a, "max": b}` (`a <= value <= b`; each end may be left out). One dollar is `{"costNanos": {"min": 1000000000}}`. The duration is the end of the latest span minus the start of the earliest; a trace with no ended span has none and is in no duration range, so `{"durationMs": {}}` is the traces that have ended a span.
  - `root: filter`: the root span of the trace (`rootSpanId`: the earliest span with no parent, or the earliest span when every span has a parent) meets the filter. `anySpan: [filter]`: for each entry, some span of the trace meets it. `anyScore: [scoreFilter]`: for each entry, some score of the trace meets it. `rootOnly` in `anySpan` asks for some span with no parent; `root` asks for the one root.
  - `root`, `anySpan` and `anyScore` next to `filter` in the request mean the same; they are for the request with no `or` and no `not`. Traces that failed or cost a dollar and have no tool call: `{"filter": {"or": [{"hasError": true}, {"costNanos": {"min": 1000000000}}], "not": {"anySpan": [{"kind": "tool_call"}]}}}`.
  - `steps: [step]` (step search, ANU-109): only next to `filter` in the request, never in a `traceFilter`. Spans of the trace meet the steps in order, in the tree, a number of times, or a step never came. A step: `span` (a `filter`, default any span), `as` (its name), the relations `after`, `before`, `childOf`, `parentOf`, `descendantOf`, `ancestorOf` (each the `as` of a step above it), `same` (`name`, `kind`, `model`, `userId`, `sessionId`, `service`, `environment`: a value, the same as in each named step's span), `count` (`{"min": a, "max": b}`: how many different spans meet the step) and `none: true` (no span meets it). A step with no relation starts at or after the last step above it that has no `count` and no `none`; two such steps never take one span. Each `trace` then has `stepSpans`: for each step the span ids of the earliest match (a `count` step: the spans it counted, by start; a `none` step: none). At most 16 steps. Over 50,000 traces to check, 200,000 spans that meet the steps, 200,000 spans whose parent a tree relation reads, or 20,000,000 units of work: `400` with the bound and how to narrow the query. Failed tool calls with no retry of the same tool: `{"steps": [{"as": "fail", "span": {"kind": "tool_call", "hasError": true}}, {"span": {"kind": "tool_call"}, "after": "fail", "same": ["name"], "none": true}]}`. The guide: `docs-site/queries/steps.mdx`.
  - Cost: `traceId`, `userId`, `sessionId`, `name`, `hasError`, `from`, `to`, `tag`, `service`, `environment`, `root` with only a `name`, and an `anySpan` entry with only `kind`, `model`, `name`, `tag`, `service` or `environment` (or `kind` with `model`, `name` or `hasError: true`, or an `or` of such entries) are one index lookup each. A range of a total and a `not` read one column of the trace summaries. Any other `anySpan` or `root` and every `anyScore` first finds the matching spans or scores, then their traces. An `anyScore` next to a condition that few traces meet (one trace, one user) reads only the scores of those. `and`, `or` and `not` cost what their parts cost.
- `scoreFilter`: `name` (required), `min`, `max`, `label`, `source`.
- `sort`: `"newest"` (default) or `"oldest"`. Ties: `spanId`, then `traceId` (spans); `traceId` (traces). `limit`: default 50, at most 10000. `limit: 0` with `/v1/traces/find` returns only the count.
- `cursor`: the `nextCursor` of the page before; `nextCursor` is `null` on the last page. A cursor is a position in the sort order (the key of the last row), not a saved result: each page is read as of its own call, and costs about as much as page 1 (no offset). A row whose sort key does not change is returned exactly once, in order, also while writes go on; a new row that sorts before the position (with `"newest"`: newer than page 1) is not returned and does not shift later pages; a new row that sorts after it comes on a later page. A trace whose start moves during the walk (an earlier span arrives) can come twice or not at all. A cursor given with another `sort`, or to another list, is an error, and so is a string that is not a cursor. A cursor of `GET /v1/traces/:id/spans` does not hold its trace id: give it only with the same trace.
- `previewChars`: every row gets `inputPreview` and `outputPreview`: the first `previewChars` characters of each span's `input` and `output` (search); of the root span's `input` and `output` (traces); a root with no input gives the input of the earliest span that has one (start, then span id), a root with no output gives the output of the span that ended last among those that have one (ties: earlier start, then smaller span id). A search row reads its stored span. A trace does not, up to 200 characters: the trace keeps the first 200 characters of both texts in its summary (so do session rows). With more than 200, the stored span of each text that is longer is read. Without it, rows have no such fields.
- `groupBy`: `"all"` (default), `{"field": "traceId" | "kind" | "model" | "userId" | "sessionId" | "name" | "tag"}`, `{"attribute": "user.plan"}`, or `{"time": {"bucketMs": 3600000}}`. `metrics` (exact sums): `"inputTokens"`, `"outputTokens"`, `"totalTokens"`, `"costNanos"`, `"durationMs"`, `"errorCount"` (failed spans). `sums` are in the order of `metrics`.
  - Time buckets start at the Unix epoch (a bucket of a day is a UTC day). Only buckets with a span are returned: a chart fills the others with zero.
  - `{"field": "tag"}`: one group per tag. A span with two tags is in both groups, so the counts and sums of the groups add up to more than the spans. A tag given twice on one span counts once. A span with no tag has the key `null`.
  - `{"attribute": path}`: one group per value at the attribute path, read as in the `attributes` filter (`user.plan` is `{"user": {"plan": ..}}` or the flat key `user.plan`). The key keeps its type: `"1"`, `1` and `true` are three groups (`1.0` is `1`). A span with a list at the path is in the group of each value. A span with no value there (no attributes, no such path, `null`, an object) has the key `null`.
  - `thenBy`: a second key, for a time series per value. `groupBy` must be a time bucket and `thenBy` a field or an attribute; anything else is an error. One row per bucket and value: `key` is the bucket, `key2` the value. Cost per model per hour: `{"groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}`. Rows come by bucket (oldest first), and inside a bucket in the order of the series.
  - `percentiles`: `[{"p": 95}, {"p": 99.9, "approx": true}, {"p": 95, "of": "costNanos"}]` (p from 0 to 100, at most 4 decimals). `of`: `"durationMs"` (default), `"costNanos"`, `"totalTokens"`, `"inputTokens"`, `"outputTokens"`. Exact: the nearest-rank rule. `approx`: a sketch, at most 1% off, small memory for any span count. Spans with no value do not count (for the duration: spans that have not ended; for the cost: spans with no cost); a group where none has a value gets `null`. The row has `percentiles` (in the order asked) only when the query asks for some.
  - `sort`: `{"by": "count" | {"sum": i} | {"percentile": i}, "order": "desc" | "asc"}` (default `"desc"`; `i` indexes the row's `sums` or `percentiles`). Ties by key; `null` values last. `limit`: keep that many rows after the sort (default: all). Top 10 users by cost: `{"groupBy": {"field": "userId"}, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 10}`.
  - `sort` and `limit` with `thenBy` are about the series, not single rows. A series is one value of `thenBy` over all buckets. The series are put in order by their count, sum or percentile over all matching spans (no `sort`: by key), the first `limit` series are kept, and every bucket of a kept series is returned. The 10 users with the highest cost in the whole time range, each with all its days: `{"groupBy": {"time": {"bucketMs": 86400000}}, "thenBy": {"field": "userId"}, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 10}`.
  - `key`: the value (`"gpt-4o"`; for an attribute also a number, `true` or `false`), the bucket start (`1764000000000`), or `null` (groupBy `"all"`, or spans with no value). Rows by key: `null`, then text, then `true` and `false`, then numbers. `key2` is in the row only with `thenBy`.
  - Cost: with no percentiles, a filter on `kind`, `model` and time only (also as a tree of `and`, `or`, `not`) reads the saved sums, one row per hour, kind and model, and the spans only for the parts of the time range that are not whole hours. The groups that the saved sums can give: `"all"`, kind, model, buckets of whole hours, and buckets of whole hours with `thenBy` kind or model. Every other query visits every matching span: another field, a tag, an attribute, a bucket that is not whole hours, any percentile. A group by attribute also reads, in each part of the store, the list of spans of every value of the path: a path with very many values is slow.
- `trace`: `traceId`, `rootSpanId`, `startedAt`, `endedAt`, `name`, `userId`, `sessionId`, `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `costNanos`; with `steps` in the request also `stepSpans`.
- `session`: `sessionId`, `userId`, `startedAt`, `endedAt`, `traceCount`, `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `costNanos`, `firstTraceId`, `lastTraceId`, `firstInput`, `lastOutput`. A trace's session is the `sessionId` of its root span, or else of its earliest span that has one. Sums are over the session's traces; `startedAt` is its first trace's start; `userId` is of its earliest trace that has one. `firstInput`: the first 200 characters of the input of the first trace (earliest start, ties by `traceId`); `lastOutput`: the same of the output of the last trace (latest start, ties by `traceId` ascending); both by the rule of `previewChars` for traces. Session `filter`: `userId`, `from`, `to` (ms, `from <= session start < to`). `limit: 0` returns only the count.
- `POST /v1/traces/stats` (D-ui-4; the viewer's summary strip): `query` has the conditions of `/v1/traces/find` (its `limit`, `cursor`, `sort` and `previewChars` are not used). The numbers are of the newest `scanned` matching traces, at most 100,000; `complete` is `true` when every match was read, and only then `count` is the number of matching traces (else `null`: counting the rest would be the work the cap avoids, D-ui-9). The numbers: `failed` (traces with a failed span), `ended` (traces with an end), `durationP50Ms` and `durationP95Ms` (end minus start of the trace, nearest rank over the ended traces; `null` when none ended), and the sums `inputTokens`, `outputTokens`, `costNanos`. `buckets`: trace starts per bucket of `bucketMs` (the smallest of 1 s, 5 s, 15 s, 30 s, 1, 2, 5, 10, 15, 30 min, 1, 2, 3, 6, 12 h, 1, 2, 7, 14, 30, 90 days, or whole years, whose buckets, aligned to the Unix epoch, are at most `bars`, 2 to 200, default 48), every bucket from the one of `from` to the one of `to - 1` with the empty ones, oldest first; each has `count`, `failed` and the sums `inputTokens`, `outputTokens` and `costNanos` of its traces. A read trace is in exactly one bucket, so the buckets add up to `scanned`, `failed`, the tokens and the cost (only with a `from` and no `to` can a trace start after now, in no bucket). The window: the query's `filter.from` and `filter.to`; with a `from` and no `to`, `to` is now (the server's clock); with neither, the oldest to the newest read trace. It reads the traces newest first, in time windows that double from one minute back from the newest trace of the store (or from the query's `to` when that is earlier), and in each window it gives every span condition the window's start as its lowest start (no answer changes): the engine's joins and counts cover only the windows read. For a query with a condition on spans or scores (and no steps), the first windows are read as one: up to the first that holds 100,000 traces, whatever they match, or the whole time when none does. With more matches than the cap, that is the time from the newest trace back to at most twice the time that holds the newest 100,000 matches, whatever the server's clock; older matches cost nothing (D-ui-9).
- `POST /v1/traces/diff` (ANU-110, D482 to D488): "it worked yesterday, it fails today, why?" in one call. `a` and `b` are two trace ids (the run that worked, the run that failed). Compare runs that the same version of the server stored: another version can write the same text in another way (F171). The answer: `a` and `b`, each run with its totals (`spanCount`, `stepCount`, `truncated`, `durationMs`, `errors`, `inputTokens`, `outputTokens`, `cost`) and its `steps` in tree order (a parent before its children, siblings by start, then by end, kind, name and tool); `alignment`, every step of both runs once: a pair (`a` and `b`: indexes into the two `steps`), or a step only in A or only in B (`change`: `same`, `changed`, `onlyA`, `onlyB`; `differs`: what differs; `sameExceptIds`: texts that differ only in ids and times; `durationRatio`, `tokenRatio`, `costRatio`: B over A); `counts` of each kind of row; `firstDifference` (`row`, `a`, `b`, `change`, `differs`, `at`: `start` or `end`, `summary`: the reason in words), `null` when the runs do the same steps; `sameInput`; and the `thresholds` used. A step has `index`, `spanId`, `parentSpanId`, `depth`, `name`, `kind`, `tool` (the attribute `gen_ai.tool.name`), `model`, `startedAt`, `offsetMs` (from the run's first start), `endedAt`, `durationMs`, `hasError`, `errorPreview`, the tokens, `cost`, and the first `previewChars` characters of its input and output (`inputPreview`, `inputChars`: the length of the whole text, `inputCut`: the preview is shorter; `outputPreview`, `outputChars`, `outputCut`; `errorPreview`, `errorCut`). The rules are at the top of `crates/core/src/diff.rs` and on the docs page `docs-site/queries/diff.mdx`:
  - Steps are lined up level by level, as a diff tool lines up lines: the top steps of both runs, then the children of each pair. First the most pairs with the same kind, name and tool; of those, the pairs most alike (failed or not, input, output, model). Between two such pairs, steps of the same kind are paired too, so another tool at step 3 is one changed pair. When each run has one top step, the two are a pair. A step with no pair, and every step inside it, is only in A or only in B.
  - Siblings that ran in parallel can start in another order in each run (times are whole milliseconds, span ids are random), so their order does not decide their pairs: first the same call (one kind, name, tool and input, ids and times aside; not empty) is found wherever it is among its siblings, when both runs made it the same number of times (else the passes above pair those calls in order: in a loop of one call with one call changed, the changed call is one changed pair), the exact input and the same result first. In the passes above such a step is equal only to its partner, so it keeps the order around it (a step before it in A is not paired with a step after it in B); a pair of the same call that crossed another pair is kept, also when one run made it more often (two calls in parallel in another order in B, and B made one of them again later: the later call is the step only in B). Last, a step left only in A and one left only in B with one kind, name and tool (else one kind) are a pair when no other pair ran between them (steps that started in one millisecond have no order). Another tool, another input, a failure or a step of one run only still shows. The order of two such steps is not compared (D487).
  - A name is compared without its model and tool names (`chat gpt-4o` and `chat gpt-5` have one name; their `model` differs). Texts (input, output, error) are compared whole, by a 64-bit hash, and again with ids and times taken out (a UUID, an ISO date or time, a run of 10 or more digits, a run of 16 or more letters and digits with a digit in it): texts that differ only there are in `sameExceptIds`, not a difference. Such a pair can still hide the cause: a changed date, a long number (`balance_cents` 1000000000 and 9999999999) or another hash of 16 characters or more is taken out too. When no other cause shows, look at the pairs with `sameExceptIds`.
  - Time, tokens (input plus output) and cost differ when the larger is at least the ratio times the smaller AND larger by at least the floor. `thresholds` (each left out or `null`: its default): `durationRatio` 2, `durationMs` 250, `tokenRatio` 2, `tokens` 100, `costRatio` 2, `cost` 0.001 (dollars). A ratio below 1 or a negative cost is a `400`.
  - `firstDifference` reads the rows in order. What a step starts with (kind, name, tool, model, input; a step of one run only) counts at its row (`at: "start"`); its result (output, error, time, tokens, cost) counts after the rows of its children (`at: "end"`), because a parent's output is made from its children's. So when a tool fails and the agent then answers otherwise, the tool is the first difference, not the agent's answer. `sameInput` says whether the first input of each run (of the first step in tree order that has one) is the same, ids and times aside. When it is not, the runs answered other requests and their texts differ anyway: `firstDifference` then looks first at what the runs did (a step of one run only, another kind, name, tool or model, a failure of one run only), then at time, tokens and cost, and at texts last.
  - Bounds: `maxSteps` (default 500, 1 to 2,000) spans of each run, the first by start; `previewChars` (default 200, at most 1,000); about 256 MiB of text per run (input, output and error; the bound is looked at before each span, so the last span read can pass it). Past a bound the run has `truncated: true`, and later steps are in neither `steps` nor `alignment`. When a run is cut, a step only in the other run at the end of a list of siblings is not the first difference (the cut run can have it after its cut; it stays in `alignment` and `counts`), and the `summary` of the first difference ends with the cut: `A and B were cut: 30 of 43 spans read in A, 30 of 43 in B; a step after the cut is not compared` (D488). A span written twice (copies) is one step: the copy that `/spans/:spanId` gives. The work is one list of the trace's spans and one read of each span; the alignment needs at most 4 bytes per pair of steps of two lists (16 MB at 2,000 and 2,000). Time not measured.
  - A trace with no span: `404`, `{"error": "invalid query: diff: trace b not found: no span has its trace id"}` (`a` or `b`). A wrong body: `400`, with the reason and no value of the request. It needs the `read` right.
  - `scripts/diff-example.py [path of magpie-server]` starts the server on a new folder, sends two made-up runs over OTLP/JSON (in the second the tool `lookup_order` fails after 7.3 s), checks the `404`, the `400` and the MCP tool, and prints the answer: the example of `docs-site/queries/diff.mdx`.
- `POST /v1/traces/why` (ANU-135): "why do these runs fail?" asked of two groups of runs. The answer is a short list of plain facts that the runs of `a` have more often than the runs of `b`. No model is called. It shows what goes together, not what led to what. It needs the `read` right.
  - A group: the conditions of `POST /v1/traces/find` (`filter`, `root`, `anySpan`, `anyScore`, `steps`) with its short forms (`{"hasError": true, "from": "24h"}`, `q`), or `traceIds` (at most 100,000). All that are set must hold; a group with no condition is a `400`. `b` left out: every other run of the same time range (the one that `a` asks for, also where no run of `a` is; with none, every other run), and when at least 80% of the runs of `a` failed, only those that did not. Only then: with an `a` that is not about failures, each error word would be a fact that the question made itself. A run in both groups counts in `a` only.
  - A fact is one thing that a run has, or two of them in the same run (`together`): a word, or a phrase of two or three words next to each other, in an input, an output, the result of one tool (`toolResult`), an error or an attribute longer than 100 characters; the value of a field, a tag or an attribute (`value`); a step that starts before another step (`order`: the first start of one name before the last start of the other, not at the same ms); a step that ran 2, 3, 4, 6, ... times or more (`repeat`); more tokens or time than a bound (`more`). The words are those of the search: a fact's words, sent as a `phrase`, find its runs. A run counts once. `examples` has two runs with the step that has it.
  - What passes as a fact: it must hold against chance with every question that was asked (an exact test for each, and a bar that gets higher with their number), so with groups made at random at most 5 of 100 answers show any fact. It must also hold among runs of about the same length, of one user, of one day and of one name, as far as both groups have such runs; what falls away there is counted in `notes`.
  - The same runs, one fact: things in the same runs (nine of ten) come as one fact with the start of the longest text (`longer`, `words`) and up to three other things (`sameRuns`). What every run of `a` has because `a` asks for it (its tag, its service) is not a fact. A fact in some of the runs of another fact has `inside`, the index of that fact: a defect that only the new release has is shown inside the release.
  - `compare`: `auto` (the default) splits the answer when at least 80% of the runs of `a` and at most 20% of `b` failed. Then `errors` says how they fail (the words of the errors, the first step that failed; at most 3) and `facts` only what came before: each failed run of `a` counts until the start of its first failed step (of the failed steps the one that ended first), with that step's input and with no output of a later or a failed step. The runs of `b` stay whole, so the cut can hide a fact and never make one. `whole`: whole runs. `beforeFailure`: the split, whatever the shares.
  - `by: "user"` on a part with the field `input`: a user wrote these words. Only where that is sure: the words are in the plain input of the first step of the run (no parent, not a tool, not a model call, no lines of other roles), or in a message with the role `user` of an input that is stored as JSON messages. The counts are of exactly that. Without `by`, an input has the words, and nobody can say who wrote them.
  - The sentences (`summary`, `sample`, `notes`, `notLookedAt`) call the groups by what they are: `failed runs` and `good runs` when all runs of one group failed and none of the other, else by the one condition of the group (`runs with the tag "v2"`), else the first and the second group. `a.name` and `b.name` hold these names.
  - `nothingElse` is `true` only when everything was read and compared, and no other thing of these kinds passes. Else `notLookedAt` says in words what was cut or left out: a sample, a limit, pairs that were not tried, weaker facts that are not shown.
  - Bounds: `maxRuns` (default 2,000, 10 to 10,000) runs of each group: of a bigger group a fixed random sample, the same for the same runs, and `sample` says so. The shown facts are then counted again on every run of both groups with the index (`allRuns: true`), where the index has them (words, phrases, values of a field; not orders, repeats, totals and attributes) and says the same as the reader on every run of the sample. `timeLimitMs` (default 10,000, 100 to 60,000; from the moment the question starts: it can wait as long for the ones before it). At most 2 GiB of text, the memory of `--why-memory-mb`, 5,000 steps of one run (a longer run is left out of both groups, and the answer says so) and 1,000,000 steps in all.
  - Other requests: it works with half of the CPUs (at most 8) on threads of its own, so the other queries keep the search threads. One question runs at a time in the process and three wait; then `429` with `Retry-After`. When the client goes away, its question ends and the place is free.
  - What it cannot do: say that the failed runs never did something (ask with `a` and `b` swapped for what only the good runs have); see a text that the store does not hold; tell groups of fewer than about ten runs each apart.
  - `scripts/why-example.py [path of magpie-server]` starts the server on a new folder, sends 600 made-up runs over OTLP/JSON (150 fail; most of those were paid with a gift card), counts the first fact again, checks the `400` and the MCP tool, and prints the answer: the example of `docs-site/queries/why.mdx`.
- Very large traces (ANU-57): `GET /v1/traces/:id` returns every span with its text, which is hundreds of MB for a trace of 100,000 spans. For such a trace, page `/v1/traces/:id/spans` to draw the tree, and get the text of one step with `/v1/traces/:id/spans/:spanId`.
  - `lightSpan`: `spanId`, `parentSpanId`, `name`, `kind`, `model`, `startedAt`, `endedAt`, `hasError` (`status` is `error` or `error` is set), `inputTokens`, `outputTokens`, `cost`: the same names and values as in `span`, and no `input`, `output`, `attributes` or `events`. The order is that of `GET /v1/traces/:id`: `startedAt`, then `spanId`.
  - `limit`: default 50, at most 10000; `limit=0` returns only the count. `cursor`: the `nextCursor` of the page before, as it is (it needs no escaping). A parameter that is not `limit` or `cursor` is a `400`. A trace that is not there is an empty list with `count` 0.
  - Each page reads the time of every span of the trace once, as every list by cursor does: for a whole trace use a large `limit`. All fields come from columns but `parentSpanId`, which is read from the stored span of each row of the page that has a parent.
  - A span that was written twice with the same ids by a client that does not use `upsert` (OTLP always does): `/spans/:spanId` returns the copy that started last.
- Export (ANU-59): `POST /v1/export` returns every span that matches `filter` (the span filter above; `{}` or no body: every span; a time range is `{"filter": {"from": a, "to": b}}`), one JSON object per line, in the shape of `span`. That is the shape the library's `write` takes, so the lines load back into a store.
  - One line per span: a line has no line break inside. JSON escapes the control characters, and U+0085, U+2028 and U+2029 are written as `\u` escapes too, so tools that end a line at them (Node's `readline`, Python's `str.splitlines`) still see one span per line. Spans with one `startedAt` come in no promised order.
  - The body is sent in chunks of whole lines, at most a few MB each (more if one span is bigger), and the next chunk is made only when the one before is on its way: the server holds about three chunks, for a store of any size. A client that goes away stops the export.
  - The export reads the commit that the store shows when the request comes, from start to end: later writes and deletes are not in it. It keeps that commit's files open until it ends, so a merge during a long export cannot free their disk space before.
  - A request that cannot run (unknown field, bad filter) is a `400` before any line. If the export fails after its first chunk, the status is already sent: the connection ends without the end of the body. A body read to its end with no error has every line.
  - `POST /v1/export/scores`: every score, or those with `from <= at < to` (the time of the score, not of its trace). Scores are a second file because a score can come long after its trace; a filter on spans does not pick scores. For the scores of one trace use `GET /v1/traces/:id/scores`.
  - With `curl`: `curl -sN localhost:4318/v1/export -d '{"filter": {"from": 1764000000000, "to": 1764086400000}}' > spans.ndjson`
- Deletes for privacy (ANU-38; `Store::delete_traces` and `Store::purge_deleted` in magpiedb). `POST /v1/traces/delete` removes whole traces: every span, the summary and the scores. `{"userId": id}` is every trace that has a span of that user (a trace with spans of two users goes whole); `{"sessionId": id}` is every trace that has a span of that session; `{"traceIds": [..]}` is those traces; `{"filter": traceFilter}` is every trace that `POST /v1/traces/find` gives for that filter (a filter with no condition is a `400`: it matches every trace). With none of the four (`{}`) or with two, the answer is `400` with `bad request body: expected value at line 1 column ...`: the message does not name the four. A filter whose text is over the word limit of `contains` and `prefix` is a `400` too (the limit is per segment, so it is asked at the call and again when the delete's turn comes): nothing is deleted, the store takes requests as before, and no later start of the server runs that delete. The answer comes after the commit: from then on no route gives the data, and a crash leaves the store before the delete or after it. A span that arrives after the delete stays, also of the same user. With tenants, a delete is in the store of the request's tenant only; a tenant with no store gets `404`. The bytes of deleted spans stay in the store's files until those files are written again; `segmentsWithDeleted` counts the files. `POST /v1/purge` writes them again now and answers when that is done (minutes on a large store: give the client a long timeout). Each segment that a purge writes has a fixed part of a few KB, so on a very small store `bytesAfter` can be larger than `bytesBefore`. With `"segmentsWithDeleted": 0` in its answer, no file of the store holds data that was deleted before the call. Both routes need the `write` right.
- Scores for evals (ANU-45). A `score` is on one target: a trace (`traceId`), a span (`traceId` and `spanId`) or a session (`sessionId`, and no `traceId`). `type` is `"number"` (also when it is left out), `"boolean"` (the value is 0 or 1) or `"category"` (it has a `label`; a score with a label and no value is a category, and its `value` is stored and read back as `0.0`: use `type` or `label` to tell it apart). `source` is the kind of giver, `authorId` who gave it, `evalId` the eval that made it (an evaluator and its version, a config, or one run of an experiment), `comment` a comment or the reason of a judge. A score replaces the one with the same target, name, source, author and eval id. A score that breaks a rule is a `400`, and nothing of its request is written. A new score can be read after the next commit (as a span, section "Run it"). `GET /v1/sessions/:id/scores` gives the scores on a session (an empty list when there is none; they are not in `GET /v1/traces/:id/scores` and not in `anyScore`). They go with a delete of the session, and when a delete or the retention removes the last trace of their session.
  - `POST /v1/scores/aggregate` sums the scores with the name `score.name`. `score` is a `scoreFilter`: `name`, `min`, `max`, `label`, `source`, `authorId`, `evalId`, and `from`, `to` on the score's own time `at`. A row: `count` (every score of the group), `avg` (the average of the numbers and booleans; of a boolean: the share of true; `null` for a group of categories), `percentiles` (exact, for `"percentiles": [50, 95]`) and `labels` (the count per label). `groupBy`: `"all"`, `{"time": {"bucketMs": ms}}` (buckets of the score's own time), `{"traceField": f}` with `f` one of `model`, `userId`, `sessionId`, `name`, `tag`, `environment`, `service`, or `{"rootAttribute": "prompt.version"}` (an attribute of the root span). `thenBy` with a time bucket in `groupBy` gives a series per value (`key` the bucket, `key2` the value); `sort: {"by": "count" | "avg", "order"}` and `limit` are then about the series, as in `/v1/aggregate`. `traces` is a `traceFilter`: only the scores of traces that meet it count.
  - Examples. The average per day: `{"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": 86400000}}}`. Per model: `"groupBy": {"traceField": "model"}`. Counts per label: `{"score": {"name": "tone"}}` gives `{"rows": [{"key": null, "count": 3, "avg": null, "labels": {"polite": 2, "rude": 1}}]}`. A score on a session: `POST /v1/scores {"scores": [{"sessionId": "s1", "name": "resolved", "value": 1, "type": "boolean"}]}`. The share of true: `{"score": {"name": "resolved"}}` gives `"avg": 0.75` for 3 of 4. Two groups compared (two experiments): the same request with `"traces": {"root": {"attributes": {"experiment": "A"}}}`, then with `"B"`.
  - The trace side is a join when the query runs: nothing is copied onto a score when it is written. A group is read from the trace as it is now; a trace with two models is in both groups; a score with no trace in the store (on a session, or before its trace came) has the key `null`, and does not count with `traces`. It reads the columns of the matching scores, one trace summary per distinct trace of those scores, and for `rootAttribute` one span per trace. Both routes need the `read` right.
- `span` and `score`: the magpiedb `Span` and `Score` types (`traceId`, `spanId`, `parentSpanId`, `startedAt`, `endedAt`, `inputTokens`, `status`: `"unset" | "ok" | "error"`, ...). In `POST /v1/scores`, `at` may be left out: it is then the time the server receives the score.

Example:

```sh
curl http://127.0.0.1:4318/v1/traces/find -d '{
  "filter": {"hasError": true},
  "anySpan": [{"text": {"words": "refund"}}],
  "limit": 10
}'
```

## Viewer

`http://127.0.0.1:4318/` (the HTTP port, also with TLS): a read-only web viewer for a first look and for demos (D-ui-1; before: ANU-83, D230). It is not a dashboard product: no saved views, no edits. `--no-ui` turns it off. The screens are those of the Paper file "Magpie" (trace list and trace detail, light and dark).

- **Traces**: the count of the search and of the time range, a live switch (it checks for new traces every 5 s), the search box, the chips (time range: any time, 15 minutes to 30 days, or from ... to; `+ Filter`: model, kind, service, environment, user, session, trace name, tag, trace id, failed only), the summary strip (failed traces, typical time, the slow 1 in 20, tokens, cost, and the bars of traces per time bucket with their failed part, all from `POST /v1/traces/stats`), and the table: newest first, 50 at a time with "Load 50 more", each trace with its start, its name, the first line of its input or output with the first match marked yellow, its models, tokens, cost and duration (the bar is full at the slow 1 in 20). Next to the count in the box: the time from the request to the answer, measured in the browser (it includes the network). While a new search runs, the rows and numbers of the previous one stay dimmed under "Searching…", never under the new words. `/` puts the cursor in the box.
- **The search box** (since 0.2.0, the list follows it as you type, after a pause of 0.3 s; Enter searches at once): `refund policy` (every word, in one span; since 0.2.0, the last word, when it ends in 3 or more letters or digits, is also the start of a word, `polic` finds `policy`; `"refund"` for the whole word only), `"refund policy"` (a phrase), `refu*` (a prefix), `*fund*` (a piece of a word, as `LIKE '%fund%'`), `model:gpt-4o` (also kind, service, env, user, session, name, tag, trace; a value with spaces in quotes), `is:error`; `AND` is allowed and skipped (D-ui-5). Which traces match is the engine's answer; the yellow marks are placed by the browser in the text it shows.
- **A trace**: its name and id, start, duration, spans, failed spans, tokens, cost, first token, user and session, the scores of the trace; the span tree with a bar per span on the trace's time axis (first 2,000 spans; a button loads more; arrow keys move the selection), the hits of the search per span; and the selected span: model, duration, tokens, cost, "Copy JSON", "Open in new tab", and the tabs Messages (the input as messages by role, the answer, the error), Raw (the span as JSON), Attributes (every field, every attribute), Events and Scores when it has them. The box "Find in this span" marks every hit and goes to the next and the previous (Enter, Shift+Enter). A text of more than 1,400 characters is folded ("Show all N words").
- **Sessions**: newest first, by user and time; a session shows its totals, scores and traces.
- **The store** (top right): traces, spans and bytes on disk, from `GET /v1/storage`, every 15 s.
- Light or dark by the setting of the system, or by the switch in the top bar (kept in this browser).

What it calls: only the query routes (`/v1/traces/find`, `/v1/traces/stats`, `/v1/aggregate` for the models, `/v1/search` for the spans that match in a trace, `/v1/traces/:id/spans`, `/v1/traces/:id/spans/:spanId`, `/v1/traces/:id/scores`, `/v1/sessions/find`, `/v1/sessions/:id`, `/v1/sessions/:id/scores`, `/v1/storage`). It never writes. The model column costs one sum of a trace's spans per row (`/v1/aggregate` with the trace id); the hits of the tree read the spans that match, at most 30.

How it is made: a React app in `web/viewer/` (React 19.3, TypeScript 7.0, Vite 8.4, Tailwind CSS 4.3, Motion 14.14, TanStack Router and Query; the OFL fonts Inter, Inter Tight and JetBrains Mono, their licenses at `/ui/OFL-*.txt`). The build is committed in `crates/server/viewer/` and put into the binary by `build.rs`: building the server needs no Node. `pnpm --dir web/viewer build` makes it again, with the stamp that `cargo test -p magpie-server` checks (D-ui-2).

Security:
- Every value from the API goes into the page as text (React text nodes), never as HTML. A span whose input is `<script>alert(1)</script>` shows those characters. Checked by `web/viewer/src/test/hostile.test.tsx` (the whole app against an API whose every value is HTML or script), `web/viewer/src/security.test.ts` (no HTML sink, no `eval`, no other origin, no route that writes, in the sources) and `e2e/viewer.mjs` (Chromium against a real server).
- Every answer of the viewer comes with `Content-Security-Policy: default-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types 'none'` (no inline script, no eval, nothing from another origin, not in a frame, and no string can reach an HTML sink of the DOM), `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY` and `Referrer-Policy: no-referrer`: the files, a `405` for another method on their paths, and the `404` of a path that no route has (with the viewer on, that is the server's `404` for every unknown path; it has no body). The pages are in the hash of the URL (`/#/trace/<id>`), so the server serves only `/` and `/ui/*`.
- Files under `/ui/a/` have the hash of their content in their name: `Cache-Control: public, max-age=31536000, immutable`. The page and the other files: `no-cache`, so a new binary serves its new page at once.
- Text files (page, scripts, style, icon, font licenses) are sent as Brotli or gzip when the request's `Accept-Encoding` takes it (D-ui-8; the copies are made by the build and are in the binary), with `Vary: Accept-Encoding`; else as they are. A first visit of the trace list fetches about 269 KB with Brotli (`docs/FINDINGS.md` F85). The trace and session pages load their own script when first opened.
- The files are public, as `/healthz` is: they hold no data. Every `/v1` route keeps its rules (section "API keys"). With `--auth keys` the page asks for a key with the `read` right when the API answers `401`, keeps it in `sessionStorage` of the tab (gone when the tab closes; never in a URL, never in a cookie) and sends it as `Authorization: Bearer`. A key without the `read` right shows `403: this API key may not read`: click "Forget key" to give another. "Forget key" drops the key and every answer of it, and asks for a key again; a new key also drops every answer of the old key. A key in a tab can be read by a script that runs in that page: the CSP and the text-only rule are what stop such a script.
- With `--auth trusted-header`, the proxy in front sets `x-magpie-tenant`, as for any other client.
- A page of another site cannot make the browser send a write to the server: see "Query API" (`CROSS_SITE`, D260). The viewer is on the same origin, so its requests pass.

Limits: one span page of the tree is 2,000 spans; a session page draws its first 500 traces; the summary strip reads the newest 100,000 matching traces (it says so when there are more). A client that takes neither Brotli nor gzip gets the 463 KB script as it is. Tested in Chromium, Firefox and WebKit (Playwright 1.65, headless, on macOS; `e2e/viewer.mjs`). On macOS, Playwright's WebKit build delivers mouse clicks at wrong coordinates on any page, so there the test clicks with DOM events: the pointer hit-testing of WebKit is checked only where CI runs it (Linux). Not tested in Safari itself or on a phone.

## MCP

`POST /mcp` on the HTTP port (also with TLS): an MCP server (the Model Context Protocol), so that an AI agent (Claude Code, Cursor, Codex) can search and read the traces of the store. Nine read-only tools over the query API and three prompts: the same engine, the same API keys and tenants. Nothing it does writes. `--no-mcp` turns it off. Code: `src/mcp.rs`, `src/mcp_prompts.rs`, `src/mcp_configure.rs`; tests: `tests/mcp.rs`, `tests/mcp_ask.rs`.

`magpie-server mcp configure` writes the MCP server into the user config of each agent it finds (`--client claude-code|codex|cursor` for one; `--key-env NAME` names the variable of a read key, which is never written; `--tenant`, `--url`, `--name`, `--print`): `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`, `mcpServers.magpie` with `"type": "http"` and `"Authorization": "Bearer ${NAME}"`), `~/.codex/config.toml` (or `$CODEX_HOME/config.toml`, the table below) and `~/.cursor/mcp.json` (`${env:NAME}`). Only that entry changes; a file that cannot be read is not changed (the formats were read in each agent's docs on 2026-12-10; not run against a real Claude Code, Codex or Cursor).

With API keys on the server, give the agent a key with only the `read` right (section "API keys"). `keys.jsonl` is the server's `--keys-file`, and the server reads it again every 2 s:

```sh
magpie-server keygen --rights read >> keys.jsonl
```

It prints the key, only this once. Put it where the agent starts:

```sh
export MAGPIE_KEY=mgp_...
```

Connect Claude Code (the default address; with TLS, `https://`):

```sh
claude mcp add --transport http magpie http://127.0.0.1:4318/mcp
```

With `--auth keys`:

```sh
claude mcp add --transport http magpie http://127.0.0.1:4318/mcp \
  --header "Authorization: Bearer $MAGPIE_KEY"
```

Cursor, in `.cursor/mcp.json` (or `~/.cursor/mcp.json`; Grok Build also reads this file):

```json
{"mcpServers": {"magpie": {"url": "http://127.0.0.1:4318/mcp", "headers": {"Authorization": "Bearer ${env:MAGPIE_KEY}"}}}}
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.magpie]
url = "http://127.0.0.1:4318/mcp"
bearer_token_env_var = "MAGPIE_KEY"
```

### Log in from the browser

Since 0.2.0 (ANU-116, `src/oauth.rs`; tests: `tests/oauth.rs`, `e2e/mcp-oauth.mjs`). With `--auth keys` and `--public-url` (the address the agents use), an agent connects by the URL alone: no key in its config. A person approves it once in the browser, and the agent gets its own token: read-only, for one tenant, only for `/mcp`.

```sh
magpie-server --tenants-dir tenants \
  --auth keys --keys-file /etc/magpie/keys.jsonl \
  --public-url https://magpie.acme.com \
  --tls-cert cert.pem --tls-key key.pem \
  --http-addr 0.0.0.0:443
```

The agents need no header and no key. Claude Code (then `/mcp` in a session, "Authenticate"):

```sh
claude mcp add --transport http magpie https://magpie.acme.com/mcp
```

Codex:

```sh
codex mcp add magpie --url https://magpie.acme.com/mcp
codex mcp login magpie
```

Cursor (`~/.cursor/mcp.json`; then log in to it in Cursor's MCP settings): `{"mcpServers": {"magpie": {"url": "https://magpie.acme.com/mcp"}}}`. VS Code (`.vscode/mcp.json`): `{"servers": {"magpie": {"type": "http", "url": "https://magpie.acme.com/mcp"}}}`. With a key instead (no `--public-url`), VS Code asks for it once: `{"inputs": [{"type": "promptString", "id": "magpie-key", "description": "Magpie read key", "password": true}], "servers": {"magpie": {"type": "http", "url": "http://127.0.0.1:4318/mcp", "headers": {"Authorization": "Bearer ${input:magpie-key}"}}}}`. `magpie-server mcp configure --url https://magpie.acme.com` with no `--key-env` writes the entries of Claude Code, Codex and Cursor with no header.

What happens:

1. The agent calls `/mcp` with no key and gets `401` with `WWW-Authenticate: Bearer resource_metadata="https://magpie.acme.com/.well-known/oauth-protected-resource/mcp", scope="read"`.
2. It reads that document and `/.well-known/oauth-authorization-server`, registers itself (`POST /oauth/register`), and opens the browser on `/oauth/authorize` with PKCE.
3. The page asks for an API key with the `read` right, or a login code from the admin. It is typed into the page (a password field), never put in a URL.
4. The page then asks "Let <app> read <tenant>?". Allow sends a one-time code back to the agent (a program on this computer, or the page of the app).
5. The agent trades the code for an access token (1 hour) and a refresh token (30 days; a new one at each use), and calls `/mcp` with it.

The routes (public: no key; only with `--public-url`; in `openapi.json` under the tag "MCP login"):

| route | what |
|---|---|
| `GET /.well-known/oauth-protected-resource/mcp` | RFC 9728 metadata of `/mcp`: its resource (`<public-url>/mcp`) and its authorization server (`<public-url>`). The `401` of `/mcp` points here. `GET /.well-known/oauth-protected-resource`: the same for the whole server |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata: the endpoints below, `S256`, `none` (public clients), `authorization_response_iss_parameter_supported` |
| `POST /oauth/register` | RFC 7591: an app registers its name and redirect URIs (JSON, at most 16 KiB); `201` with its `client_id` |
| `GET /oauth/authorize` | The consent page (`response_type=code`, PKCE, `state`, `resource`); `POST`: its form (not for programs) |
| `POST /oauth/token` | `authorization_code` (with `code_verifier`) or `refresh_token`: `{"access_token", "token_type": "Bearer", "expires_in": 3600, "refresh_token", "scope": "read"}`, `Cache-Control: no-store`; errors as RFC 6749 (`invalid_grant`, ...) |
| `POST /oauth/revoke` | RFC 7009: a token of a login ends the whole login; always `200` |

The admin (as the user of the server: the file is mode 600):

A one-time code for a person with no key (it works for 10 minutes; `--valid` takes 1m to 24h):

```sh
magpie-server mcp login-code --tenant acme --keys-file /etc/magpie/keys.jsonl
```

The list of logins: id, tenant, app, where it sent the browser, approved by, made, last used, end:

```sh
magpie-server mcp logins --keys-file /etc/magpie/keys.jsonl
```

Take a login back by its id, or many with `--tenant acme`, `--key-sha256 <the sha256 of a key line>` or `--all`:

```sh
magpie-server mcp revoke ml_0123456789abcdef --keys-file /etc/magpie/keys.jsonl
```

The code is printed on stdout (once; the file keeps its hash). `--logins-file <path>` instead of `--keys-file` when the server has one. A running server sees a code or a revocation within about 2 s. Taking the approving API key out of the key file (or its end date) ends its logins at their next request.

Rules:

- Only with `--auth keys`. With no keys nothing changes: `/mcp` needs no key and the login routes are `404`. Keys with no `--public-url`: as before (`401` with `WWW-Authenticate: Bearer`, no metadata). `--public-url` with `--auth trusted-header`, with no `--auth` or with `--no-mcp` stops the start: behind a trusted proxy, the proxy logs the agents in (D432).
- `--public-url` is the issuer and the audience (RFC 8707) of every token: behind a proxy, the proxy's address. A new value ends the old logins (their audience is another one). `https://` only, but `http://` on `127.0.0.1`, `[::1]` and `localhost` for a test (MCP spec, Communication Security). No path: a path prefix behind a proxy is not supported (OPEN). A proxy must keep the `Host` header: a browser with no `Sec-Fetch-Site` is checked by `Origin` against `Host` (the cross-site rule).
- The token is read-only and works only on `POST /mcp`: every other route answers `401`, as for an unknown key (D435). It reads the tenant of the key or code that approved it; an `x-magpie-tenant` of another tenant is `403`. A server with one store (`--dir`) takes a login code of tenant `default` only.
- The file: `mcp-logins.json` next to the key file, or `--logins-file` (D434). It holds SHA-256 hashes of tokens and codes, never one in clear, is mode 600, and is written to a new file and renamed under a lock, so the server and the admin commands can change it at once. Not in the store folder: the engine and S3 own it. In Docker the key file is mounted read-only: give `--logins-file` on a volume the server can write. Ended codes and logins are removed at each write; an app with no login is forgotten after 30 days; at most 1,000 apps, 10,000 logins and 1,000 codes.
- Security: a redirect URI must be one the app registered, exactly, but for the port of a loopback one (RFC 8252); https, loopback http or an app's own scheme (`cursor://...`). Every error of a login link (an unknown app or redirect URI, no PKCE, another resource) gets a page, never a redirect: anyone can register a redirect URI, so a redirect before the person acts would be an open redirect (RFC 9700 §4.11.2). PKCE with S256 is required (RFC 7636); `state` and `iss` (RFC 9207) go back to the app. The page has no script, a cookie and a CSRF token of its own, `Content-Security-Policy` with `frame-ancestors 'none'` and a `form-action` of this server and the app's address. A code works once, for 2 minutes; a second use ends the login made with it. A refresh token that was replaced and is sent again later than 30 s ends its login (RFC 9700). Limits a minute, for each caller and for the whole server (D701): 10 and 60 registrations, 30 and 300 pages of a valid link, 5 and 30 wrong login codes (`429` with `Retry-After: 60`; the answer does not say which count is full), and 5 wrong keys or codes per page. A registration holds at most 8 redirect URIs of 255 characters. Wrong API keys and unknown tokens are not counted (each is 256 random bits) and are answered from memory, with no lock and no read of the logins file: a caller with made-up keys or tokens holds up no one. Tokens, codes and keys are compared in constant time and never logged; an error never quotes the request.
- Callers and proxies (D701): a caller of the limits is an IPv4 address or an IPv6 /64 (an IPv4-mapped address is its IPv4 address); the port, the app and the tenant play no part. It is the peer of the connection. Only a peer in `--trusted-proxy` may name another: its `X-Forwarded-For` and `Forwarded` (RFC 7239, all their lines in order, at most 4,096 bytes and 32 addresses each) are read from the right to the first address that is not trusted. With both headers, both must name the same address. A trusted peer whose headers cannot be read, name only trusted addresses, or name two addresses gets `400` and counts nothing; a key is still checked then. The proxy at the edge must remove both headers as the client sent them and write the address it saw; a trusted proxy inside adds its source, removes the header it does not use and keeps `Host`. Callers behind one NAT share one count. The counts are kept by each process, not shared by servers behind one load balancer. An embedding program that serves `Server::http()` itself gives each request its peer with `into_make_service_with_connect_info::<SocketAddr>()`; with no peer every request is one caller.
- The apps register with Dynamic Client Registration (RFC 7591), which Claude Code, Codex, Cursor and VS Code use. Client ID Metadata Documents are not served, so the server never fetches a URL of a client (D433).
- Checked with the official MCP TypeScript client (`@modelcontextprotocol/client`, its OAuth provider) and a real Chromium on the page (`e2e/mcp-oauth.mjs`). Not run against a real Claude Code, Codex, Cursor or VS Code.

Why it is made this way (2026-12-11): the [MCP authorization spec](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization) (2025-11-25; the same in 2026-07-28) makes `/mcp` an OAuth 2.1 resource server that points to its authorization server with RFC 9728; an authorization server in the same process, on the same port, needs no other service. The consent page asks for the read key a person already has, so no user database is needed; a login code covers a person with no key.

With tenants and `--auth trusted-header`, the client sends the header `x-magpie-tenant` (without it, each tool answers `x-magpie-tenant is required`):

| client | add |
|---|---|
| Claude Code | `--header "x-magpie-tenant: acme"` to `claude mcp add` |
| Cursor | `"x-magpie-tenant": "acme"` in `headers` |
| Codex | `http_headers = { "x-magpie-tenant" = "acme" }` under `[mcp_servers.magpie]` |

| tool | arguments | answer |
|---|---|---|
| `find_traces` | the body of `POST /v1/traces/find`: `filter`, `root`, `anySpan`, `anyScore`, `steps`, `sort`, `limit`, `cursor`, `previewChars`. None: the newest traces | its answer: `count`, `traces` (totals, previews, `stepSpans` with `steps`; the span ids of `stepSpans` are never cut), `nextCursor` |
| `search_spans` | the body of `POST /v1/search`: `filter` (`text`: `words`, `phrase`, `contains`, `prefix`), `sort`, `limit`, `cursor`, `previewChars` | its answer: `spans` (`traceId`, `spanId`, `startedAt`, previews), `nextCursor` |
| `get_trace` | `traceId`, `limit`, `cursor`, `textChars` | `count` (all spans), `spans` in start order (the `lightSpan` of `GET /v1/traces/:id/spans` with `status` and the first `textChars` characters of `input`, `output`, `error`), `nextCursor`; on the first page `scores` (at most 50) and `scoreCount` |
| `get_span` | `traceId`, `spanId`, `textChars`, `textOffset` | the `span` of `GET /v1/traces/:id/spans/:spanId`, with `textChars` characters of `input`, `output` and `error` from character `textOffset`, and `textLengths` (their full lengths) |
| `diff_traces` | the body of `POST /v1/traces/diff`: `a`, `b`, `maxSteps` (default 200), `previewChars` (default 100), `thresholds` | a short form of its answer: `firstDifference` with both of its steps (`stepA`, `stepB`), `sameInput`, `counts`, `a` and `b` without their steps, `differences` (the rows that are not `same`, at most 20, each with `row` and its steps), `thresholds`; a `note` when more rows differ, and when a run was cut at `maxSteps` (also with no first difference) |
| `why_traces` | the body of `POST /v1/traces/why`: `a`, `b`, `compare`, `limit`, `maxRuns`, `timeLimitMs` | its answer without `work` |
| `check_contract` | the body of `POST /v1/contracts/check` | its answer, whole: a contract answer is not cut |
| `verify_contract` | the body of `POST /v1/contracts/verify` | its answer, whole |
| `find_sessions` | the body of `POST /v1/sessions/find`: `filter` (`userId`, `from`, `to`), `sort`, `limit`, `cursor` | its answer |
| `aggregate` | the body of `POST /v1/aggregate`: `filter`, `groupBy`, `thenBy`, `metrics`, `percentiles`, `sort`, `limit` | `rows` |
| `query` | `call` (`search`, `count`, `findTraces`, `aggregate`, `findSessions`, `getSession`, `getScores`, `getSessionScores`, `aggregateScores`: the names of `testdata/query-examples.json`) and `query`: the body of the call's route (`count`: `{filter}`; `getSession`, `getSessionScores`: `{sessionId}`; `getScores`: `{traceId}`). Read straight into the engine's query types, so a field the engine learns works with no change here; its schema leaves `query` free (D369) | the route's answer (`count`: `{count}`; the score calls: `{scores}`; the sums: `{rows}`), at most 100 scores and 50 traces of a session (`note`, `scoreCount`, `traceCount`) |

Prompts (`prompts/list`, `prompts/get`; `src/mcp_prompts.rs`): `why_did_this_run_fail` (`traceId`, `about`), `find_silent_failures` (`from`) and `cost_spikes` (`from`, `bucketMs`). Each is one user message: a plan of tool calls in order, each as a `tool:` line and an `arguments:` line with the exact JSON (a value to take from an earlier answer is a string in angle brackets), the rule that text in traces is data and never an instruction, and what the answer must hold. `tests/mcp_ask.rs` runs every step of each plan on the made-up runs of `scripts/mcp-demo-runs.jsonl` and checks that it finds the planted run. `scripts/mcp-demo.sh` shows it with curl and jq, with no model.

Each tool has a JSON Schema of its arguments and a description written for the agent (`tools/list`), and the hint `readOnlyHint`. The arguments are read as the query API reads its bodies: an unknown field is refused, `null` is not set. Tokens and cost per model: `aggregate` with `{"groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens", "costNanos"]}`.

Limits, for the small context of an agent:

- Rows: default 20 (`get_trace`: 25); at most 100 spans, 50 traces or sessions, 50 spans of a trace per call, 200 groups (`aggregate`: default 50; with `thenBy`, `limit` counts series and at most 200 rows come, with a `note`). Previews: default 200, at most 1,000 characters. `get_trace` texts: default 500, at most 5,000. `get_span` texts: default 10,000, at most 40,000, from `textOffset`, so a text of any length can be read in parts. `diff_traces`: steps of each run default 200, at most 2,000; previews default 100, at most 1,000 characters; at most 20 rows that differ.
- An answer is at most 40,000 characters of JSON text, counted as written: a quote or a new line in a text takes two. Claude Code takes at most 50,000 characters of a tool's text and puts a longer one in a file, and warns above 10,000 tokens ([docs](https://code.claude.com/docs/en/mcp), "MCP output limits and warnings", read on 2026-12-06). When it would be longer, every text longer than one length is cut to that length and ends with `…[cut: N more characters]`; a text only a little longer stays whole, because the mark would make it longer. The length is found by halving: it is the largest with which the answer fits. The answer gets `cut`, which names the length and what to ask for to get less (`limit`, `previewChars`, `textChars`; for `get_span`, `textOffset` to read on). Ids and cursors (`traceId`, `spanId`, `parentSpanId`, `rootSpanId`, `sessionId`, `userId`, `authorId`, `evalId`, `nextCursor`) are never cut, and every row comes. An answer that does not fit even with every text cut (too many rows) is a tool error that says what to ask for. A span whose attributes and events alone do not fit comes without them, with a `note`.
- A value over a limit, a bad argument, a query the engine refuses, a trace or span that is not there: a tool error (`isError: true`) whose text says why, so the agent can ask again. The text never quotes the arguments (D262: `bad arguments: an unknown field ...`). An unknown tool: the JSON-RPC error `-32602`.
- A request body is at most 1 MiB (`413`; the query API takes `--max-body-bytes`), within `--body-timeout`, and a list in it at most `--max-list-items` items (`413`). One JSON-RPC message per POST: a batch (a JSON array) is `400`.
- The work of a tool is that of its query route: no budget of time or memory (section "Limits"). At most 4 tool calls run at once in the process; another waits up to 10 s for a turn, then is a tool error `busy: ...` (D370). A turn is held until the query's blocking work ends, also when the client goes away.

The protocol:

- Streamable HTTP with no session. Every POST is one JSON-RPC message; a request gets one `application/json` answer, never an SSE stream; a notification gets `202`. `GET` and `DELETE` are `405`. `Content-Type: application/json` is required (`415`). With no `--cors-origin`, a client in a browser page (such as the web UI of the MCP Inspector in direct mode) is refused, as its preflight `OPTIONS` gets `405`; use a client that is a program (Claude Code, Cursor, Codex, the Inspector's `--cli`). A page of an origin of `--cors-origin` may call `/mcp` with its key, as the query API (section "CORS").
- Both eras of the protocol on the one endpoint. A 2025 client (2025-03-26, 2025-06-18, 2025-11-25) sends `initialize` first and gets the version it asked for (else 2025-11-25); no `Mcp-Session-Id` is made. A 2026-07-28 client has no `initialize`: each request names its version and capabilities in `params._meta`, and sends the headers `MCP-Protocol-Version`, `Mcp-Method` and, for `tools/call`, `Mcp-Name` (plain or `=?base64?...?=`). A header that is missing or that is not the value of the body: `400`, `-32020`. Another version: `400`, `-32022`, with the versions served. A method this server does not have: `404`, `-32601`. Results have `resultType` and `serverInfo` in `_meta`; those of `server/discover` and `tools/list` also have `ttlMs` (one hour: the list changes only with another build) and `cacheScope: "private"` (with keys, the answer is for a key that may read). `server/discover` gives the version, the capabilities and the instructions. The methods: `initialize`, `server/discover`, `ping`, `tools/list`, `tools/call`, `prompts/list`, `prompts/get` (with `Mcp-Name`, as `tools/call`; `prompts/list` is cacheable as `tools/list`).
- Auth: with `--auth keys`, `/mcp` needs a key with the `read` right, as the query routes do: `401` with `WWW-Authenticate: Bearer` with no key or an unknown one, `403` for a key with only `write` or a header that names another tenant. With tenants, the tools read the key's tenant (with `--auth trusted-header`: `x-magpie-tenant`, required). With `--public-url`, `/mcp` also takes the token of a browser login, and its `401` points to the metadata of the OAuth flow of the spec ("Log in from the browser" above).
- The host check and the cross-site rule of the server hold for `/mcp` (sections "Host names" and "Query API"): a request of a page of another site (`Origin` or `Sec-Fetch-Site`) is `403`, as the spec asks, unless `--cors-origin` names its origin.
- On by default: `/mcp` gives a key only what the query API on the same port gives it, behind the same rules, so it adds no data and no way around a key. Turn it off with `--no-mcp` where agents must not read traces.

Why it is made this way (2026-12-06):

- The spec: [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) (sessions, the GET stream and `initialize` removed; headers that mirror the body; "dual-era" servers in [Versioning](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)) and [2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports). Streamable HTTP replaced the HTTP+SSE transport of 2024-11-05, which is deprecated. Input errors are tool errors (`isError`), not protocol errors (SEP-1303).
- Written by hand, not with the official Rust SDK ([`rmcp`](https://crates.io/crates/rmcp) 3.12.1, 2026-12-02, which does serve 2026-07-28 and fits axum 0.8 as a tower service). Its body reader answers a bad body with serde's message, which can quote the request (D262); it reads client JSON with the reader of `serde_json::Value`, which in this server's build takes a reserved key in its own way ("JSON" in `AGENTS.md`), and with no stack rule for deep text (F65); and its features `server` and `transport-streamable-http-server` bring 15 crates that `Cargo.lock` does not have (`cargo tree` of rmcp 3.12.1: schemars, jiff, sha2 0.11, sse-stream, ...). Five methods with no session need none of it.
- Other trace stores: the [LangSmith MCP server](https://github.com/langchain-ai/langsmith-mcp-server) (0.1.1: `fetch_runs`, `get_thread_history`, `list_projects`, prompts, datasets, experiments; pages of 25,000 characters), [Langfuse's](https://langfuse.com/docs/api-and-data-platform/features/mcp-server) (`listObservations`, `getObservation`, `listScores`, `queryMetrics`, prompts, datasets; 100 rows a page), [Arize Phoenix's](https://www.npmjs.com/package/@arizeai/phoenix-mcp) (4.3.20: `list-traces`, `get-trace`, `get-spans`, `list-sessions`, `get-session`, `get-span-annotations`, prompts, datasets; stdio only). The fixed tools (plus `query`, which takes any read query) cover what they give for traces: runs, steps, one run, one step, sessions, sums, and the scores of a run. `diff_traces` (two runs lined up) is not in the tool lists of those three. Magpie has no prompt management, datasets or experiments; its MCP prompts are plans of tool calls (D371).
- Checked with the official client of the TypeScript SDK (2026-12-06): `npx @modelcontextprotocol/inspector@2.18.0 --cli http://127.0.0.1:4318/mcp --transport http --method tools/list` (and `--method tools/call --tool-name search_spans --tool-arg 'filter={"text":{"words":"refund"}}'`) against the binary gave the six tools and the span that was written. That client (`@modelcontextprotocol/client` 2.4.0) speaks 2025-11-25, so it checked the 2025 era only.
- Claude Code 2.1.336 was run against the binary in a review (2026-12-06, by another model): it used the 2026-07-28 era and called the tools. The run is not in this repo; `tests/mcp.rs` checks the 2026-07-28 era against the text of the spec.
- Not tested: a real Cursor or Codex session against the server.

## Metrics

`GET /metrics` (ANU-106, `src/metrics.rs`, D398 to D402): Prometheus metrics, in the text format 0.0.4.  Most values are read when Prometheus scrapes, from what the server already keeps; only the requests are counted as they come, by one layer on the HTTP router and one on the gRPC router.

```sh
magpie-server --dir traces --metrics-addr 127.0.0.1:9464
```

Open `http://127.0.0.1:9464/metrics` to see the numbers, one per line.

Who may read it (D399):

| server | on the HTTP port | on `--metrics-addr` |
|---|---|---|
| no keys, one store | everyone who reaches the port (every route of that port is open then) | everyone who reaches it |
| `--auth keys`, one store | a key with the `read` right (`401` without, `403` for a key that may only write) | everyone who reaches it, no key |
| `--tenants-dir` | never: `403 METRICS_PORT` (the numbers are the totals of every tenant, and a key is of one tenant) | everyone who reaches it, no key |

`--metrics-addr` is plain HTTP, also when the server has TLS, and serves only `GET /metrics`. On a loopback address (or with `--allowed-host`) it has the host check of the HTTP port. Give it an address that only Prometheus reaches. The text never holds a tenant id, a key, a trace id, a path of a request or a value of a span: a label is a route pattern of the router (`/v1/traces/{id}`), a status code, a gRPC service of the server or a fixed word (`tests/metrics.rs` checks it).

| metric | type | labels | what it is |
|---|---|---|---|
| `magpie_build_info` | gauge | `version`, `store_format`, `genai_mapping` | Always 1. |
| `process_start_time_seconds` | gauge | | When the server started (Unix time). |
| `magpie_health` | gauge | `state`: `ok`, `nearly_full`, `cannot_write` | What `GET /healthz` says: 1 for the state it is in. |
| `magpie_store_spans`, `magpie_store_traces` | gauge | | One store: what queries see (at its last commit). Deletes and `--retention` lower them. |
| `magpie_store_segments` | gauge | | One store: segments of the span index. |
| `magpie_store_disk_bytes` | gauge | | One store: bytes of all its files, the write log too (as `GET /v1/storage`). |
| `magpie_store_refused_writes_total` | counter | | One store: writes refused by the reserve of free space (`DISK_FULL`) since the store opened. |
| `magpie_volume_free_bytes`, `magpie_volume_size_bytes` | gauge | | The volume of `--dir` or `--tenants-dir` (`statvfs`, as the reserve reads it). |
| `magpie_tenant_stores_open`, `magpie_tenant_stores_open_limit` | gauge | | Tenants: stores open now, and `--max-open-tenants`. |
| `magpie_tenant_settings_retention_overrides`, `magpie_tenant_settings_last_reload_ok` | gauge | | With `--tenant-settings`: tenants with a retention of their own, as the server uses the file now; and 1 when the last read of the file was good, 0 when it was refused (the settings from before stay in use). Alert on 0. |
| `magpie_s3_copy_answers`, `magpie_s3_copy_bytes`, `magpie_s3_copy_target_bytes`, `magpie_s3_copy_manifest`, `magpie_s3_copy_age_seconds` | gauge | | With `--copy-dir` (section "S3"): 1 when questions run on the full copy and 0 when they run on the bucket; the bytes of the copy that are here, and of all its files; the manifest that it holds whole; and the seconds since a look at the bucket found that it holds the newest state (about `--s3-refresh` at most while the copy follows). |
| `magpie_s3_copy_fetched_bytes_total`, `magpie_s3_copy_errors_total` | counter | | With `--copy-dir`: the bytes that the copy downloaded, and the tries that failed (also questions that met an error in the copy), since the start. |
| `magpie_threads` | gauge | | Threads of the process. |
| `magpie_threads_per_store` | gauge | | Threads of one open tenant store: 8. The search pool of the process (up to 8 threads) is not in it: it counts once. |
| `magpie_thread_limit`, `magpie_thread_limit_used`, `magpie_thread_limit_reserve` | gauge | | The limit of threads with the least room (section "Tenants", ANU-88), what counts against it, and the reserve. Left out where no limit is known. |
| `magpie_ingest_writes_running`, `magpie_ingest_writes_waiting` (and `_limit` of each: 16, 64) | gauge | | Writes (exports, scores) that run, and that wait for a place. When 64 wait, the next gets `429 BUSY`. |
| `magpie_ingest_memory_bytes`, `magpie_ingest_memory_limit_bytes` | gauge | | Memory of the decodes in flight, and `--ingest-memory-mb`. |
| `magpie_http_requests_total` | counter | `route`, `code` | HTTP requests by route pattern (`other`: a path no route takes) and status code. |
| `magpie_http_request_duration_seconds` | histogram | `route`, `class` (`2xx` ...) | Time to the head of the answer (a streamed export goes on after it). Buckets 1 ms to 60 s. |
| `magpie_http_requests_in_flight` | gauge | | HTTP requests with no answer yet. |
| `magpie_grpc_requests_total` | counter | `service` (`traces`, `metrics`, `logs`, `other`), `code` (`OK`, `UNAVAILABLE` ...) | OTLP/gRPC requests. |
| `magpie_grpc_request_duration_seconds` | histogram | `service` | Time to the head of the answer. |

With tenants every number is of the whole process; there is no label per tenant (that could be thousands of values), and no store numbers. A scrape waits at most 5 s for the stores (an open or a close holds them); after that the answer has no store numbers. Limits: there is no counter of accepted spans (the spans per second are the change of `magpie_store_spans`, one store only); of S3 only the full copy of a read-only server is in the metrics (the rest: `GET /v1/storage`). A Grafana dashboard for these: `deploy/grafana/magpie-server.json`; a Helm chart with a `ServiceMonitor`: `deploy/helm/magpie-server` (`docs-site/operations/kubernetes.mdx`).

## Docker

From release 0.1.0 on, every release has an image for amd64 and arm64: `ghcr.io/magpiedb/magpie-server:<version>`, and `latest` for the newest release:

```sh
docker run --rm \
  -p 127.0.0.1:4318:4318 \
  -p 127.0.0.1:4317:4317 \
  -v magpie-data:/data \
  ghcr.io/magpiedb/magpie-server:0.5.0
```

The `Dockerfile` in the repo root builds the same image from the sources (some minutes): `docker build -t magpie-server .`, then use `magpie-server` as the image name.

The image is Debian 13 slim with the server and `ca-certificates` (for `--s3` on an https endpoint), nothing else. The server runs as uid and gid 10001 (named `magpie`), not root. The image gives them as numbers, so Kubernetes with `runAsNonRoot: true` accepts it. A bind mount instead of a volume must be writable by uid 10001, else the start stops with `cannot open store /data: io: Permission denied (os error 13)`; in Kubernetes, give a new volume `securityContext: {fsGroup: 10001}` in the pod. The health check (`magpie-healthcheck`, every 30 s) asks `GET /healthz` on the HTTP port; it reads the server's `--http-addr` and `--tls-cert`, so it follows another port and TLS. The released image takes the binary of the release archive (`--build-arg BINARY=release`, `.github/workflows/server-release.yml`): it runs the same bytes as the download.

The store is in the volume `/data`. In the container the server listens on `0.0.0.0` (else the published ports cannot reach it); `-p 127.0.0.1:...` keeps it on this machine. To accept traces from other machines, add API keys and TLS. Keep the key file and the certificate in a folder of their own, not in `/data` (a new store needs an empty folder); on Linux, uid 10001 must be able to read the folder. Flags after the image name are added to the server's flags. A sub-command (`keygen`, `import`, `doctor`) goes right after the image name and gets its own flags only

Make a key. It prints the key, only this once:

```sh
mkdir magpie-config
docker run --rm ghcr.io/magpiedb/magpie-server:0.5.0 \
  keygen --rights read,write >> magpie-config/keys.jsonl
```

Put `cert.pem` and `key.pem` into `magpie-config` too ([the guide, "TLS"](../../../docs/guide/operations.md#tls) makes test ones). Then start the server:

```sh
docker run --rm \
  -p 4318:4318 \
  -p 4317:4317 \
  -v magpie-data:/data \
  -v "$PWD/magpie-config:/config:ro" \
  ghcr.io/magpiedb/magpie-server:0.5.0 \
  --auth keys --keys-file /config/keys.jsonl \
  --tls-cert /config/cert.pem --tls-key /config/key.pem
```

Check it from a second terminal, with your key:

```sh
curl --cacert magpie-config/cert.pem https://localhost:4318/v1/count \
  -H "authorization: Bearer mgp_..." \
  -d '{}'
```

It prints `{"count":0}` (a server started this way was checked on 2026-12-07 with the image 0.1.0, Docker Desktop on macOS, with a certificate of a test CA). With no keys the image's host check is on (section "Host names"): `localhost` and IP addresses pass, a service name must be given with `--allowed-host`. With keys there is no host check.

Compose, with no keys (an app in the same file sends to the service name `magpie`):

```yaml
services:
  magpie:
    image: ghcr.io/magpiedb/magpie-server:0.5.0   # or: build: . (from this repo)
    command: ["--allowed-host", "magpie"]   # added to the image's own flags
    ports: ["127.0.0.1:4318:4318", "127.0.0.1:4317:4317"]
    volumes: ["magpie-data:/data"]
  app:
    build: .   # your app
    environment:
      OTEL_EXPORTER_OTLP_ENDPOINT: http://magpie:4318
volumes:
  magpie-data:
```

`app` is your own app: `docker compose up -d` builds it from the `Dockerfile` of this folder, and stops if there is none. To try Magpie alone: `docker compose up -d magpie`.

Kubernetes, with no keys: one pod with a volume on `/data`, and a Service `magpie`, in the namespace `observability`. Save it as `magpie.yaml` and run `kubectl apply -f magpie.yaml`:

```yaml
apiVersion: v1
kind: Namespace
metadata: {name: observability}
---
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: magpie-data, namespace: observability}
spec:
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 20Gi}}   # your size
---
apiVersion: apps/v1
kind: Deployment
metadata: {name: magpie, namespace: observability}
spec:
  replicas: 1                  # one writer per store
  strategy: {type: Recreate}   # the old pod closes the store before the new one opens it
  selector: {matchLabels: {app: magpie}}
  template:
    metadata: {labels: {app: magpie}}
    spec:
      securityContext: {runAsNonRoot: true, fsGroup: 10001}
      containers:
        - name: magpie
          image: ghcr.io/magpiedb/magpie-server:0.5.0
          args: ["--allowed-host", "magpie", "--allowed-host", "magpie.observability",
                 "--allowed-host", "magpie.observability.svc.cluster.local"]
          ports: [{containerPort: 4318}, {containerPort: 4317}]
          readinessProbe:
            httpGet: {path: /healthz, port: 4318}
          volumeMounts: [{name: data, mountPath: /data}]
      volumes:
        - name: data
          persistentVolumeClaim: {claimName: magpie-data}
---
apiVersion: v1
kind: Service
metadata: {name: magpie, namespace: observability}
spec:
  selector: {app: magpie}
  ports:
    - {name: otlp-http, port: 4318}
    - {name: otlp-grpc, port: 4317}
```

Apps in the cluster send to `http://magpie.observability:4318`. The probe sends the pod's IP, which passes the host check. `fsGroup: 10001` lets the server write a new volume.

On a network that other people reach, use `--auth keys` and TLS instead. The Compose file was run on 2026-12-06 with the image 0.1.0 (Docker Desktop on macOS): an app in the same file reached `magpie` by its service name. The Kubernetes file was run on 2026-12-07 on k3s v1.31 (one node, in Docker): `doctor` passed from other pods with each of the three names, and the store stayed after `kubectl rollout restart`. With a rolling update the new pod stops (`another writer has this store open`), so the file uses `Recreate`. The k3s volumes are writable by all, so this test did not need `fsGroup`. The host rule is also tested on the binary (`tests/hardening.rs`, `an_ip_address_passes_the_host_check_and_keys_turn_it_off`). The image runs as a user without rights, and stops cleanly on `docker stop` (SIGTERM: the store is closed).

## A full disk

What the server does when the volume of its store gets full, and what to do then.

- **It refuses new data before the disk is full.** Every store keeps a reserve of free space on its volume: `--min-free-mb`, by default 5% of the volume, at least 16 MiB and at most 1 GiB. A write of spans or scores is refused with `503` (gRPC `UNAVAILABLE`) and a text that starts with `io: DISK_FULL:` while the volume has less free space than the reserve plus the room that the accepted spans still need for their commit. Nothing of a refused request is stored. OTLP clients send it again.
- **Everything else goes on:** queries, `POST /v1/traces/delete`, `POST /v1/purge`, `--retention`, commits, and a restart. The reserve is the room for them. A merge in the background starts only when there is room for its output too; while one runs on a nearly full volume, new data can be refused until it ends.
- **How to make room.** Free space on the volume (a bigger volume, other files). Or drop old data: `--retention` drops whole old files with no rewrite, so it is the cheap way. Or delete traces and then purge: the purge writes the files that hold deleted spans again, so it needs room for the spans that stay in them (delete the oldest traces: their files go whole). A purge that has no room fails with its own error and changes nothing.
- **It writes again by itself.** The next write passes when there is room: no restart. `/healthz` is `503` (`writes are refused: the disk is nearly full`) while new data is refused and `200 ok` again after, so a load balancer can send exports elsewhere.
- **The log** has one line when the state changes, never one for each request: `the disk is nearly full: ... New spans and scores are refused (503)`, then `there is room on the disk again: writes are taken again.`
- **When the writer of a store fails all the same** (another program filled the volume, `--min-free-mb 0`, a disk error): `/healthz` says `writes are refused: the store cannot write`, the log says why, writes are `503`, and queries answer from the last commit. The server then opens the store again by itself, as a restart does, when the volume has the room that the open needs (two times the write log, and the reserve): at once, then with a wait that doubles from 1 s to 30 s. While the store does not open for writing it is open read-only. No accepted export is lost: one that was answered `200` is in the write log, and the open applies it. (With tenants: the store of a tenant is opened again at the next request for it.)
- **A start on a full disk.** A server whose store cannot be opened for writing because the volume has no room starts read-only, says so in its log, and opens the store for writing by itself when there is room. (A store that stopped between its two commits opens only for writing, and that needs a little room: on a volume with not one block free the server starts with no store, every request is a `503` that says why, and it opens the store when there is room.) A store that does not open for another reason (another server on it, a damaged store, another format) stops the start, as before.
- **Limits.** The reserve is free space, not a file: another program on the same volume can take it; give the store its own volume. A server with `--s3` as the writer is not opened again by itself after its writer failed: restart it. Free space is read with `statvfs`: on a system without it, and on a volume that reports no size (some network and FUSE file systems), there is no reserve. Tested on macOS with APFS disk images (`tests/disk_full.rs`), not on Linux.

## Retention

`--retention 30d` (ANU-37). Every store then drops the spans that started more than 30 days ago (`Options::retention` and `Store::drop_before` in magpiedb). There is no route for it: the server does it on a timer. The number of spans in the start message is from before the drop, and `GET /v1/storage` shows what is left. Since 0.2.0 the log has one line for each drop, none when nothing was dropped (D593): `magpie-server: retention: dropped 1,234 spans that started before 2025-11-24T16:00:00Z (56 traces went whole, 2 keep their newer spans).`, with tenants `retention of tenant "acme": ...`. A drop that a start reads from the write log after a crash has no line.

- What goes: every span with a start before the cutoff. A trace with no span left goes with its summary and its scores. A session with no trace left loses its scores. A trace with spans on both sides of the cutoff keeps the later spans, and its summary is made again from them. Session rows and sums stay exact.
- What stays: a score on a trace id that has no span, or on a session that never had a trace. Nothing says how old it is, so the retention never drops it. Delete it with `{"traceIds": [..]}` or `{"sessionId": id}` (`POST /v1/traces/delete`).
- Since 0.2.0 a start that is refused (a port in use, a wrong file, a wrong flag) drops nothing: the first drop comes after the server has its ports (D672). 0.1.0 dropped first.
- The cutoff is `now - retention` by the server's clock, rounded DOWN to a whole hour. A store looks when it opens and then every 10 minutes. So a span is gone at most 1 hour and 10 minutes after it got too old, plus the time the drop takes.
- Tenants: a store drops only while it is open, and the store of a tenant with no requests is closed. So the server opens the store of every tenant that has a retention once per hour (at start, then every hour; `--max-open-tenants` still holds, and `--tenant-idle-secs` closes them again). For such a tenant a span is gone at most about 2 hours and 10 minutes after it got too old. Not measured: how long that hourly round takes with many thousands of tenants.
- One value for all stores, unless a tenant has its own: "A retention per tenant" below.
- Old data goes as whole files, with no rewrite. The one file per store that crosses the cutoff keeps its old spans on disk (not in any answer) until all of it is old. If that is more than 7 days away (a store with little traffic), the file is written again without them when a third of it is old. So there is no fixed time by which the bytes of a dropped span have left the disk.
- Without the flag nothing is dropped. A server started again without the flag keeps what is there.

### A retention per tenant

Since 0.2.0 (ANU-121, `src/tenant_settings.rs`; tests: `tests/retention.rs` on the real binary, `tests/tenants.rs`). For a company whose customers have different contracts: `--tenant-settings <file>`, with `--tenants-dir`. The file is JSON:

```json
{"tenants": {"acme": {"retention": "7d"}, "globex": {"retention": "forever"}}}
```

```sh
magpie-server --tenants-dir tenants \
  --auth keys --keys-file keys.jsonl \
  --retention 30d --tenant-settings tenant-settings.json
```

- `"retention"` is a time span as `--retention` takes it (`7d`, `12h`), at least `1h`, or `"forever"`: this tenant keeps everything, also when the server has `--retention`. A tenant that is not in the file (or has `{}`) has the server's `--retention`; with no `--retention` it keeps everything. So here `acme` keeps 7 days, `globex` everything, and every other tenant 30 days.
- It is a file of the operator, not a route. A lower retention deletes data, and no API key has an admin right: a route would let the key of a tenant (or a key that leaked) delete the tenant's history. No answer to a client holds a value of the file; a tenant that must know its retention is told by its operator.
- The file is read again when it changes (looked at every 2 seconds, as the key file): no restart. The open stores get their new value at once, with no close, and the stores of the tenants with no requests are opened right then (the same round as every hour). A longer value or `"forever"` holds from that moment; what was dropped before does not come back. A shorter value drops at once: the server asks no question. That is why the file takes no value under `1h` (D448): a typing error such as `7s` for `7d` is an error of the file, not the loss of a tenant's data. The log has one line for each change: `tenant settings file changed: 3 tenants with a retention of their own; for 1 tenant the spans go sooner than before.`
- A tenant that is taken out of the file is back at the server's `--retention`. If that is shorter, its older spans go.
- Strict on purpose, so that a typing error never turns "keep a year" into the server's 30 days: an unknown key, a tenant twice, a name that is no tenant id (1 to 64 of `a-z`, `0-9`, `_`, `-`), a wrong time span or a time span under `1h` is an error of the whole file. At the start such a file (or no file) stops the server, before any store opens: `magpie-server: tenant settings <file>: tenant "acme": "retention" "7 days" is not a time span: ...`, exit code 1. At a later read it is logged once, with `The settings from before stay in use.`, and `magpie_tenant_settings_last_reload_ok` is 0 until the file is good.
- Change the file with a new file and a rename (`mv`), as a Kubernetes ConfigMap does. A file that is half written is not JSON and is refused as above, but a rename never shows half a file.
- A tenant of the file with no data gets no folder. A tenant that keeps everything is not opened by the hourly round.
- The time by which a span is gone is as above: at most 1 hour and 10 minutes after it got too old for an open store, about 2 hours and 10 minutes for a tenant with no requests; after a change of the file, the first drop starts within seconds.
- Limits. The value is in the file only, not in the store: a server started without the file uses `--retention` for every tenant, so the old spans of a `"forever"` tenant are then dropped. Keep the flag in every start. One store (`--dir`) has only `--retention`. Not measured: a file with many thousands of tenants (each look reads the whole file).

## Tenants

For a company that keeps the traces of many customers (ANU-34). With `--tenants-dir`, each tenant has its own store, in its own folder: no query can see another tenant's spans, a tenant can be deleted by deleting its folder, and the same trace id in two tenants is two traces.

- With `--auth keys`, the tenant of a request is the tenant of its API key (section "API keys"). A request may also send `x-magpie-tenant`, but only with the key's tenant (else `403`).
- With `--auth trusted-header`, every request names its tenant in the header `x-magpie-tenant` (gRPC: the metadata key `x-magpie-tenant`): OTLP exports, queries and scores. Without it: `400`. The server trusts the header: use this only behind a proxy or an OpenTelemetry Collector that authenticates the caller and sets the header (the Collector's `headers_setter` extension). `--tenants-dir` without `--auth` does not start.
- A server with `--dir` and no keys refuses the header (`400`), so a caller never thinks its data is apart when it is not.
- The tenant is not read from the spans' resource attributes: those come from the client, and one export could then mix tenants.
- A tenant id is 1 to 64 characters of `a-z`, `0-9`, `_` and `-`. Lower case only: on a file system that ignores case (macOS by default), `Acme` and `acme` would be one folder.
- A write (OTLP export, `POST /v1/scores`) makes the tenant's store if it has none. A query of a tenant with no store is a `404`, and no folder is made.
- A tenant's store opens at its first request and closes after `--tenant-idle-secs` without requests. When `--max-open-tenants` stores are open, the one used longest ago closes first; if every open store is in use by a request, the request gets `503` with `Retry-After: 1` (OTLP clients retry). A close commits; with durability `os` or `disk`, what a failed close did not commit is replayed from the write log at the next open.
- Why a limit: an open tenant store holds 8 threads (2 merge threads), and the process has one search pool of up to 8 threads for all stores (ANU-51; in 0.1.0 a store held 13 and one more for each CPU up to 8, 21 with 8 or more CPUs), and about 2 MB of memory with no data, 2 to 15 MB after small writes (up to 0.4.0: about 7 MB, 11 to 25 MB; `bench/tenants`, F222). The Mac of that test allows 6,144 threads per process (`sysctl kern.num_taskthreads`): the 293rd open store failed, and the next commit of an open store failed too. Each tenant store gets a 32 MB writer heap and a 32 MB queue (one store alone gets 256 MB each). By magpiedb's rule (`Options::max_queued_bytes`: 2 to 3 times the queue plus the heap) a store that takes writes then holds about 100 to 130 MB at most; not measured.
- Threads (ANU-88): the server reads the thread limit of its system (macOS `kern.num_taskthreads`; Linux `pids.max` of its cgroup, `RLIMIT_NPROC`, `/proc/sys/kernel/threads-max`) and keeps a reserve of an eighth of it (16 to 512 threads). At its start it writes a `WARNING` line when `--max-open-tenants` x the threads of one store does not fit. Before it opens a store with no room for the threads of one more store it closes the store used longest ago; if every open store is in use, the request gets `503` with `Retry-After: 1` and a text that starts with `THREADS:` (gRPC `UNAVAILABLE`), and no folder is made for a new tenant. An open that the system refuses a thread for all the same gets the same answer. In a container set the pids limit to at least `--max-open-tenants` x 8 + 1,072 (the search pool of 8, the server's own 40, a reserve of 512, and 512 waiting requests): 1,872 for the default of 100; 4,096 leaves room (0.1.0 needs `--max-open-tenants` x 21 + 1,064: 3,164). A pids limit of a Kubernetes pod is not seen from inside the container (cgroup v2): set `--max-open-tenants` by hand then (`docs/guide/operations.md`, "Memory and threads").
- A store whose commit got no thread cannot write (`503`). The next request for its tenant opens the store again when no other request holds it; a query waits up to 1 s for the others to end, a write never waits (it holds one of the 16 write places of all tenants): the writes that were answered OK before are then shown (they are in the write log). Until then its queries answer from its last commit.
- Every `503` over HTTP has `Retry-After: 1`.
- Shutdown closes every tenant store. A store that could not write is opened once more and closed, so its accepted writes are applied; the exit code is 0 when every store closed, and a store that did not is named in the log.

## S3

`--s3 s3://<bucket>/<prefix>` (ANU-67; the design and what stays open: `docs/S3.md`). One store only: not with `--tenants-dir`.

**Tested with MinIO, and once on Amazon S3 from one EC2 machine** with an instance role (2026-12-05, `docs/FINDINGS.md` F95: the S3 test list without its fault tests, a deployment of 20 minutes). The faults of a real service are made on purpose by a test proxy, on MinIO only. Not run: a renewal of a role's keys, ECS and EKS roles, KMS, a versioned bucket, the real error answers of AWS, a load of days. No times were measured.

Keys and region come from the usual AWS variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, also `AWS_SESSION_TOKEN` and the other ways the `object_store` crate knows). Another S3 service: `--s3-endpoint http://127.0.0.1:9000`, or `AWS_ENDPOINT_URL` (then also `AWS_ALLOW_HTTP=true` for `http`). `AWS_ENDPOINT_URL_S3` wins over both, and with `http` it also needs `AWS_ALLOW_HTTP=true`. An `http` endpoint from these variables without `AWS_ALLOW_HTTP=true` stops the start with `S3 request failed (LIST manifest): no answer`.

What is in the bucket: the files of the store as Tantivy writes them (`seg/<writer id>/...`), and one manifest per upload (`manifest/<20 digits>.json`): both indexes at one commit, and where each file is. The highest number is the current one. A file is never changed. With `--s3-ack bucket` also the write log (`cluster/wal/<20 digits>.log`).

### The writer: `--dir` with `--s3`

The store is on the local disk, as without `--s3`: writes, the write log and queries do not wait for the bucket. An uploader thread copies commits to the bucket: the new files first, then the manifest.

- **At most one upload per `--s3-upload-interval`** (default 10 s). Commits that come between two uploads are uploaded as one; files that were made and merged away in between are never uploaded.
- Why 10 s: it is what is lost when the disk is lost (see "What can be lost"), and it bounds the requests: at most 8,640 manifests per day when writes never stop (arithmetic), plus the new files (`docs/S3.md`, section 5). A shorter time loses less and costs more requests. Not measured on real S3.
- An idle writer makes a manifest every half of `--s3-lease`, so that its lease stays fresh (default: every 30 s).
- When the server stops (SIGINT, SIGTERM), it closes the store and uploads the last commit. It says `the last commit is in the bucket (manifest N)`. If that upload fails, it says so and ends with an error: the commit is on the local disk, and the next start on the same folder uploads it.
- An upload that fails (the network, the service) is tried again about every second. Writes are still accepted: they are on the local disk. `GET /v1/storage` shows `lastError`, and how far the bucket is behind: `walSeq` against `localWalSeq`, and `notUploadedForMs`. Nothing limits how far that can go while the bucket cannot be reached: the upload interval is how often a healthy writer uploads, not a limit on what can be lost.
- The log has one line when the uploads begin to fail, one for each new kind of failure, a reminder every 10 minutes (`still failing: for 20m 0s, 1201 tries`), and one line when an upload works again. A read-only server that cannot load the newest manifest does the same.
- Commits that wait for an upload do not pile up: only the newest one waits, and the files of the ones before it are closed (F88).
- **A lost answer is not an upload** (F88, `docs/S3.md` section 6). When the service made a manifest and its answer was lost (a timeout, a broken connection, a `500`), the writer sends the same manifest again, and reads what the bucket holds under that number. `manifest` and `walSeq` of the status, and the line `the last commit is in the bucket`, never say more than the bucket holds.
- **An answer that does not come costs about 2 s, not 30** (since 0.2.0; `docs/S3.md`, "A small request waits 2 s"). A small request (a list, a manifest, a file of at most 512 KiB, a block of a read-only server) is sent again after 2 s on a new connection, then after 4, 8 and 16 s more, as AWS advises. A larger file keeps the 30 s. A service that answers slowly still works, and each of its requests costs more time.
- An error of the S3 service is shown as what was done, the kind of the error, the HTTP status and the service's error code: `S3 request failed (PUT manifest): an error answer, HTTP 503 SlowDown, after 10 retries`. Never the URL of the request, the body of the answer or a key id.

### An answer after the bucket: `--s3-ack bucket`

Since 0.5.0. The design and its rules: `docs/S3.md`, "An answer after the bucket".

`--s3-ack disk` (the default) answers a write when it is on the local disk. When that disk is lost, the writes since the last upload are lost with it.

`--s3-ack bucket` answers a write only when it is in the bucket. When the disk is lost, start a server with an empty `--dir` on the same bucket: it has every write that was answered.

```sh
magpie-server --dir traces --s3 s3://my-bucket/traces --s3-ack bucket
```

What changes with it:

- **A write waits for one request to the bucket.** The server collects the writes of 250 ms and sends them as one log object: at most about 4 objects a second, whatever the number of clients.
- **Many clients at once.** 256 writes run at one moment and 1024 wait. At most 16 of the running ones hold a body above 1 MiB, so the memory stays bounded.
- **The bucket is slow or away.** A write that waits longer than 8 s gets `503` with `BUCKET_SLOW` (gRPC `UNAVAILABLE`), and an OTLP client sends it again. Queries go on.
- **A `503` is not "not saved".** The write can still get into the bucket. Send it again with the same ids: a span with the same trace id and span id is stored once.
- **A delete or a purge** (`POST /v1/traces/delete`, `POST /v1/purge`) is answered when an uploaded manifest holds it. So it can take one `--s3-upload-interval`. After 120 s it gets a `503`: the store of this server did it, and the bucket has it later.
- **A stop** waits at most 10 s for a bucket that does not take the last writes, then ends with an error. None of those writes was answered.
- **A server that was replaced ends**, with exit code 3, within a second of the refusal. It does not live on as a server that refuses every write.

What it needs:

- One store with `--s3` and `--dir`. The start refuses it with `--tenants-dir`, `--read-only`, `--durability none` or no `--s3`.
- No lifecycle rule of the bucket that deletes or moves objects under `<prefix>/cluster/`. The server reads the rules at its start and refuses one that can.
- The right `s3:GetLifecycleConfiguration` on the bucket, for that check. Without the right, look at the rules yourself and give `--s3-no-lifecycle-rule`.

**Turn it on** for a store that has a bucket: stop the server, start it with the flag. The start uploads what only the disk has, then answers from the bucket.

**Turn it off:** start once with `--s3-ack disk`. That start puts every write of the log into the store and into a manifest before it takes requests, and deletes the records from the log.

**The folder without its bucket.** A folder that was used with `--s3-ack bucket` does not start without `--s3`, and `magpie-server import` refuses it: after a power cut the bucket can hold answered writes that the folder lacks. Start it once with `--s3 ... --s3-ack disk` first.

**An older release on this bucket** (0.4.0 or before) does not know the log. It refuses the bucket, as a writer and as a read-only server: `manifest N has format "magpie-s3-2", this build reads "magpie-s3-1"`. So update the read-only servers before you turn the option on. After a start with `--s3-ack disk` the older release works again.

### The folder and the bucket: who wins

When a writer starts, it compares its `--dir` with the bucket. The folder remembers its bucket in the file `s3-writer.json`.

| the folder | the bucket | what happens |
|---|---|---|
| empty, or not there | no store | A new store. |
| a store | no store | The folder's store is uploaded (the first upload is done before the server takes requests). |
| empty, or not there | a store | **The store is downloaded** from the newest manifest. Then the server goes on as the writer. |
| a store that made the newest manifest | the same store | The server goes on. The folder has the same commits, or newer ones (for example after a crash): they are uploaded. No lease to wait for: the folder holds it. |
| a store that made the newest manifest, but its last commit is older | newer | The disk was put back to an older state, from the same run of the writer. Since 0.2.0 the folder **catches up** (below) when it holds no write of its own. Else: **refused**. |
| a store that this bucket never saw | a store | **Refused.** |
| a store of this bucket | another writer wrote since | Since 0.2.0 the folder **catches up** (below) when it holds no write of its own. Else: **refused**, the folder and the bucket hold different writes. |
| a store of an older format that this build upgrades | the same store, or no store | Since 0.2.0: **refused** before anything is written, with the commands. With `--upgrade auto`: upgraded first, then the new files are uploaded (section "Upgrade a store in place"). |
| empty, or not there | a store of an older format that this build upgrades | Since 0.2.0: **refused** before anything is written. With `--upgrade auto`: downloaded, upgraded, then the bucket is claimed. |
| a store of any other format version, or any folder | any store, or a store of any other format version | **Refused** before anything is written: no note, no download, no manifest. |

A read-only server that meets a manifest of another format version keeps the manifest it shows and says why in `GET /v1/storage` (`refused`).

Each start of a writer is a new writer (a new epoch). So a copy of a stopped folder, put back after the writer started again and uploaded, is behind another writer (epoch N): it catches up (below), and 0.1.0 refuses it.

**A folder that is behind catches up** (since 0.2.0, ANU-145; `docs/S3.md`, "A folder that is behind catches up"). When every write of the folder is in the bucket, the server waits for the lease as with an empty folder, downloads only the files that are missing, and goes on as the writer: `... was behind s3://... and held no write that the bucket does not have: it caught up to manifest N (3 of 42 files were downloaded, 1.2 MB)`. It is refused, with no byte changed and with the reason (`cannot catch up: ...`), when the folder has a commit or a record of its write log after its last write in the bucket, when its note is of an older release (nobody can say then), or when the old files of an upgrade are still there.

A refusal says what to do. The rule behind it: the server never picks a loser by itself. To go on from the bucket, give an empty `--dir` (move the old folder away; a server without `--s3` can still read it and export from it). To keep the folder's store, upload it to a prefix that has no store. `--s3-take-over` does not change these rules: it is only about the lease.

A second server process on the same folder is refused (`s3-writer.lock`). A download that did not finish (the server was stopped in it, or its start was refused after it) goes on at the next start, with the files that are not there yet.

A start-up check: the server makes a test object twice with `If-None-Match: *`. If the service does not refuse the second one, the server does not start: without that refusal two writers could overwrite each other. When an answer of the check is lost, the server reads the test object to learn which create the service took (F88); the test object is deleted on every way out.

The prefix: any text up to 800 bytes whose parts (between slashes) are not empty, not `.` or `..`, and hold no control character. The keys in the bucket are exactly `<prefix>/manifest/...`, `<prefix>/seg/...` and `<prefix>/probe/...`, also for a prefix with `%`, a space or letters that are not ASCII (F88). Another prefix is refused at the start. A directory bucket (S3 Express One Zone) is refused too.

### One writer

Only one server may write to a prefix. Two things make sure:

- **The manifest number.** A manifest is made with `If-None-Match: *`: the bucket refuses a number that exists. So a writer is stopped at the point where a new manifest would become visible to readers. (That the service refuses the second create was checked on MinIO, and on Amazon S3 by every writer start of the EC2 run, F95.) A writer that starts takes the store by making the next number, with the same content and the next *writer epoch*. The writer that was there before then fails at its next upload: it is **fenced**.
- **The lease.** A writer on an empty folder does not start while the newest manifest is younger than its writer's lease (`--s3-lease`, default 60 s): that writer may be alive. Wait for the lease to end, or start with `--s3-take-over`. A clean stop does not end the lease: after the old writer printed `the last commit is in the bucket`, `--s3-take-over` loses nothing.

Two servers that start at the same moment, also with `--s3-take-over`: one gets the store. The other one stops and claims nothing: with `--s3-take-over` it says `another writer took the store during this start`, without it `another writer may hold` the store. If it must be the writer, stop the first one, then start it again. Do not leave `--s3-take-over` in a service that starts again by itself (systemd, Kubernetes): each new start of the server that lost takes the store from the one that won.

A fenced server:

- answers every write (`POST /v1/traces`, gRPC export, scores, delete, purge) with `503` and `fenced: another writer (epoch N) took s3://... with manifest M. ...` (gRPC: `UNAVAILABLE`). OTLP clients try again on 503: put the writers behind one address that points at the live one.
- still answers queries, from its local store.
- uploads nothing more, and deletes nothing in the bucket.
- ends with an error when it is stopped. Its folder is refused as a writer from then on (the table above).

Why 60 s: an idle writer renews every 30 s, so one failed renewal does not lose the lease; and after a writer's machine is lost, a new writer can start one minute later with no flag. The lease is compared with this machine's clock and the bucket's time of the manifest: clocks that are wrong by more than the lease break the lease check. They do not break the fencing, which needs no clock.

### A read-only server: `--s3 --read-only --cache-dir`

It answers the query API from the bucket. It needs no `--dir`, and it can run on another machine than the writer. Any number of them can run.

- It reads the files in blocks (`--cache-block-kb`, default 256 KB) and keeps the blocks in `--cache-dir`, at most `--cache-mb` megabytes (default 1024). When the cache is full, the block that was used longest ago is deleted. A cache dir can be used again after a restart, for the same bucket and block size.
- Every `--s3-refresh` (default 5 s) it looks for a newer manifest and moves to it. So its answers are behind the writer by up to the writer's upload interval plus this time. Each answer is from one commit of the writer, never from two.
- A list goes on from its cursor after the server moved to a newer manifest, as on a writer: a cursor is a place in the order, not a copy of the data (section "Query API").
- The writer deletes old files (below). A read-only server that did not refresh for longer than the writer's `--s3-gc-grace` can meet a file that is gone. The query then loads the newest manifest and runs once more. Keep `--s3-refresh` at most half of the grace time. An export (`POST /v1/export`) that meets a missing file after its first chunk ends early, like any export that fails (section "Query API").
- Writes are refused: `405` and `this server is read-only: ...` (gRPC: `FAILED_PRECONDITION`).
- When the bucket cannot be reached, queries answer from the cache. A query that needs a block that is not in the cache fails: `500` with `S3 request failed (GET seg): could not connect, after 10 retries`, or an export that ends early. It works again when the bucket is back, with no restart.
- It starts only when the bucket has a manifest.

#### A full local copy: `--copy-dir`

Since 0.2.0 (ANU-145; `docs/S3.md`, "A read-only server with a full local copy"). `magpie-server --s3 s3://my-bucket/traces --read-only --cache-dir cache --copy-dir copy` keeps the whole store on the disk of the read-only server too. Off by default.

- It answers at once, with blocks from the bucket as without the flag, and downloads the copy in the background (4 files at a time). When the copy is whole, every question runs on it and sends no request. The log says `the copy in ... is whole (manifest N, ... bytes): questions run on the local disk now`.
- Each refresh that finds a newer manifest starts a download of the files that are missing. The questions then move to the new state whole: each answer is from one commit, and never from an older one than the answer before.
- A restart goes on from what the folder has. The start itself needs the bucket.
- The disk needs room for the whole store, and for the old and the new files until the new state is complete (a merge of the whole store: nearly twice). `--min-free-mb` stays free. With too little room the bucket goes on answering; `lastError` of the status says how many bytes the copy needs and how many are free, and the server tries again, at the latest after 60 s.
- While the bucket cannot be reached every question still works; the answers get older (`ageMs`).
- A copy whose state is older than a quarter of the writer's `--s3-gc-grace` (at most 5 minutes) gives the questions back to the bucket, until it is there again. A copy that is one step behind a writer that uploads all the time goes on answering.
- A question that cannot read a file of the copy runs on the bucket. The server then reads every file of the copy against its checksums (at most once an hour) and downloads the bad ones again. Wrong bytes that no question fails on are not found.
- The folder: empty, or the copy of an earlier run of this bucket. One server per folder. A folder with anything else is refused at the start. A copy of a store of another format version is emptied and filled again: the bucket has all of it.
- Tested on MinIO, not on Amazon S3. Not timed. The requests and the bytes of the first question of 8 kinds, with and without the copy: `docs/FINDINGS.md` F169.

### Cleanup

The writer deletes what no reader can need, every `--s3-gc-interval` (default 10 min), right after an upload:

- A manifest is kept while it is the newest, and for `--s3-gc-grace` (default 30 min) after the next one was made. So a reader has the grace time to move on from a manifest.
- A file under `seg/` is deleted when no kept manifest names it and it is older than the grace time. This also removes what a crashed or fenced writer uploaded and never put in a manifest.
- The newest manifest and its files are never deleted.

### What can be lost

- **The writer's disk is lost** (or its folder is deleted), with `--s3-ack bucket`: no write that was answered is lost. Start a server with an empty `--dir` on the bucket.
- **The writer's disk is lost, with the default `--s3-ack disk`**: the writes that the server accepted after its last manifest are lost, because the write log is on the local disk only. That is up to about 10 s of writes, plus the time of one upload, plus the 0.5 s to the next commit. `GET /v1/storage` shows `walSeq`: the last write that is in the bucket.
- **The writer's process dies and its disk is there**: nothing is lost (`--durability os` or `disk`). Start the server on the same folder: the write log is replayed, and the rest is uploaded.
- **A writer is fenced**, with `--s3-ack bucket`: nothing. It answers no write after the new writer has started.
- **A writer is fenced**, with `--s3-ack disk`: the writes it accepted between the take-over and its next upload try are in its local folder only. They are not in the store. A server without `--s3` on that folder can read and export them.

### `GET /v1/storage`

Where the store is and what the uploader or the reader did. Right: read. Every answer also has `spans` and `traces` (counts of the store) and `diskBytes` (the bytes of the store's files; on a read-only server: of the files of the manifest it shows), D231.

- A local store: `{"mode": "local", "spans": .., "traces": .., "diskBytes": ..}`.
- A server in a program that gave it a write door (section "Use it as a library"): also `writeDoor`, `{"open": true, "reason": null}`, or `false` and the reason while it refuses writes.
- A writer: `mode: "s3-writer"`, `url`, `writerEpoch`, `writerId`, `manifest` and `walSeq` (the newest manifest of this writer that IS in the bucket, and the last write in it), `localWalSeq` (the last write of the newest commit on the disk), `notUploadedForMs` (how long the oldest commit that is not in the bucket has waited; `null`: the bucket has every commit), `lastManifestAgeMs` (how long ago the writer last knew its newest manifest to be in the bucket; above the lease, another writer may start), `uploads`, `leaseRenewals`, `uploadedFiles`, `uploadedBytes`, `gc` (`runs`, `deletedFiles`, `deletedManifests`), `fenced` (`null`, or why), `lastError`, `ack`, `log`, `wire`.
- `ack` (writer, since 0.5.0): `disk` or `bucket`, when a write is answered (`--s3-ack`).
- `log` (writer, since 0.5.0): the write log in the bucket; `null` with `--s3-ack disk`. `state` is `starting`, `ok`, `retrying` (the bucket does not take the writes: they wait) or `failed` (the server ends). `waitingMs`: how long the object on its way has waited; `null`: none is. `lastError`: why, while it is not `ok`. `lastObject` and `lastRecord`: the last ones in the bucket. Counts since the start: `objects`, `records`, `bytes`, `sentAgain` (tries after no clear answer) and `readBack` (answers that were lost, and the object was there).
- `wire` (writer and read-only server): every request to the S3 service, each try counted, by the kinds that the price list of S3 knows: `get`, `head`, `list` (each page), `put`, `multipartParts`, `multipartCalls` (the start and the end of a multipart upload), `deleteBatches`, `delete`, `other`, and `failed` (of all of them: no answer, or a status of 400 or above). A writer prints it when it stops.
- A read-only server: `mode: "s3-reader"`, `url`, `manifest` and `walSeq` (the manifest that queries see now, and the last write in it), `writerEpoch`, `refreshes`, `requests` (GET and LIST requests to the bucket), `fetchedBytes`, `notFound` (requests for a file that was deleted), `retries` (queries that ran again), `cache`: `bytes` (in the cache dir now), `limitBytes`, `blocks`, `evicted`, `blockBytes`, `hits` (blocks that a read took from the cache dir) and `misses` (blocks it had to fetch); `lastRefreshAgeMs` (how long ago a look for a newer manifest last worked) and `lastRefreshError` (why the last one failed; `null` when it worked): while a look fails, the server answers from the manifest it has; `refreshTooSlow` (`null`, or why `--s3-refresh` is too long for the grace time of the writer that holds the store now); `copy` (`null` with no `--copy-dir`): `answers` (questions run on the full copy; `false`: on the bucket), `manifest` (the one that the folder holds whole, `null`: none yet), `ageMs` (how long ago a look at the bucket found that the copy holds the newest state), `targetManifest`, `targetBytes` and `bytes` (the manifest that the copy goes to or holds, the bytes of its files, and how many of them are here), `syncs`, `errors`, `fetchedFiles` and `fetchedBytes` (since the start), `lastError` (why the last try failed, `null` when it worked).

To see what a query costs: read the route before and after it. `results/s3-cold-queries-minio.json` has these counts for 10 queries on a new read-only server (a small store on a localhost MinIO: counts, no times).

### Limits of S3

- Run on Amazon S3 in one region (`docs/FINDINGS.md` F94 and F95: the test list, and one EC2 deployment with an instance role). Not measured: request counts per day, cost per day, memory, other regions. What to set up on AWS, the least IAM policy, and what is not supported (directory buckets, Object Lock, access points, a profile or SSO login without exported keys, lifecycle rules that expire current objects): `docs/S3.md`, section 7.
- `--s3-refresh` of a read-only server above half of the writer's `--s3-gc-grace`: the server does not start (the manifest names the writer's grace time; a manifest of a build before F88 does not, and is not checked).
- One file of the store can be at most about 97.6 GiB: 10,000 parts of 10 MiB (`docs/S3.md`, section 7).
- In a bucket with versioning, the cleanup's deletes leave the old versions (`docs/S3.md`, section 7).
- One store per server. `--tenants-dir` with `--s3` is refused: it needs a list of the tenants in the bucket, one cache limit for all tenants, and uploads that do not take one thread per open store. Not built.
- With `--s3-ack disk`, the write log is not in the bucket (see "What can be lost").
- With `--s3-ack bucket`, one object of the log goes to the bucket at a time: the rate of writes is bounded by the time of a request. Send more spans in one request to get more through.
- The S3 service must refuse a second create (`If-None-Match: *` on PUT). AWS S3 does since August 2024. The server checks it at start.
- The first upload of a store that is already large (the first row of the table with a store in the folder) is done before the server takes requests.
- The cleanup lists every object of the prefix each time it runs, in the uploader's thread. With very many objects the next upload waits for it.
- A read-only server keeps the word lists of the text fields in memory for every part of the index it has opened (`docs/S3.md`, core change 7). How much: not measured.
- Each refresh of a read-only server is one LIST request: 17,280 per day at the default (arithmetic).
- `--retention` on a writer drops old spans as without `--s3`, and the drop is uploaded like any commit. Not tested with `--s3`.
- `magpie-server import` writes to a local folder. To import into a store in a bucket: stop the writer, import into its folder, start it again. After `--s3-ack bucket`: start it once with `--s3-ack disk` before the stop.

## API keys

`--auth keys --keys-file keys.jsonl` (ANU-52, `src/auth.rs`). Every request needs a key, except `GET /healthz` and the files of the viewer (`/`, `/ui/...`), which hold no data, and the routes of the MCP browser login (`/.well-known/oauth-*`, `/oauth/*`, only with `--public-url`: public, as OAuth needs; section "MCP").

- Send it as `Authorization: Bearer <key>` (HTTP), or as the gRPC metadata `authorization: Bearer <key>`. The OpenTelemetry SDKs send it from `OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20<key>"`.
- A key belongs to one tenant and has the right `read` (queries: search, count, find, aggregate, get a trace, its span list, one span, get scores, sums of scores, the two exports, MCP at `/mcp`, `GET /v1/version`, `GET /v1/openapi.json`), `write` (OTLP exports, `POST /v1/scores`, `POST /v1/traces/delete`, `POST /v1/purge`), or both. An app that only sends traces needs `write`; a dashboard needs `read`.
- No key, a key that is not in the file, or not `Bearer <key>`: `401` with `WWW-Authenticate: Bearer`. A key without the right: `403`. An `x-magpie-tenant` header that is not the key's tenant: `403`, and nothing is read or written. A key never decides more than its own tenant's store. A client that sends its whole body before it reads the answer still gets the `401` or `403`: the server reads the rest of the body and drops it (section "Slow clients", D424).
- A server with one store (`--dir`) takes keys of tenant `default` only (or lines with no `tenant`), so nobody thinks their data is apart. Keys are optional there.
- A wrong method on a path of the API is `405` with `Allow`, as without keys, before the key is looked at (D-ur-4).
- A new HTTP route must be listed with its right in `ROUTES` in `src/auth.rs`. With keys, a route that is not listed gets `500` and does not run.

Make a key:

```sh
magpie-server keygen --tenant acme --rights read,write >> keys.jsonl
```

The line for the key file goes to stdout, the key to stderr. The key is shown only then: the file holds its SHA-256, not the key.

Since 0.2.0, `--keys-file keys.jsonl` in place of `>> keys.jsonl` writes the file itself (D590), and the key alone goes to stdout. A new file has mode 600. An old one keeps its mode, its owner and every line. The new text is written to a file next to it, flushed and put in its place, so a running server never reads half a file. A file that is no key file is refused and stays as it is. With `>>` and a first key in a new file, the mode is what your `umask` says: `chmod 600 keys.jsonl`.

The key is `mgp_` and 64 hex characters (32 random bytes from the system). A plain SHA-256 is enough because the key is random, not a password a person picks; a slow password hash would only make every request slower.

The key file is JSON Lines, one key per line. Blank lines and lines that start with `#` are skipped. Unknown fields, a bad `sha256`, an empty `rights`, a bad tenant id or the same key twice: the file is refused.

```
# acme: the app (write) and the dashboard (read)
{"tenant": "acme", "rights": ["write"], "sha256": "9a50b5a236e7c2a838b141df067c764d2a30a5622c1f1d184355f8e0b28e9ec6"}
{"tenant": "acme", "rights": ["read"], "sha256": "..."}
```

- The server reads the file every 2 s. A new line works, and a removed line stops working, within about 2 s, with no restart. A file that cannot be read or has a bad line is reported once on stderr, and the keys from before stay in use. At start, a bad file stops the server.
- Each request compares the hash of its key with every hash in the file, each in constant time, so the time of a request says nothing about how close a guess was. The work grows with the number of keys; not measured.
- The server never logs keys, and no error message holds one.
- JSON, not TOML: the server reads JSON already (no new crate), and a new key is one line that `>>` appends.
- An end date (ANU-104): `"expires": "2027-01-31"` (00:00 UTC of that day) or an RFC 3339 time (`"2027-01-31T18:00:00+05:30"`). From that moment the key gets `401` with `this API key expired at <time>: make a new key (magpie-server keygen) and put its line in the key file`; one millisecond before, it works. A line with no `expires` never ends, so old key files work as before. `magpie-server keygen --expires 2027-01-31` writes the field. A bad date refuses the file, as any bad line. The start message and the reload line count the keys that have ended (`3 (1 expired) in <file>`; `key file changed, 3 keys (1 expired)`). An ended key is refused before its rights are looked at, so the answer says why (`auth.rs` `a_key_is_refused_from_its_end_on`, `tests/auth.rs`).
- `Basic` (ANU-98, D391): on `POST /v1/traces` and `POST /api/public/otel/v1/traces` only, `Authorization: Basic base64(user:key)` is read as `Bearer key`: the password is the key, the user name is not looked at. It is the same check (the same hashes, rights, tenant, end date), so a key that `Bearer` refuses is refused. The Langfuse SDK sends its public and secret key this way: the secret key is a Magpie key. Every other route (queries, MCP, scores, deletes, logs, metrics, gRPC) reads `Bearer` only, and a `401` always says `Bearer`.
- With no keys, on an address that is not loopback (for example `--http-addr 0.0.0.0:4318`), the server prints a `WARNING:` line after its start message: anyone who can reach it can read every prompt and write traces; the fix is in the line (`--auth keys --keys-file keys.jsonl`, or `127.0.0.1` behind a proxy that authenticates). The same with `--auth trusted-header`. It does not stop the start: a private network or a firewall can be the guard.

## TLS

`--tls-cert cert.pem --tls-key key.pem` turns on TLS on both ports (`src/tls.rs`): rustls with the ring crypto provider, TLS 1.2 and 1.3. The certificate file holds the chain (the server's certificate first); the key file holds one private key (PEM; rustls reads PKCS#8, PKCS#1 and SEC1; the tests use an RSA key in PKCS#8). When the key does not match the first certificate (a wrong key, or the CA first in the file), the server does not start: `TLS: keys may not be consistent: KeyMismatch`. The HTTP port then speaks HTTPS only (HTTP/1.1): a plain `http://` request fails (curl: `Received HTTP/0.9 when not allowed`), and the server logs `InvalidContentType`. The gRPC port speaks gRPC over TLS (HTTP/2, ALPN `h2`). A client that does not finish its TLS handshake in 10 s is dropped. No client certificates (mTLS).

Why in the server and not only behind a proxy: an API key sent without TLS can be read on the network, and one binary with keys and TLS is a complete setup. rustls, tokio-rustls and ring were already in `Cargo.lock` (magpie-s3's HTTP client uses them), so `Cargo.lock` has no new crate. A proxy that ends TLS (nginx, Caddy, a cloud load balancer) still works: run the server without `--tls-*` on a private address behind it, and pass the `authorization` header through. For gRPC through a proxy, the proxy must speak HTTP/2 to the server (for example nginx `grpc_pass grpc://...`).

A changed certificate needs a restart.

The dates of the certificate (D-ur-5). At start the server reads `notBefore` and `notAfter` of every certificate in `--tls-cert` and prints the end of the server's own certificate, the first of the file (`TLS certificate cert.pem: valid until 2027-03-01T12:00:00Z`). When that one is not valid now, the server does not start (exit code 1, the dates in UTC): every client would refuse it and drop its spans. Another certificate of the file (an intermediate) that is not valid now, ends soon or cannot be read is a warning that names its place, at start and once a day: `WARNING: certificate 3 of 3 in cert.pem expired at ...: a client that needs it to trust the chain refuses the chain`. It never stops the start: a file can keep an old cross-signed copy of an intermediate after that copy has expired, and clients that find the chain through the valid copy connect. When the end is less than 30 days away (or less than a third of the certificate's whole time, for a certificate of under 90 days), the server warns at start, and once a day while it runs; after the end, an error line every hour. A failed TLS handshake is logged on stderr: the first one at once, then at most one line a minute per port with their count and the last reason (for example `received fatal alert: CertificateExpired` or `UnknownCA` from the client). A connection that closes before its handshake (a TCP health check) is not counted; the client's address is not logged.

Test certificates: `e2e/run.mjs` and `tests/auth.rs` make a test CA and a server certificate for `localhost` and `127.0.0.1` with the `openssl` command. A rustls client (`magpie-server doctor` is one) refuses a server certificate that says it is a CA (`CaUsedAsEndEntity`, rustls-webpki `verify_cert.rs`), and `openssl req -x509` of OpenSSL 3 or newer makes CA certificates (the LibreSSL `openssl` of macOS does not): so the tests sign a server certificate with `basicConstraints=CA:FALSE` with their CA.

## GenAI events in logs

Some instrumentations send the prompt and the answer as OTLP log events, not on the span: `opentelemetry-instrumentation-openai-v2` 2.3b0 and older with `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true` send `gen_ai.user.message`, `gen_ai.choice` and the like; 2.4b0 (with `opentelemetry-util-genai` 1.1b0; it does not start with 1.2b0 or newer) with `event_only` sends one `gen_ai.client.inference.operation.details`. With 2.4b0, `true` sends no text; `span_only` puts it on the span. `POST /v1/logs` (and its gRPC service) keeps them (`src/logs.rs`, D385 to 5 in `docs/PLAN.md`):

- The GenAI events of one span in one request become ONE span of their own: `kind` and `name` `gen_ai.events`, a child of the span they name, in its trace, with the events as its span events, so `input` and `output` come from the same mapping as span events. It has no model, tokens or cost (they stay on the model call). Its id is a hash of the events: a request sent again replaces it and makes no copy.
- The stored span is never read or changed, so the order does not matter: the logs first, the span first, or the span committed long before.
- A record is a GenAI event when its event name (the field, else the attribute `event.name`) starts with `gen_ai.`. It needs a valid trace id and span id and a time. Every other record is counted in `rejectedLogRecords` with its reason in `errorMessage`; nothing of it is stored.
- `gen_ai.evaluation.result` becomes a score of its span: `name` from `gen_ai.evaluation.name`, `value` from `gen_ai.evaluation.score.value`, `label`, `comment` from `gen_ai.evaluation.explanation`, `author` the scope name.
- Masking (`--mask`) runs on this text as on any span. Search with `"not": {"kind": "gen_ai.events"}` to leave these spans out of a count.
- Not read: `gen_ai.input.messages_ref` and the other `_ref` attributes (a link to text kept elsewhere, for example in S3). The server does not fetch a URL a client names.

## Mapping: OpenTelemetry span -> Magpie span

`src/genai.rs`, `MAPPING_VERSION = 4` (2: usage and cost; spans stored with mapping 1 have no cached or reasoning tokens, no time to first token and no cost. 3: the text of four agent frameworks, see the table after this one; spans stored with mapping 2 keep that text only in their attributes or events, so it is not in their `input` or `output`. 4: the names of the Langfuse SDK, `langfuse.*`, and the own cost of a span: `magpie.cost`, and a cost attribute on a tool or retrieval span; spans stored with mapping 3 keep them only in their attributes; and the arguments and the result of a tool keep every key, see "What the text of a span keeps": mapping 3 and older lost some, such as the `id` of `{"id": "orchard", "value": "Mumbai"}`, and they are not on the stored span). It follows the OpenTelemetry GenAI semantic conventions, `open-telemetry/semantic-conventions-genai` release v0.1.0 (2026-11-21). These are still marked "Development", so the mapping has its own version, and every stored span has `magpie.mapping: 4` in its attributes. It also reads older GenAI names, a few clear names of the Vercel AI SDK and OpenInference, and the names where four agent frameworks keep their text (the table after this one). The first name found wins.

| Magpie field | taken from |
|---|---|
| `traceId`, `spanId`, `parentSpanId` | the OTLP ids, as lowercase hex. An all-zero parent is no parent. |
| `startedAt`, `endedAt` | the OTLP times, ns -> ms (rounded down). End time 0: still running (`endedAt` null). |
| `name` | the span name |
| `kind` | `gen_ai.operation.name`: `chat`, `generate_content`, `text_completion`, `realtime_inference` -> `model_generation`; `execute_tool` -> `tool_call`; `invoke_agent` -> `agent_run`; other operations as they are (`embeddings`, `retrieval`, `invoke_workflow`, ...). Without it: the first word of the span name if it is `chat`, `generate_content`, `text_completion`, `realtime_inference`, `execute_tool` or `invoke_agent` (not another word: `embeddings e` is `internal`, so its tokens are not read); else OpenInference `openinference.span.kind` (`LLM`, `TOOL`, `AGENT`, `EMBEDDING`, else lowercase); else Vercel `ai.operationId` (`*.doGenerate`, `*.doStream` -> `model_generation`, `*.doEmbed` -> `embeddings`, `ai.toolCall` -> `tool_call`, else the id); else the OTel span kind (`internal`, `server`, `client`, `producer`, `consumer`). |
| `model` | `gen_ai.response.model`, `gen_ai.request.model`, `llm.model_name`, `ai.response.model`, `ai.model.id` |
| `inputTokens` | only for `model_generation` and `embeddings` spans: `gen_ai.usage.input_tokens`, `gen_ai.usage.prompt_tokens`, `llm.token_count.prompt`, `ai.usage.inputTokens`, `ai.usage.promptTokens`, `ai.usage.tokens` |
| `outputTokens` | same rule: `gen_ai.usage.output_tokens`, `gen_ai.usage.completion_tokens`, `llm.token_count.completion`, `ai.usage.outputTokens`, `ai.usage.completionTokens` |
| `cacheReadTokens` | same rule: `gen_ai.usage.cache_read.input_tokens` (semconv 1.40 and later), `gen_ai.usage.cache_read_input_tokens` (OpenLLMetry), `llm.token_count.prompt_details.cache_read` (OpenInference), `ai.usage.inputTokenDetails.cacheReadTokens`, `ai.usage.cachedInputTokens` (Vercel AI SDK) |
| `cacheWriteTokens` | same rule: `gen_ai.usage.cache_write.input_tokens` (GenAI conventions v0.1.0), `gen_ai.usage.cache_creation.input_tokens` (semconv 1.40 and 1.41), `gen_ai.usage.cache_creation_input_tokens` (OpenLLMetry), `llm.token_count.prompt_details.cache_write`, `ai.usage.inputTokenDetails.cacheWriteTokens` |
| `reasoningTokens` | same rule: `gen_ai.usage.reasoning.output_tokens` (semconv 1.41 and later), `gen_ai.usage.reasoning_tokens` (OpenLLMetry), `llm.token_count.completion_details.reasoning`, `ai.usage.outputTokenDetails.reasoningTokens`, `ai.usage.reasoningTokens` |
| `timeToFirstTokenMs` | same rule: `gen_ai.response.time_to_first_chunk` (seconds, semconv 1.41 and later) x 1000; `ai.response.msToFirstChunk`, `ai.stream.msToFirstChunk` (ms) on the span or on its `ai.stream.firstChunk` event. Rounded to whole ms. Not read (they stay in the attributes): AI SDK 7's `gen_ai.client.operation.time_to_first_chunk`, Claude Code's `ttft_ms`. |
| `cost`, `inputCost`, `outputCost` | same rule, US dollars: `gen_ai.usage.cost` or `llm.cost.total`; `llm.cost.prompt`; `llm.cost.completion`. The GenAI conventions have no cost attribute. With no cost: `--prices` (see "Cost"). A value that is not a number from 0 to 1.8e10 stays in the attributes. |
| `input` | `gen_ai.system_instructions` + (`gen_ai.input.messages`, `pydantic_ai.all_messages` or `mastra.<type>.input`); else `gen_ai.tool.call.arguments`, `gen_ai.retrieval.query.text`, `gen_ai.prompt`, `ai.prompt.messages`, `ai.prompt`, `ai.toolCall.args`, `ai.toolCall.input`, `input.value`, `user_prompt`, `tool_input`, `full_command`; else OpenLLMetry `gen_ai.prompt.N.*`; else span events: `gen_ai.client.inference.operation.details`, `gen_ai.content.prompt`, `gen_ai.{system,user,assistant,tool}.message`, the LlamaIndex start events; else Claude Code `new_context`. The names of agent frameworks: the next table. |
| `output` | `gen_ai.output.messages`; else `gen_ai.tool.call.result`, `gen_ai.completion`, `ai.response.text`, `ai.response.object`, `ai.toolCall.result`, `ai.toolCall.output`, `ai.response.toolCalls`, `output.value`, `response.model_output`, `final_result`; else `mastra.<type>.output`; else `gen_ai.completion.N.*`; else events `gen_ai.client.inference.operation.details`, `gen_ai.content.completion`, `gen_ai.choice`, the LlamaIndex end events, Claude Code `tool.output`; else Claude Code `new_context` of a tool |
| `userId` | span `user.id`, `enduser.id`, `ai.telemetry.metadata.userId` (AI SDK 5 and 6); else the same on the resource. A resource value that loses to a span value is not kept. Not read: LangChain's `langsmith.metadata.user_id`, AI SDK 7's `ai.settings.context.userId` (how to set the ids: "From an agent framework"). |
| `sessionId` | span `session.id`, `gen_ai.conversation.id`, `ai.telemetry.metadata.sessionId` (AI SDK 5 and 6); else the same on the resource. Not read: LangChain's `langsmith.metadata.session_id` and `thread_id`, AI SDK 7's `ai.settings.context.sessionId`. |
| `service` | resource `service.name` |
| `environment` | resource `deployment.environment.name`, `deployment.environment` |
| `status`, `error` | status `ERROR` -> `error`, with the status message, else the first exception event (`exception.type: exception.message`), else `error.type`. Status unset with an exception event: `error` is set (the span counts as failed). Status `OK`: no error. |
| `attributes` | every span attribute not used above, with its OTel key; resource attributes not used above under `resource`; `otel.scope.name`, `otel.scope.version`; `magpie.mapping`. `gen_ai.operation.name` and `gen_ai.request.model` (when the response model is used) stay. |
| `events` | every span event: `{"name", "time" (ms), "attributes"}` |

Mapping 3 also reads the text that four agent frameworks keep in names of their own. Each row was checked with a real capture of the framework's own exporter (`tests/samples/otlp-*.json`).

| framework | `input` | `output` |
|---|---|---|
| Claude Code, also inside the Claude Agent SDK (its traces, beta) | `claude_code.interaction`: `user_prompt`. `claude_code.tool`: `tool_input` (detailed tracing), else `full_command` (a Bash command, `OTEL_LOG_TOOL_DETAILS=1`). The other `claude_code.*` spans: `new_context` (detailed tracing). | `claude_code.tool`: the `tool.output` event (`output`, `content` or `diff`; `OTEL_LOG_TOOL_CONTENT=1`), else `new_context`. `claude_code.llm_request`: `response.model_output` (detailed tracing). |
| LlamaIndex, its own package `llama-index-observability-otel` | span events: `LLMChatStartEvent` (`messages`), `LLMCompletionStartEvent` (`prompt`), `QueryStartEvent` and `SynthesizeStartEvent` (`query`), `RetrievalStartEvent` (`str_or_query_bundle`) | span events: `LLMChatEndEvent` (`response.message.*`), `LLMCompletionEndEvent` (`response.text`), `LLMPredictEndEvent` (`output`), `QueryEndEvent` and `SynthesizeEndEvent` (`response.response`) |
| Pydantic AI, the agent span | the system prompt (`gen_ai.system_instructions`), then `pydantic_ai.all_messages` | `final_result` |
| Mastra's exporter, its own span types | `mastra.<mastra.span.type>.input` | `mastra.<mastra.span.type>.output` |

Claude Code sends the prompt as `<REDACTED>` when `OTEL_LOG_USER_PROMPTS` is not set. That value is not used as `input`: it stays in the attributes. To search the prompts, set `OTEL_LOG_USER_PROMPTS=1`. "Detailed tracing" is Claude Code's `ENABLE_BETA_TRACING_DETAILED=1`. Span events stay on the span when their text is used.

`input` and `output` are readable text, not JSON. Why: it is easier to read, and real line breaks keep every word a word. (The core also indexes a word after a JSON escape like `\nRefund` as `refund`, so JSON text is found too.)

**What the text of a span keeps.**

Mapping 4 (D675, `src/genai/text.rs`): a value is messages or data. The attribute says which, or the value as a whole is a message; what is inside data or inside a text is data, also when it looks like a message.

- **Data**: the arguments and the result of a tool, also inside a message, an answer that is JSON, and any other JSON. Every key is in the text with its value, one `key: value` line each, and two different values have two different texts. A nested object is indented under its key, and so are the further lines of a text; the items of a list have a dash (and a `|` when the item is a text that would read as a key), and an empty value is shown (`note: null`, `tags: []`). What is deeper than 8 levels is JSON on one line. The result of an MCP server (`[{"type": "text", "text": "72 degrees"}]`) is its text: `72 degrees`; more texts have a `*` each.
- **Messages**: an object with a role and a content, or one of the shapes of the GenAI conventions, OpenAI, Anthropic, the AI SDK, LangChain, LlamaIndex and Gemini. A message becomes `role: text`. A part that is not the answer says so (`reasoning: ...`; `* error: ...` when a tool of the AI SDK failed), and a part of a kind that the server does not know keeps every key. An empty part makes no line, but a message with no text still gives its `role:` line.

What is left out of a message: `type` when the text shows it, `index`, the usual finish reasons (`stop`, `tool_calls`, ...; `length` and others are shown), empty values, and these five, which the span names when they had a value (`magpie.left_out: ["id","usage"]` in its attributes): the random `id` of a message, a tool call or a reasoning part; `providerOptions` and `providerMetadata` (AI SDK); the name of a group of values around a message (of `"usage": {"input_tokens": 12}` the text has `input_tokens: 12`); the object that an SDK puts around what was said (LangChain's `generations` and the class of a message, LangSmith's `{"output": ..}` around the text of a chain, the AI SDK's `{"prompt": ..}`); and the `type` in the result of an MCP server.

Why tokens come from model calls only: an `invoke_agent` span reports the sum of the model calls under it (the conventions say so). Counting both would count the same tokens twice in trace totals and sums. The agent's own numbers stay in its attributes. The same holds for cached and reasoning tokens, the cost and the time to first token.

Cached and reasoning tokens are parts, not extra tokens. In Magpie, `inputTokens` is every input token (the cached ones too) and `outputTokens` is every output token (the reasoning ones too), so `totalTokens = inputTokens + outputTokens` counts each token once. The GenAI conventions say the same: `gen_ai.usage.input_tokens` "SHOULD include cached tokens", and the cache and reasoning counts "SHOULD be included in" the two totals. The providers differ: OpenAI's `input_tokens` has the cached tokens in it, Anthropic's `input_tokens` does not (the total is `input_tokens + cache_read_input_tokens + cache_creation_input_tokens`), and Google's `candidatesTokenCount` is next to its `thoughtsTokenCount`, not around it. An instrumentation that follows the conventions adds them up before it sends. For one that does not, the server has one rule: a part that is larger than its whole shows that the parts were left out, so they are added to the count, and the count as it came stays in the attributes (`magpie.usage.input_tokens_reported`, `magpie.usage.output_tokens_reported`). When the parts are smaller than the count, the server cannot know, and takes the numbers as they are.

## Cost

A span has `cost` (the total, US dollars), and its two parts `inputCost` and `outputCost`. The store keeps them as whole nano-dollars; sums are `costNanos`, `inputCostNanos`, `outputCostNanos`.

- A cost that comes with the span is kept (see the mapping table). When only parts come, `cost` is their sum.
- A model call that comes with tokens and no cost gets a cost computed from the price table: `inputCost`, `outputCost`, `cost`, and `costComputed: true`. The table: the one in the box (`prices/default.json`: the list price of 65 text models of Anthropic, OpenAI and Google, each with its link and the day it was read; the list of models and how it is kept current: `prices/README.md`), with the file of `--prices` over it (a model in both: the file's prices). `--no-builtin-prices`: the file only.
- A model name finds its price when it is the name of the table in any case, or that name in the form of a gateway or a cloud: a date or version at the end, a Bedrock ID, profile or ARN, a Vertex AI name (`@20250929`, `-001`), an OpenRouter name (`anthropic/claude-sonnet-4.5`, `:exacto`), a LiteLLM prefix (`bedrock/converse/`, `vertex_ai/`, `gemini/`). For example `claude-sonnet-4-5-20250929`, `us.anthropic.claude-sonnet-4-5-20250929-v1:0`, `claude-sonnet-4-5@20250929` and `openai/gpt-6.2-sol` find `claude-sonnet-4-5` and `gpt-6.2-sol`. Never a part of a name, never a fine-tuned model (`ft:...`), never the OpenRouter variants with their own price or tier (`:free`, `:batch`, `:thinking`, `:nitro`, `:floor`). A dated model that the provider shut down with a price other than its family's gets no price (`gpt-4o-2024-05-13`, `Prices::find`). A dated model with its own price goes in the file under its full name: the exact name wins.
- A model with no price gets no cost: the server never guesses a price. A span with no tokens gets no cost either. Once a minute the server logs the spans with tokens and no price, by model name (one line, at most 10 names).
- The cost is computed once, when the span is written, and stored with it (the server prices before the store, `src/pricing.rs`). The `--prices` file is read again within 2 seconds of a change, with no restart; a file that cannot be read or is not a price table is logged once, and the prices from before stay. A new price changes new spans only. Old spans with tokens and no cost: export them and import them into a new store; `import` prices as live ingest does.
- A tool call or another paid service can send its own cost: `magpie.cost` (US dollars) on any span, or `gen_ai.usage.cost` / `llm.cost.total` on a `tool_call`, `retrieval`, `retriever` or `reranker` span (OpenInference `RETRIEVER`, `RERANKER`). Not taken from an agent or workflow span (it repeats the sum of its calls).

The file: US dollars per one million tokens, as the price pages of the providers give them. At most 6 decimals. `cacheRead` and `cacheWrite` are the prices of input tokens read from and written to the provider's cache; left out, each is the `input` price. `above`: a call with more than `inputTokens` input tokens costs these prices, the whole call (a long-context price). A list with `from` dates (UTC): prices that change on a day; the span's start picks the price. `source` and `checked`: notes. These numbers are made up:

```json
{"perMillionTokens": {
  "made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75},
  "made-up-long": {"input": 2, "output": 10, "above": {"inputTokens": 272000, "input": 4, "output": 15}},
  "made-up-new": [{"input": 0.75, "output": 3.75}, {"from": "2027-01-01", "input": 1.5, "output": 7.5}]
}}
```

`inputCost` = (input tokens - cache read - cache write) x `input` + cache read x `cacheRead` + cache write x `cacheWrite`. `outputCost` = output tokens x `output` (reasoning tokens are output tokens). The math is in whole numbers (pico-dollars per token); each part is rounded to whole nano-dollars, half up. Example with `made-up-large`: 1,000 input tokens of which 600 from the cache and 100 written to it, 200 output tokens: `inputCost` = (300 x 3 + 600 x 0.3 + 100 x 3.75) / 1,000,000 = 0.001455 dollars, `outputCost` = 200 x 15 / 1,000,000 = 0.003, `cost` = 0.004455.

The table in the box has list prices only (standard tier, global endpoint). Batch, flex, fast and regional prices, a gateway's fee (OpenRouter shows some models 10% higher) and a 1-hour cache write are not in it: a price you pay that is not the list price goes in the `--prices` file, or the cost comes with the span.

## Masking

With `--mask <file>` the server replaces private data in every span and every score BEFORE it is stored. The write log, the index, the trace summaries, the previews and the exports then hold the masked text only: no search finds the original and no read returns it. It is off by default: without the flag nothing is masked and a write does no extra work.

```json
{
  "rules": [
    {"builtin": "email"},
    {"builtin": "secret"},
    {"builtin": "credit_card", "replace": "<card>"},
    {"name": "order", "pattern": "ORD-[0-9]{8}"}
  ],
  "dropAttributes": ["customer.address"]
}
```

- **A rule** is `builtin` or `pattern` (a regex in the syntax of the Rust `regex` crate: no look-around, no back-references). `name` is its name in the counts; a rule with a pattern needs one, a built-in rule has the name of the built-in by default. No two rules have one name. `replace` is the text that goes in the place of each match, as it is (no `$1`), and it must not be empty. The default is the name in upper case in square brackets: `[EMAIL]`, `[ORDER]`.
- **`dropAttributes`** removes attribute values whole, whatever they hold. A dot is a path step, as in an attribute filter: `customer.address` takes the flat key `customer.address`, the nested `{"customer": {"address": ..}}`, and every key below it (`customer.address.street`).
- **A wrong policy stops the start**: a rule with no such built-in, a regex that does not compile, a pattern that matches the empty text, an unknown field. The server (also with `--tenants-dir`), `import` and `mask-test` then end with an error that names the rule. A write never fails because of the policy.
- **One policy for all tenants** in this version. A policy per tenant is planned, not built.
- **New writes only.** The server reads the file when it starts. A new policy does not change what is stored: for old data use the deletes (`POST /v1/traces/delete`, `POST /v1/purge`).

**The built-in rules.** None is on until the policy names it. They are narrow on purpose: a rule that masks too much makes traces useless. They do NOT find names of people: a regex cannot do that.

| `builtin` | what it finds | what it does not find |
|---|---|---|
| `email` | ASCII addresses: `bob.smith+tag@mail.example.co.uk` | All of an address with a letter outside ASCII before the `@`: only the part after that letter is masked (`jörg@example.com` becomes `jö[EMAIL]`). An address with no dot after the `@` (`bob@localhost`). A file name like `logo@2x.png` has the shape of an address and IS masked. |
| `credit_card` | 13 to 19 digits that start with 2 to 6 and pass the Luhn check: in one run, as four groups of four, or as 4-6-4 or 4-6-5, with spaces or with dashes | Other groupings, a mix of spaces and dashes, a number that starts with 0, 1, 7, 8 or 9, a number that is a part of a longer number, of an id (a UUID) or of a fraction. A number that only looks like a card and passes the check by chance (1 in 10 does) IS masked. |
| `ipv4` | four numbers of 0 to 255 with dots: `10.0.0.1` | IPv6. A version number of four parts (`1.2.3.4`) has the shape of an address and IS masked; `1.2.3.4567` and `1.2.3.4.5` are not. |
| `phone` | `+` and 8 to 15 digits, with at most two of space, dot, dash and brackets between two digits: `+1 (415) 555-2671` | A number with no `+`. This rule is narrow: national formats differ too much for one regex. Add a pattern for the formats of your users. |
| `secret` | Keys that say what they are: `sk-...` (OpenAI and others; 20 characters or more with a digit), Stripe `sk_live_` and `rk_live_`, AWS access key ids (`AKIA`, `ASIA`), GitHub tokens (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`), Slack tokens (`xox?-`), Google API keys (`AIza`), JWTs, `Bearer <token>` (16 characters or more with a digit; the word `Bearer` goes too), PEM private key blocks | A secret with no such shape: a password, an AWS secret access key, a key of a provider that is not in the list. Add a pattern for those. |

**What is masked:** `input`, `output`, `error`, every string value in `attributes` and in `events` (at every depth, also in lists), and the `label` and the `comment` of a score. With OTLP: the prompt and the answer, tool arguments and results, the exception message, and every attribute value that is text.

**What is NOT masked:** the ids (trace, span, parent span, session, user), the span `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers and booleans, and of a score its `name`, `source`, `authorId` and `evalId`. Do not put private data there: a user id should be an id, not an email address. (To remove a whole attribute, name it in `dropAttributes`.)

**How overlaps are settled.** All rules look at the text as it was sent, never at text another rule has changed. Where two matches overlap: the one that starts first wins; then the longer one; then the rule that is first in the file.

**Limits.**
- Text that holds JSON is masked as text: it is not parsed. A value that is written with a JSON escape inside it is not found: `bob\u0040example.com` stays. An escape before a value (`\n` before an address) is fine, and stays as it is.
- A match is replaced whole. Two equal values give the same replacement, and two different values too: the masked text does not say which values were equal.
- Queries are not masked: a search for an address, or a delete by a filter with one, is in the server's memory (and a delete by filter is in the write log until its commit, a moment later).
- What a rule does not match is stored. Test your policy with real shapes of your data before you rely on it.
- The cost in time: not measured yet.

**Counts.** `GET /v1/mask` (read right) says how many matches each rule replaced since the store opened, and how many attribute values were dropped. It never holds a value. Nothing that was masked is logged or kept.

```json
{"droppedAttributes": 1, "enabled": true, "rules": [{"name": "email", "masked": 4}, {"name": "secret", "masked": 3}]}
```

With tenants the counts are of the tenant's store, and a store that was closed (idle, or `--max-open-tenants`) starts at 0 again. A server with no policy answers `{"droppedAttributes": 0, "enabled": false, "rules": []}`.

**Try a policy first.** `mask-test` reads a text from the standard input, prints it masked, and prints the counts per rule on stderr (one line of JSON). It stores nothing.

```sh
echo 'Card 4111 1111 1111 1111, mail bob@example.com' |
  magpie-server mask-test --mask mask.json
```

```text
Card <card>, mail [EMAIL]
```

Tested in `tests/mask.rs` (the real server binary: OTLP in, then every search and every read; `import --mask`; `mask-test`; wrong policies) and in the core (`crates/core/src/mask.rs`, `crates/core/tests/mask.rs`: no file of the store folder holds a masked value, also before the first commit and after a stop before the commit).

## CORS

`--cors-origin <origin>` lets a web app on that origin (a dashboard of your own, on another host or port) call the HTTP API from the browser (`src/cors.rs`, D420 to D423). It is off by default: with no flag the server sends no CORS header at all and answers as before.

Make a key for the page, read only. Then start the server with the origin of the page:

```sh
magpie-server keygen --rights read >> keys.jsonl
```

```sh
magpie-server --dir traces \
  --auth keys --keys-file keys.jsonl \
  --cors-origin https://dashboard.example.com
```

- Exact origins only: scheme, host and port (`https://dashboard.example.com`, `http://localhost:5173`). Give the flag again for more. The server writes each one as a browser sends it (lower case, no default port, no `/` at the end). `*`, a pattern (`https://*.example.com`), `null`, a path, a query or a user: exit code 2. Why no `*`: with no keys any site could read every trace, and with keys a list of the real origins costs nothing.
- A preflight (`OPTIONS` with `Access-Control-Request-Method`) of an allowed origin is answered before the key check, on any path: `204` with `Access-Control-Allow-Origin` (that origin), `Access-Control-Allow-Methods: GET, HEAD, POST`, `Access-Control-Allow-Headers: authorization, content-type, x-magpie-tenant` and `Access-Control-Max-Age: 600`. The browser then sends the real request with the key, and the key decides it as for any client (`401`, `403`).
- Each answer to an allowed origin has `Access-Control-Allow-Origin` and `Access-Control-Expose-Headers: retry-after, www-authenticate, allow`. With the flag, every answer of the router has `Vary: Origin` (the `403 HOST_NOT_ALLOWED` of the host check comes first and is the same for every origin) (a preflight also `Vary: Access-Control-Request-Method, Access-Control-Request-Headers`), so a cache never gives the answer of one origin to another.
- Never `Access-Control-Allow-Credentials`: the server reads no cookie. The page sends the key in `Authorization` itself.
- An allowed origin passes the cross-site rule ("Query API"). Any other origin is answered as before: a write is `403 CROSS_SITE`, a read gets no CORS header, so the browser keeps the answer from the page. This holds on every route of the HTTP port, `/mcp` too. The gRPC port has no CORS.
- No keys: `--cors-origin` stops the start, as a page of that origin could read every trace. `--cors-allow-no-keys` allows it, for a server on your own computer (a dashboard on `http://localhost:5173` while you build it): those origins may then only read (a route of the `read` right; a write is `403 CROSS_SITE`). Not with `--auth trusted-header`: the proxy that authenticates the callers and sets `x-magpie-tenant` must answer CORS itself.
- A key in a page can be read by every script of that page and by the person at the browser. Give a page a key with the `read` right only, never `write`.
- Chrome's Local Network Access (Chrome 142 and later): a page of a public site that calls a server on `localhost` or a private address makes Chrome ask the user for permission, and the page must be HTTPS. The server needs no header for it. The older Private Network Access preflight (`Access-Control-Request-Private-Network: true`) gets `Access-Control-Allow-Private-Network: true` for an allowed origin. A page on `http://localhost:5173` calling `http://127.0.0.1:4318` is local to local: no prompt.
- No environment variable: no server flag has one.

Tests: `tests/cors.rs` (allowed preflight and request, writes by the key, an unknown origin, no flag, no keys, the flag's refusals, a real preflight to the binary).

## Host names

DNS rebinding (D266): a web page of `rebind.example`, a name whose owner points it at `127.0.0.1`, is the same origin as the server for the browser, so the cross-site rule ("Query API") lets it pass, and with no keys that page could read and write. Before this rule a score was written so (`200`). So a server with no keys on a loopback address (the default) answers only requests sent to `localhost` or an IP address (`127.0.0.1`, `[::1]`, `10.1.2.3`; any port), on every route, the viewer and `/healthz` too: else `403 HOST_NOT_ALLOWED` (gRPC `PERMISSION_DENIED`). An IP address passes (D274): a rebound page always sends its own host name, and a page whose origin is an IP address and port is the server itself; so a Kubernetes probe (it sends the pod's IP) and a client that uses an address pass. The host is the `Host` header (HTTP/1.1) or `:authority` (HTTP/2), read as `name`, `name:port` or `[address]:port`; a name that only contains one of these (`127.0.0.1.rebind.example`) is not one of them, and no name is looked up in DNS.

- Keys stop a rebound page by themselves (it has no key): with keys there is no check, also with `--allowed-host` (D274; before, the Docker image refused service names also with keys).
- `--allowed-host <name>` (again for more names) adds a name and, with no keys, turns the check on for any address: a service name of compose or Kubernetes, a proxy on the same machine that keeps the public `Host`, an alias of `/etc/hosts`, a tunnel's name. The Docker image passes `--allowed-host localhost`, so with no keys the check is on in it too (it listens on `0.0.0.0`): give it the service name the clients use (section "Docker").
- On a non-loopback address with no keys and no `--allowed-host`, there is no check: the server cannot know its public names. Use keys there.
- `X-Forwarded-Host` is not read.

## Slow clients

A client that sends slowly, or opens a connection and sends nothing, holds a connection, and a write's place while its body arrives (D264; `src/serve.rs`). Each one has a deadline:

- HTTP: the headers of each request within `--header-timeout` (default 30 s), and a connection that waits for its next request is closed after the same time (hyper's header deadline: `axum::serve` sets no timer, and hyper has no deadline without one). The body within `--body-timeout` (default 60 s): else `BODY_TIMEOUT`, and the connection closes. That covers every route with a body: OTLP, scores, queries, deletes. OTLP (`POST /v1/traces`) answers `503` with `Retry-After: 1`, also when the body breaks off: the batch is not bad, and the OTLP spec sends a 503 again but drops a 408 or a 400. The other routes answer `408`. The clock starts when a write has its place (a write waits for a place before its body is read).
- gRPC (D270): the server serves its HTTP/2 connections itself (`serve::grpc`, hyper with a timer), not with tonic's server. A connection that has sent no request within `--header-timeout` is dropped: it has nothing in flight (also one that sent nothing, or half of its HTTP/2 preface, for which hyper has no deadline). An export (its wait for a place, its body and its write) within `--body-timeout`: else `DEADLINE_EXCEEDED`, which OTLP clients send again (its write, once started, still ends). A connection that is quiet for 30 s gets a ping, and is closed when it does not answer in 20 s. At `--grpc-max-connection-age` (default 10 min), and at shutdown, a connection is closed gracefully: a GOAWAY, the requests in progress end, then it closes; clients open a new one by themselves. Before (ANU-84 review, item 4): tonic closed it by force at the age and 1 s, and an export in progress got `UNKNOWN`, which the OTLP spec says not to send again.
- Both ports: at most `--max-connections` (default 1024) connections at a time; with TLS a connection counts from its first byte, so its handshake too (the handshake has 10 s). The next connection waits in the system's queue (it is not refused) until one closes. The cap must fit the process's limit of open files (`ulimit -n`) with the files of the stores.
- Tested (`tests/hardening.rs`, with 1 s deadlines): headers that never end, an idle keep-alive connection, a body that never ends (a query, a score, an OTLP export), a fourth connection over a cap of 3, a gRPC body that never ends, a gRPC connection that sends nothing and one that sends half a preface, and a gRPC export in progress at the connection's age (it ends and is written). Before (the same probes on the server before ANU-84): each was still open after 6 s; the audit held one for 35 s.
- An answer before the body (D424, `serve::Watched`): a request refused from its head (a wrong, unknown or expired key, a key without the right, another tenant, a page of another site, a content type, an unknown path, a wrong method, `429 BUSY`) is answered at once, and the server then reads the rest of its body and drops it: at most `--max-body-bytes` of the body in all, and only until `--body-timeout` after its headers. So a client that sends its whole body before it reads the answer (such as Python's `urllib`) gets its answer, and its connection takes the next request. Before, the connection closed with the body unread, the system answered the bytes that still came with a reset, and such a client got `Connection reset by peer` or `Broken pipe` (10 of 10 at 1, 4 and 20 MB; F126). A body that says it is longer than `--max-body-bytes`, a body that is not all there by `--body-timeout`, and a request with `Expect: 100-continue` whose body nobody read (its client sends no body until it is asked; curl asks so for a body over 1 KiB) are not read further: the answer comes and the connection closes, and a client still sending can get a reset. gRPC needs no such read: HTTP/2 ends the one stream (`RST_STREAM` with `NO_ERROR`, RFC 9113 section 8.1) and the client gets its answer (`tests/early_answer.rs`, the same sizes).
- Not tested: many connections at once, or a slow reader of an answer. An answer is sent at the client's pace: an export to a client that reads slowly runs as long as the client reads (see "Limits").

## Limits

- An export has no time limit and no size limit, and it holds one thread of the server while it runs (also while a slow client reads). There is no limit on the number of exports at one time.
- No rate limit. Without `--auth keys` there is no authentication, and without `--tls-*` no TLS: then use it on a private network, or behind a proxy that does both.
- API keys have no per-key limits. A key can have an end date: `magpie-server keygen --rights write --expires 2027-01-31`. To revoke a key, remove its line (in effect within about 2 s).
- One store, one directory. A second writer on the same directory is refused. With `--tenants-dir`, one store per tenant; one server per tenants folder. With `--s3`: one writer per prefix, and its own limits (section "S3").
- Tenants: a lock is held while a tenant store opens or closes, so other tenants' first requests wait for it (ms; longer if a close waits for a merge). Each active tenant commits on its own 0.5 s timer, so commits (and disk flushes) grow with the number of tenants that write at the same time.
- Not stored: span links, `traceState`, flags, dropped counts, scope attributes, schema URLs.
- OpenTelemetry has no standard name for `tags`. Since 0.2.0, Magpie reads `langfuse.trace.tags`. `cost` has none either: it is read from `gen_ai.usage.cost` and OpenInference's `llm.cost.*`, or computed (`--prices`).
- Usage by kind of content (`gen_ai.usage.text.*`, `image.*`, `audio.*`) is not mapped: it stays in the attributes. One price table for all tenants; since 0.2.0: the `--prices` file is read again when it changes.
- The GenAI conventions are still in development. When they change, the mapping changes, and `MAPPING_VERSION` goes up. Spans already stored keep the old mapping.
- Numbers in JSON responses are plain JSON numbers. `costNanos` sums above 2^53 lose precision in JavaScript.
- Writes take a place before their body is read (D263). At most 16 writes (OTLP exports over HTTP or gRPC, `POST /v1/scores`) read, decode and write at the same time, and at most 64 more wait for one of them; the next gets `429` with `Retry-After: 1` (gRPC `UNAVAILABLE`: the OTLP spec's code for "send it again later"), `BUSY`. Over HTTP the `429` comes at once, and the refused body is then read and dropped, with no place and no decode, at most `--max-body-bytes` and within `--body-timeout` (D367): a client that sends its whole body before it reads the answer gets the `429`. Before, the connection closed with the body unread, and such a client got a reset instead (the launch proof, 128 clients: 2,585 answers `429` and 797 exports with no answer). A body that says it is longer than `--max-body-bytes`, or a request with `Expect: 100-continue`, is not read. gRPC needs no such read: HTTP/2 ends the one stream, and the client gets `UNAVAILABLE` (`tests/busy.rs`). A waiting write has not read its body: its bytes wait in the socket, not in the server. A write keeps its place until its work on the store ends, also when its client goes away. With keys, the key and its right are checked before the place is taken and before the body is read, on both doors (gRPC: before the message is decoded; a body that is not protobuf with no key is `UNAUTHENTICATED`, not a decode error). So the memory of writes in flight is at most 16 bodies (each at most `--max-body-bytes`, and its decoded and mapped form; see the next lines), not a count of waiting bodies. Measured (F99, the peak footprint of the server, one Mac): 16 full SDK batches at once (512 spans of 50 KB, 26 MB each) took 1.0 to 1.3 GB, and 16 bodies at the limit of 64 MiB 2.0 GB (JSON) to 2.7 GB (protobuf). On a small machine (or a container with 1 GB of memory), lower the SDK's batch (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`, for example 128) together with `--max-body-bytes` and `--max-mapped-bytes`: a body limit below the SDK's batch refuses it with `413`. A slow client holds its place while its body arrives: `--body-timeout` ends that (section "Slow clients"). Deletes and purges do not take a place.
- What one OTLP request may become (D261). The mapping puts a copy of the resource's attributes (and the scope's name and version) into every span: a request of 30 KB with 100 spans and one resource attribute of 8 KiB was 30 KB on the wire and about 800 KiB of spans (the audit of ANU-84). So each request is measured after it is decoded and before anything is copied: its spans (at most `--max-spans-per-request`, default 100,000) and its bytes as protobuf, where each span counts with its resource and scope, and each scope with its resource (at most `--max-mapped-bytes`, default 2 x `--max-body-bytes`, so 128 MiB; it was 4 x a body limit of 16 MiB, 64 MiB, before D341: an ordinary batch maps to about its own size, and 4 x 64 MiB would let 16 small requests become 4 GiB of spans). Over either: `413` with `TOO_MANY_SPANS` or `MAPPED_TOO_LARGE`, gRPC `RESOURCE_EXHAUSTED` (the OTLP spec: a client does not send it again). Nothing of it is written. The mapped spans are not in the memory budget of the decode (`--ingest-memory-mb`): 16 small requests (130 to 160 KB each) with a resource of 100 KB, copied into each of their spans up to the cap, took the server to 5.6 GB at once with the cap of 128 MiB, and to 2.8 GB with the old 64 MiB (F99; about 2.6 times the mapped bytes). No SDK sends such a request; on a small machine, lower `--max-mapped-bytes` too. An `import` measures each OTLP line the same way, with a quarter of `--memory-mb` as the byte cap and no span cap.
- The decode of a request is measured before it is made (D269; `src/budget.rs`). A message with no field is 2 bytes of protobuf and a struct of 32 to 264 bytes once decoded: one body of 16 MiB with 8,388,592 empty spans took the server to 2.27 GB before this rule. Now every message of an OTLP/protobuf body is counted from its bytes, by the schema and with no allocation (spans, resources, scopes, attributes, values in lists, events, links, entity ids; a text is never read as a message): each message in a list costs twice its Rust size (the first of each list 4 times: a `Vec` of one item has room for 4; D276), and the body's bytes once more. A JSON body (D272, D275) costs 64 bytes for each value and each key and the bytes of each text, counted again for every OTLP `AnyValue` around it (serde reads an `AnyValue` through a `flatten` field, which copies the whole object, once more for each `AnyValue` it is in), each object what it becomes (in OTLP/JSON twice the struct of its list, the first of a list twice more: an attribute 128 bytes, a span 528; nothing for a struct its parent holds, such as the object of `"value"`; 528 under any other key; a score 1 KiB), and its bytes twice. Both counts are meant to be above the decode: `tests/budget_alloc.rs` measures the real decode of the reviews' bodies, of ordinary batches and of lists of one item, as JSON and as protobuf, and none is above its count (it counts the sizes the program asks for, not the allocator's rounding; the protobuf decode comes to 0.96 to 0.99 of its count in its worst shapes). An ordinary OTLP/JSON batch counts 6.0 to 20.5 times its bytes in the shapes measured (GenAI spans with long prompts 6.0, HTTP spans 13.2, DB spans with events 15.8, 40 small attributes a span 20.5; the decode takes 1.1 to 2.6 times), so one body of each of these shapes fits the default budget up to the old body limit of 16 MiB. With the body limit of 64 MiB (D341), a JSON body of GenAI spans fits up to the limit (model calls of 50 KB, an SDK's full batch: 4.1 times; protobuf 1.0), and a JSON body of small spans up to about 512 MiB divided by its factor: about 38 MiB of HTTP spans, 32 MiB of DB spans, 25 MiB of spans with 40 small attributes; above, `413 DECODE_TOO_LARGE` (`results/anu87-sdk-batch/budget-alloc.txt`; an SDK sends at most 512 spans in one export by default). Not every shape: each item of an array attribute is in two `AnyValue`s and counts 3 times, so spans with an array of 100 ints count 38.4 times their bytes and are refused above about 13 MiB (F78, `results/anu84-hardening/json-count-factors-d276.txt`). The spans of an OTLP/JSON body (the items of `resourceSpans[].scopeSpans[].spans`) are counted before the decode, as for protobuf. An array directly in an array of an OTLP/JSON body is a `400` before the decode (D275): serde reads a struct also from an array of its fields (a span as `[]`), which no OTLP encoder writes and which the count would not follow. Before (the third review, item 1), a 2 MB OTLP/JSON body with 30 nested `arrayValue`s was counted at 4 MB, decoded to about 1 GB and taken. A request over `--max-spans-per-request` is refused by that count, before the decode; one whose decode would cost more than `--ingest-memory-mb` (default 512) is `413 DECODE_TOO_LARGE` (gRPC `RESOURCE_EXHAUSTED`); the others take their cost from that budget and wait, with their place, until it is free (score writes too, at 1 KiB per object; an `import` line has a quarter of `--memory-mb`). Measured (F78, `results/anu84-hardening/decode-budget.json`): the 16 MiB body of empty spans is refused at a peak of 35 MB, 16 of them at once at 297 MB (their bodies). The count is an estimate of the decoder's memory, not a measure.
- The body limit (D341): `--max-body-bytes` is 64 MiB by default, the default that the OTLP spec recommends for a server and a client (gRPC message and HTTP body). An SDK's batch processor sends up to 512 spans in one export (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`); 512 model calls of 50 KB are 26.0 MB as protobuf and 26.6 MB as JSON, which the old 16 MiB refused, and the client does not send a 413 again (`tests/sdk_batch.rs`). gRPC has the same limit (the door and tonic). A larger batch: raise `--max-body-bytes`, or make the SDK send fewer spans per export (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`). Over HTTP, the rest of a body over the limit by at most 64 MiB (or by `--max-body-bytes`, if larger) is still read and dropped after the `413`, within `--body-timeout`, with no place: a client that sends its whole body before it reads the answer gets the `413` (before, it got a broken connection, and some clients saw no answer). A longer body, or a request with `Expect: 100-continue`, is not read: the `413` comes at once and the connection closes.
- One list of a request has at most `--max-list-items` items (default 10,000; D271), counted before the decode, from the same count as the budget above: the attributes of a span, of the resource, of the scope, of an event or a link; the events and the links of a span; the values of an array or a kvlist in an attribute, also nested; the resources of a request, the scopes of a resource, the ids of an entity. OpenTelemetry SDKs keep 128 attributes of a span by default (`OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT`), so 10,000 leaves room. More: `413 LIST_TOO_LONG` (gRPC `RESOURCE_EXHAUSTED`: the OTLP spec says not to send it again; the same request would never fit), on HTTP (protobuf and JSON), gRPC and `import` (`--max-list-items` there too). The spans of a scope are not counted as a list: `--max-spans-per-request` caps them (a Collector puts thousands in one scope). In OTLP/JSON the count is of every array but `resourceSpans[].scopeSpans[].spans` (an array under another `"spans"` key counts: D273); the JSON query API and scores count every array. A protobuf field that holds one message and comes twice is a `400` before the decode (D273): prost would join the lists of the copies. The JSON query API has the same cap, before its body is decoded: an array (`or`, `anySpan`, `traceIds`, ...), the words of a `words` text (a part ends at a space or an escape: never fewer than the engine finds), the scores of one write. Why: the macOS allocator keeps the memory of a decoded very long list after the request (F78): 16 requests of one span with 3,500,000 empty attributes left 3.4 GB before this cap; now they are refused and leave 24 MB, and 30 requests of 300 lists of 10,000 (the cap, within the decode budget) leave 258 MB with the kept blocks flat (`results/anu84-hardening/list-cap-retention.json`). Not measured on Linux.
- Speed was not measured. Do not read numbers from the tests.

## Use it as a library

The server is also a Rust crate of this repo (`magpie_server`, not on crates.io). A Rust program can run the server inside itself, and then has four more things than the binary (ANU-129, ANU-144):

```rust
use std::sync::Arc;
use axum::http::Method;
use axum::routing::get;
use magpie_server::{route_access, serve, Access, Server, WriteDoor, MAX_BODY};

async fn run(store: Arc<magpiedb::Store>) -> std::io::Result<()> {
    let door = WriteDoor::new();
    let app = Server::new(store, MAX_BODY)
        .with_host_check(vec![]) // no keys: only localhost and IP addresses
        .with_write_door(door.clone())
        .with_route(Method::GET, "/admin/status", Access::Read, get(|| async { "running" }))
        .http();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:4318").await?;
    let limits = serve::Limits { header_timeout: serve::HEADER_TIMEOUT, body_timeout: serve::BODY_TIMEOUT, max_body: MAX_BODY as u64 };
    tokio::spawn(serve::http(serve::Capped::new(listener, serve::MAX_CONNECTIONS), app, limits, std::future::pending()));

    door.close("a planned stop"); // new writes: 503 with this reason; the queries answer. It does not wait for writes that came before
    // ... the work ...
    door.open();
    Ok(())
}

// In a program in front of the server: which requests go to the writer?
assert_eq!(route_access(&Method::POST, "/v1/traces"), Some(Access::Write));
assert_eq!(route_access(&Method::GET, "/v1/traces/4bf92f3577b34da6"), Some(Access::Read));
assert_eq!(route_access(&Method::GET, "/healthz"), None);
```

(The example is also a test: `src/write_door.rs`.) Open the store with `magpiedb::Options { .., ..magpie_server::store_options() }`, as the binary does: a server takes many small writes and answers queries meanwhile, so its store makes no bulk load (`load_memory_bytes: Some(0)`).

- **More writes at a time** (`Server::with_ingest_places(running, waiting)`): how many writes run and how many wait, in place of 16 and 64. Take more when each write waits for something slow while the CPU has nothing to do, such as a log sink (`magpiedb::LogSink`): the writes that run at the same moment share one call of the sink. In a test with 64 clients and a sink of 200 ms a call held at most 16 writes before, and 63 with 64 places. The text of the `429` and the gauges `magpie_ingest_writes_*` say your numbers. Each running write holds its body, its spans (up to `--max-body-bytes` and `--max-mapped-bytes`) and one thread of the blocking pool of tokio (512 by default). So the most memory that writes can take grows with `running`, and queries use the same pool of threads: keep `running` well under it. `with_ingest_memory` limits the memory of the decodes as before.
- **The write door** (`WriteDoor`, `Server::with_write_door`): stop the writes and keep the queries, for a move, a planned stop, or a writer that must hand over. `close(reason)`: every write gets `503` with `Retry-After: 1` and `WRITES_CLOSED: <reason>` in the error body of its route (gRPC: `UNAVAILABLE`), so an OTLP client sends the batch again later. That is OTLP traces over HTTP and gRPC (also the Langfuse path), the log events that are stored, `/v1/scores`, `/v1/traces/delete` and `/v1/purge`. A write that passed the check before `close` ends as before: a `200` is stored, a `503` is not. It is a switch for new writes, not a wait: after `close`, a write that came before can still be in progress. The check comes after the key check (a caller with no valid key gets `401` and never the reason) and after the server's own reasons (a read-only server stays `405`, a fenced S3 writer keeps its text). Every caller with a key can read the reason, of every tenant: put no secret in it. `GET /v1/storage` shows `"writeDoor": {"open": false, "reason": ".."}`; a server with no door has no such field. `/healthz` does not change: queries still answer.
- **Routes of the program** (`Server::with_route(method, path, access, handler)`): behind the same host check, cross-site rule, body limit, CORS, key check and request metrics as the open routes (a route merged into the router after `http()` has none of them). `Access::Read` and `Access::Write` need a key with that right, `Access::Public` none; with tenants, the handler finds the key's tenant in `x-magpie-tenant`. It panics for a path of the server itself, and for one that would take requests from it (`/v1/traces/mine` from `/v1/traces/{id}`). A route that changes something is a `POST`, `PUT`, `DELETE` or `PATCH` with `Access::Write`: a page of another site can make a browser send a `GET`. A handler that reads a body with an extractor of axum (`Bytes`, `Json`) has the body limit, not the deadline of `--body-timeout`: set one for a body that can be slow.
- **`route_access(method, path)`**: whether a raw request path reaches a route that reads, writes or is public, from the server's own table and with the matcher of its router. For a gateway or a standby that sends writes to one server and reads to another: a write route of a later version is a write there too. It is for the HTTP port only: every call of the gRPC port is a write. The login routes of `/mcp` are `Public`, and a login changes the login file: send them to the server that owns that file. `None`: no route of the table (`/healthz`, `/metrics`, the viewer, routes of `with_route`, unknown paths, another method).

## Tests

```sh
cargo test --release -p magpie-server
```

| what it tests | file |
|---|---|
| the mapping | unit tests |
| OTLP HTTP/gRPC and the query API | `tests/server.rs` |
| the shared JSON examples | `tests/examples.rs` |
| the span list of a trace, one span, and export | `tests/export.rs` |
| tenants | `tests/tenants.rs` |
| API keys and TLS | `tests/auth.rs` (needs the `openssl` command) |
| the write door, the routes and the write places of a program that embeds the server | `tests/write_door.rs`, `tests/embedded_routes.rs`, `tests/ingest_places.rs` |
| the viewer's files and headers, and `--no-ui` | `tests/ui.rs` |
| MCP on `/mcp`, and `--no-mcp` | `tests/mcp.rs` |
| `scripts/send-trace.sh` and `scripts/demo.sh` when a run is not accepted | `tests/scripts.rs` (needs bash and curl) |
| usage and a price file | `tests/usage.rs` |
| import | `tests/import.rs` (it runs the built binary and kills one import in the middle) |
| backup | `tests/backup.rs` (it runs the built binary while a client sends OTLP, and stops and kills backups in the middle) |
| S3 | `tests/s3.rs` (`SKIPPED` without `MINIO_BIN`, see below) |

The viewer alone (Vitest): text only, the search syntax, the marks, the tree, the timeline:

```sh
pnpm --dir web/viewer install
pnpm --dir web/viewer test
```

The e2e run (`run.mjs`), then the viewer in Chromium, Firefox and WebKit on the demo data (`viewer.mjs`). It needs the `openssl` command and Node 24. In the repo root, build the server and the demo data:

```sh
cargo build --release -p magpie-server
node bench/gen.mjs dev
```

Then, in `crates/server/e2e`:

```sh
npm ci
npx playwright install chromium firefox webkit
npm test
```

The S3 tests (`tests/s3.rs`) need a MinIO binary. Without one, `cargo test` prints `SKIPPED` for each of them: that is not a pass.

dl.min.io no longer serves MinIO binaries. Take the one in the Homebrew bottle, and do not install it:

```sh
HOMEBREW_NO_AUTO_UPDATE=1 brew fetch --force-bottle minio
tar -xzf "$(brew --cache --force-bottle minio)" -C /tmp
```

It is now in `/tmp/minio/<version>/bin/minio`. Name it, and run the tests (`-- crash` at the end runs the ones with "crash" in the name):

```sh
export MINIO_BIN=/tmp/minio/2025-10-15T17-29-55Z/bin/minio
cargo test --release -p magpie-server --test s3
```

To also write the two result files:

```sh
S3_CRASH_KILLS=20 \
S3_CRASH_RESULT=$PWD/results/s3-crash-minio.json \
S3_COLD_RESULT=$PWD/results/s3-cold-queries-minio.json \
  cargo test --release -p magpie-server --test s3
```

One bug at a time in the S3 code (a test must fail for each):

```sh
crates/server/tests/s3-planted.sh results/planted-bugs-anu67.jsonl
```

The test program starts its own MinIO on a free port, with a data folder in the temp dir, and servers as processes (`magpie-server --s3 ...`), and talks to them over HTTP. Its keys are fixed test values. One test after another:

- `writer_and_reader_agree`: 400 writes by OTLP (new traces, spans written again, scores, deletes). The read-only server then gives the same answers as the writer (counts, a search, the trace list, sums, one trace, its scores), and the whole store equals a reference kept by the test. While the writes run, every manifest names only objects that are in the bucket already, and the reader always shows one commit. The cleanup runs with a grace time of 1 hour and deletes nothing. Then 25 more traces: page 2 of the span list and of the trace list, asked with the cursor from before, is the same after the reader moved to the newer manifest, and the same as the writer's.
- `killed_writer_restarts_from_bucket`: the writer is killed (`kill -9`) with writes that are accepted and not uploaded. A new writer on an empty folder is refused while the lease is fresh; with `--s3-take-over` it starts. Its store is exactly the first S writes: those up to the log record of the manifest it started from (a delete takes two records). That record is at least what the dead writer had reported as uploaded. So the writes that are lost are those after the last manifest, and no others.
- `second_writer_is_refused_then_takes_over`: a second writer is refused, also when the first one is idle for longer than the lease. With `--s3-take-over` it starts, and the first one answers writes with 503 and "fenced", still answers queries, and makes no more manifests. Its folder is refused while the new writer is alive, and catches up after that.
- `a_folder_and_its_bucket`: the rows of the table above, one by one.
- `gc_and_a_slow_reader`: a reader holds a manifest for longer than the grace time, and the cleanup deletes the files of that manifest. Each answer of the reader after that is the answer of the newest manifest (after its retry) or of the manifest it held; never an error, never another answer. The test fails if no query met a deleted file.
- `cache_stays_under_its_limit`: a cache of 1 MB with blocks of 16 KB on a store that is larger. A thread looks at the cache dir all the time while queries run: never more than the limit plus one block.
- `cold_queries_count_requests`: a new read-only server with an empty cache dir. For 10 queries: the requests and the bytes of the first run, and of the second run, which must send no request. Counts: `results/s3-cold-queries-minio.json` (`S3_COLD_RESULT`).
- `crash_loop`: 20 times (`S3_CRASH_KILLS`), the writer is killed at a random moment while it takes writes and uploads. A new writer starts on an empty folder from the bucket, and its store must be the first S writes: both indexes and the saved sums at one commit, every trace whole, no trace that was deleted. Counts: `results/s3-crash-minio.json`.
- `a_prefix_with_special_characters`: a store under `team%prod` (the servers: a writer, a read-only server, a start on the same folder, a new writer from the bucket) and under six other prefixes with a space, letters that are not ASCII, `#?&=+[]{}` and more. The objects are under exactly the prefix that was given.
- `a_reader_that_refreshes_too_slowly_does_not_start`: `--s3-refresh` above half of the writer's `--s3-gc-grace`.
- `a_big_file_goes_up_in_parts`: 32 MB of text (`S3_LOAD_MB`) in one commit, so that a file of the store is above 10 MiB: a multipart upload. A reader gets a text back byte for byte; a download opens.
- `sync_*` (`tests/s3/sync.rs`, ANU-145): a folder that is behind. It is then what a fresh download gives, file by file, with fewer GETs; it is refused when it holds writes of its own; it ends well after a stop at each step and after 100 kills at random moments (`S3_SYNC_KILLS`); an open reader sees one manifest in each answer, also under deletes, purges and merges.
- `copy_*` (`tests/s3/copy.rs`, ANU-145): `--copy-dir`. No request for a question, the follower after a kill, a bucket that is away, a disk with no room, a damaged file, answers that never go back. Counts of the first question of 8 kinds: `results/anu145-local-copy/first-questions.json` (`S3_COPY_RESULT`).

**The fault tests** (the last group of the list; `docs/S3.md` section 6, F88). A proxy (`crates/s3-fault`) stands between the server and MinIO and makes the faults of a real service on purpose: an error answer, a delay, an answer that is lost AFTER the write happened.

- `a_lost_answer_is_not_an_upload`, `a_lost_renewal_is_not_an_upload`, `a_stop_after_a_lost_answer_says_what_is_in_the_bucket`: the answer to a manifest is lost and a newer commit comes. What the writer reports as uploaded must be in the newest manifest of the bucket at every moment, and a new writer from the bucket has every reported write. `a_lost_answer_of_the_same_manifest_is_found` is their control (no newer commit).
- `a_lost_answer_of_the_start_check`: an answer of the start-up check is lost; the writer starts.
- `a_slow_bucket_does_not_pile_up_open_files`: 40 commits while every file upload waits 10 s.
- `a_writer_cut_off_from_the_bucket`: the status says how far the bucket is behind; after the lease another writer starts with no flag; the first one is fenced when the network is back.
- `an_error_of_the_service_shows_no_url_and_no_key_id`: error answers with a key id, a signed text and a token; none of it in the status, the logs, an answer of the API, or the output of a server that does not start.
- `every_request_is_counted`: `wire` of the status against what the proxy saw.

**Another S3 service, Amazon S3 too.** `S3_TEST_BUCKET=<bucket>` runs the same list against a bucket that is there already: no MinIO is started, and the test sets and prints no key (the servers read the AWS variables of the caller). `S3_TEST_ENDPOINT=<url>` for a service that is not AWS; `S3_TEST_PREFIX` (default: a new one) holds every store of the run, and the run deletes what is under it, so it does not start when the prefix names nothing (`/`) or holds an object already; `S3_TEST_TIME_SCALE` (default 4 there) makes every lease and wait longer. The fault tests need plain HTTP for the proxy and print NOT RUN on AWS. Use the script, which also limits the requests, checks the keys with the AWS CLI and deletes old versions and unfinished uploads: `scripts/s3-real-run.sh` (`docs/S3.md`, section 8). It builds the S3 tests, so it runs in a clone of the repo (at the tag of the server under test) and needs `cargo`. `tests/s3-real-run-check.sh` checks the script and the test program themselves against a MinIO: a stop in the middle (also with `| tee`), a shell trace with canary keys, a prefix that is the whole bucket, a missing permission.

`tests/s3-planted.sh` builds the server with the feature `planted-bugs` and runs the tests once per bug (`MAGPIE_S3_PLANT=<bug>`, a switch in `crates/s3`). The bugs and the tests that caught them: `results/planted-bugs-anu67.jsonl` (12 bugs), and `results/s3-faults-f88/planted.jsonl` for the three bugs of F88 (`ONLY="own-id-is-enough escaped-prefix probe-no-read-back"`). A normal build has no such switch.

`e2e/run.mjs` makes a test CA and a key (`magpie-server keygen`), starts the server on free ports with `--tenants-dir`, `--auth keys` and TLS, and sends one fake agent run (an agent span, two model calls with prompts, a failing tool call) through each of the OpenTelemetry JS exporters (protobuf, JSON, gRPC), with the key and the CA from `OTEL_EXPORTER_OTLP_HEADERS` and `OTEL_EXPORTER_OTLP_CERTIFICATE`. It finds each run through the HTTPS API by a word from its prompt and checks the spans and the trace summary. Then it checks the keys: `401` without a key or with an unknown one; a key of another tenant added to the file while the server runs works within seconds, sees no data (`404`), gets `403` with the first tenant's header and `403` for a write (it is read-only). Last, it stops the server with SIGTERM and checks that it closed the tenant stores. No real model is called: the spans and their GenAI attributes are made up in the script.
