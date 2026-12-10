# Send traces with OpenTelemetry

`magpie-server` takes traces over OTLP, the protocol of OpenTelemetry. So any app, in any language, with any framework that sends OpenTelemetry spans can send them to Magpie. You do not need a Magpie package in your app.

Start a server first ([quick-start.md](quick-start.md)).

## The endpoints

| protocol | address | content |
|---|---|---|
| OTLP/HTTP | `http://127.0.0.1:4318/v1/traces` | protobuf (`application/x-protobuf`) or JSON (`application/json`), plain or gzip |
| OTLP/gRPC | `127.0.0.1:4317` | protobuf, plain or gzip |

These are the standard OTLP ports. Change them with `--http-addr` and `--grpc-addr`.

Magpie stores traces only. Metrics and logs sent to the same address (`/v1/metrics`, `/v1/logs`, or gRPC) get `200` and are not stored: see "What the server answers".

## Point your app at Magpie

Most OpenTelemetry SDKs read these environment variables, with no code change:

```sh
# OTLP/HTTP with protobuf (the default of most SDKs); JSON is http/json, which the Python SDK does not have
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
# or OTLP/gRPC
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317 OTEL_EXPORTER_OTLP_PROTOCOL=grpc
```

The `grpc` line works only when the SDK makes its exporter from these variables (for example the Node `NodeSDK` with no `traceExporter`, or Python's `opentelemetry-instrument`). An exporter made in the code speaks the protocol of its package, whatever these variables say. The Vercel AI SDK setup of the server README makes an HTTP exporter that reads the address from these variables: with it, use the `http/protobuf` line and port 4318, or no span is stored. The LangChain, LlamaIndex and OpenAI Agents setups have the HTTP address in their code.

With API keys and TLS on the server ([operations.md](operations.md)), add the key and the CA that signed the server's certificate (`%20` is a space):

<!-- check: skip -->
```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=https://magpie-host:4318
export OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20mgp_..."
export OTEL_EXPORTER_OTLP_CERTIFICATE=ca.pem
```

The OpenTelemetry JS exporters (protobuf, JSON and gRPC) are tested this way, with a key and TLS (`crates/server/e2e/`).

## An example: an app in Python

<!-- check: server magpie-server --dir ./traces -->

This app makes one agent run by hand: an agent span with a model call inside. A real app gets such spans from its framework or from an instrumentation library.

```sh
uv venv --quiet --allow-existing .otel && uv pip install --quiet --python .otel/bin/python opentelemetry-sdk opentelemetry-exporter-otlp-proto-http opentelemetry-exporter-otlp-proto-grpc
cat > agent.py <<'EOF'
import json, sys
from opentelemetry import trace
from opentelemetry.sdk.resources import Resource
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor

if sys.argv[1:] == ["grpc"]:
    from opentelemetry.exporter.otlp.proto.grpc.trace_exporter import OTLPSpanExporter
else:
    from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter

provider = TracerProvider(resource=Resource.create({"service.name": "support-bot", "deployment.environment.name": "prod"}))
provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter()))  # reads OTEL_EXPORTER_OTLP_ENDPOINT
tracer = provider.get_tracer("my-agent")

with tracer.start_as_current_span("invoke_agent support") as agent:
    agent.set_attribute("gen_ai.operation.name", "invoke_agent")
    agent.set_attribute("user.id", "user-7")
    agent.set_attribute("session.id", "chat-42")
    with tracer.start_as_current_span("chat gpt-4o") as llm:
        llm.set_attribute("gen_ai.operation.name", "chat")
        llm.set_attribute("gen_ai.request.model", "gpt-4o")
        llm.set_attribute("gen_ai.usage.input_tokens", 120)
        llm.set_attribute("gen_ai.usage.output_tokens", 40)
        llm.set_attribute("gen_ai.input.messages", json.dumps(
            [{"role": "user", "parts": [{"type": "text", "content": "Where is my parcel?"}]}]))
        llm.set_attribute("gen_ai.output.messages", json.dumps(
            [{"role": "assistant", "parts": [{"type": "text", "content": "It arrives on Monday."}]}]))

provider.shutdown()  # sends the spans that wait in the batch
EOF
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 .otel/bin/python agent.py        # OTLP/HTTP, protobuf
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317 .otel/bin/python agent.py grpc   # OTLP/gRPC
sleep 2   # new spans are searchable after the next commit
```

Two runs went in: one over HTTP, one over gRPC. Find them by a word of the prompt (`jq` only makes the answer short):

```sh
curl -s localhost:4318/v1/traces/find -d '{"anySpan": [{"text": {"words": "parcel"}}], "previewChars": 60}' \
  | jq -c '.count, (.traces[] | {name, userId, sessionId, spanCount, inputTokens, outputTokens, inputPreview, outputPreview})'
```

```json
2
{"name":"invoke_agent support","userId":"user-7","sessionId":"chat-42","spanCount":2,"inputTokens":120,"outputTokens":40,"inputPreview":"user: Where is my parcel?","outputPreview":"assistant: It arrives on Monday."}
{"name":"invoke_agent support","userId":"user-7","sessionId":"chat-42","spanCount":2,"inputTokens":120,"outputTokens":40,"inputPreview":"user: Where is my parcel?","outputPreview":"assistant: It arrives on Monday."}
```

The Python SDK also sends the last batch when Python exits normally: without the `provider.shutdown()` line, every run was stored. In a process that does not exit normally, such as a worker that never ends, call `provider.force_flush()` after each run.

## From an agent framework

The setups for the OpenAI Agents SDK, the Vercel AI SDK, LangChain and LangGraph, LlamaIndex, Mastra, and Claude Code with the Claude Agent SDK are in [`crates/server/README.md`, "From an agent framework"](../../crates/server/README.md#from-an-agent-framework). They come from each project's docs. The Vercel AI SDK, LangChain and LangGraph, and LlamaIndex setups were run against Magpie with a fake model. On 2026-12-07 the OpenAI Agents SDK (against a local mock of the OpenAI API) and the Claude Agent SDK were run too. The Mastra setup is not tested. The README also shows how each framework gives a trace its `userId` and `sessionId`: LangChain's `metadata` does not.

- **LangChain and LangGraph**: before a short script ends, call `wait_for_all_tracers()` (from `langchain_core.tracers.langchain`) and then `provider.force_flush()`. LangSmith makes the spans in a thread of its own after the run. Without the wait, `force_flush()` and then `shutdown()` stored no span in 3 of 3 runs.
- **LlamaIndex**: two ways are tested. The OpenInference instrumentation (`openinference-instrumentation-llama-index`) gives the text, the kind of each span, the model and the tokens. LlamaIndex's own `llama-index-observability-otel` gives the text only.
- **Claude Code and the Claude Agent SDK**: set `OTEL_LOG_USER_PROMPTS=1`. Without it, Claude Code sends the prompt as `<REDACTED>`, and a search does not find it. The `userId` of these spans is an id of the Claude Code install: for your own user id, set `OTEL_RESOURCE_ATTRIBUTES=enduser.id=alice` and find the runs with `{"root": {"attributes": {"enduser.id": "alice"}}}`.

`magpie-server setup --dir <the folder of your app>` reads its `package.json`, `pyproject.toml`, `requirements.txt` or `Cargo.toml`, and prints the setup of its framework from that list (or the variables above), with whether it was tested. It changes no file. In 0.1.0 it prints an older code for the Vercel AI SDK, with no `sdk` to shut down: use the code of the README. Then `magpie-server doctor` checks the server: [`crates/server/README.md`, "Check and set up from the terminal"](../../crates/server/README.md#check-and-set-up-from-the-terminal).

## From an OpenTelemetry Collector

Add Magpie as one more exporter. Tested on 2026-12-07 with `otelcol` 0.166.0, over HTTP and gRPC, with and without a key and TLS.

```yaml
receivers:
  otlp:
    protocols: { grpc: {}, http: {} }
exporters:
  otlp_http/magpie:
    endpoint: https://magpie-host:4318    # the exporter adds /v1/traces
    headers: { authorization: "Bearer ${env:MAGPIE_KEY}" }
    tls: { ca_file: ca.pem }              # not needed for a certificate of a public CA
service:
  pipelines:
    traces:
      receivers: [otlp]
      exporters: [otlp_http/magpie]       # add it to the list of your other exporters
```

For gRPC, use the exporter `otlp_grpc` with `endpoint: magpie-host:4317`. To a server with no TLS, add `tls: { insecure: true }`: else the Collector tries TLS, logs `tls: first record does not look like a TLS handshake`, and drops the spans. An `http://` in the endpoint does not turn TLS off. The old names `otlphttp` and `otlp` work too, with a warning that they are deprecated.

## What Magpie keeps

Each OpenTelemetry span becomes one Magpie span. Magpie reads the [GenAI semantic conventions](https://github.com/open-telemetry/semantic-conventions-genai) (release v0.1.0), older GenAI names, and some names of OpenInference and the Vercel AI SDK. The first name it finds wins.

| Magpie field | comes from (the main names) |
|---|---|
| `traceId`, `spanId`, `parentSpanId` | the OTLP ids, as lower-case hex |
| `startedAt`, `endedAt` | the OTLP times, in ms. A span with no end time is still running. |
| `name` | the span name |
| `kind` | `gen_ai.operation.name`: `chat` and other model calls are `model_generation`, `execute_tool` is `tool_call`, `invoke_agent` is `agent_run`. Other names stay as they are. Without it: OpenInference, Vercel, then the OTel span kind. |
| `model` | `gen_ai.response.model`, else `gen_ai.request.model` |
| `inputTokens`, `outputTokens` | `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, on model calls and embeddings only |
| `input`, `output` | `gen_ai.input.messages` (with `gen_ai.system_instructions`) and `gen_ai.output.messages`; else tool arguments and results, `gen_ai.prompt`, `gen_ai.completion`, OpenInference `input.value` and `output.value`, the names where some agent frameworks keep their text (Claude Code, Pydantic AI, LlamaIndex's own package; since mapping 3), and span events |
| `userId`, `sessionId` | `user.id`, `session.id` (also `gen_ai.conversation.id`), on the span or on the resource. The README shows how each framework sets them ("From an agent framework"). |
| `service`, `environment` | resource `service.name`, `deployment.environment.name` |
| `status`, `error` | status ERROR with its message; else the first exception event |
| `attributes` | every other span attribute; the other resource attributes under `resource` |
| `events` | every span event |

The full table (cached and reasoning tokens, time to first token, cost, every name that is read): [`crates/server/README.md`, "Mapping"](../../crates/server/README.md#mapping-opentelemetry-span---magpie-span).

Some rules to know:

- **Text is made readable.** A message list becomes one `role: text` line per message (you saw `user: Where is my parcel?` above). Other JSON objects become `key: value` lines.
- **Tokens come from model calls only.** An agent span reports the sum of the model calls under it. Magpie does not count those tokens twice. The agent's own numbers stay in its attributes.
- **Cost.** The GenAI conventions have no cost attribute. Magpie reads `gen_ai.usage.cost` and OpenInference `llm.cost.*`. Or give the server a price table (`--prices`), and it computes the cost of each model call: [`crates/server/README.md`, "Cost"](../../crates/server/README.md#cost).
- **A retry does not make a copy.** Spans are written with `upsert`: a span with the same trace id and span id replaces the one before.
- **A bad span is refused alone.** A span with bad ids, no start time, an end before its start, or (in OTLP/JSON) a value that is wrong for its field is refused. The answer is `200` with `partialSuccess`, and the other spans are stored. The message names the span by its number and the field, never the value.
- **A text cut inside an emoji is kept.** The half character is stored as U+FFFD (`�`), as the protobuf exporters send it, and `partialSuccess` says how many there were. `"NaN"` and `"Infinity"` in a JSON `doubleValue` are kept as those values. The rules per value: [`crates/server/README.md`, "Send traces to it"](../../crates/server/README.md#send-traces-to-it).
- **Every stored span has `magpie.mapping`** (3 in 0.1.0, 4 in the next release) in its attributes: the version of the mapping. The GenAI conventions are still in development. When they change, the mapping gets a new version. Spans that are stored keep the old one.

**Not stored:** span links, `traceState`, flags, dropped counts, scope attributes, schema URLs. `tags` are never set from OTLP: OpenTelemetry has no standard name for them.

## What the server answers

| answer | meaning | does the SDK send it again? |
|---|---|---|
| `200` (gRPC `OK`) | stored; with `partialSuccess`, some spans were refused, or some characters were replaced (`rejectedSpans` `0`) | no |
| `400` | the body cannot be read | no |
| `401`, `403` | no key, a wrong key, or no `write` right | no |
| `413` | the request is too large (body, spans, lists) | no |
| `415` | the content type or encoding is not known | no |
| `429` (gRPC `UNAVAILABLE`) | too many writes at once | yes |
| `503` (gRPC `UNAVAILABLE`) | the store cannot write now (for example, the disk is full) | yes |

**Metrics and logs** (`POST /v1/metrics`, `POST /v1/logs` and their gRPC services) get `200` (gRPC `OK`) with `partialSuccess`: every data point or log record is counted as rejected, and the message says `Magpie stores traces only`. Nothing is stored, and the SDK does not send them again. Before, these routes answered `404`, and the OpenTelemetry Python SDK logged `Failed to export metrics batch code: 404` at every export (OpenLIT sends metrics by default). To stop them, set `OTEL_METRICS_EXPORTER=none` and `OTEL_LOGS_EXPORTER=none` in the app (OpenLIT: `disable_metrics=True`, `disable_events=True`). Keys, tenants, the body limit and `429` hold as for traces.

The largest request is 64 MiB by default (`--max-body-bytes 67108864`, the default that the OTLP spec recommends). That takes an SDK's full batch with the default settings: 512 spans of 50 KB each, about 26 MB, over HTTP and gRPC (`crates/server/tests/sdk_batch.rs`). For larger batches, raise `--max-body-bytes`, or send fewer spans per export (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`). A `413` is not sent again: the batch is lost.

All errors and their limits: [operations.md, "What an error means"](operations.md#what-an-error-means).

## Import old traces

Traces from before, in files (OTLP/JSON of the Collector's `file` exporter, LangSmith runs, or a Magpie export), go in with `magpie-server import`: [operations.md, "Import"](operations.md#import).
