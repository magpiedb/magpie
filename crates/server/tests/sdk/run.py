"""Sends traces to a magpie-server with real SDKs, as a user does (ANU-97, ANU-98). Used by `tests/sdk.rs`.

    python run.py <case>

The case:
- `otel-events`: the OpenTelemetry GenAI instrumentation of OpenAI (`opentelemetry-instrumentation-openai-v2` 2.3b0,
  `requirements-old.txt`) with `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true`, the conventions 1.30: the
  text goes out as OTLP log events (`gen_ai.user.message`, `gen_ai.choice`), not on the span.
- `otel-latest-events`: 2.4b0 (with `opentelemetry-util-genai` 1.1b0, always the latest conventions) and
  `event_only`: the text goes out as one log event `gen_ai.client.inference.operation.details`.
- `otel-span-only`: the latest conventions with `span_only`: the text is on the span.
- `otel-both`: `span_only`, with two OTLP span exporters on one TracerProvider: to `OTEL_EXPORTER_OTLP_ENDPOINT` and
  to `SECOND_ENDPOINT` (the traces URL of a second store). The page "Send to two stores" shows this code.
- `otel-eval`: a `gen_ai.evaluation.result` event of the GenAI conventions, parented to the span it judges.
- `langfuse-openai`: the Langfuse SDK's OpenAI wrapper (`from langfuse.openai import OpenAI`).
- `langfuse-manual`: the Langfuse SDK's own observations, with user, session, tags, usage and cost.
- `langfuse-both`: the OpenAI wrapper with a TracerProvider of the app given to `Langfuse(tracer_provider=...)`; the
  provider has one more OTLP exporter, to `SECOND_ENDPOINT` (the traces URL of a second store). The page "Send to two
  stores" shows this code.

The model is a fake OpenAI endpoint in this process (no key, no network). The settings come from the environment, as
in the docs: `OTEL_EXPORTER_OTLP_ENDPOINT` (and `OTEL_EXPORTER_OTLP_HEADERS`) for OpenTelemetry, `LANGFUSE_BASE_URL`,
`LANGFUSE_PUBLIC_KEY`, `LANGFUSE_SECRET_KEY` for Langfuse. `PROMPT` and `ANSWER` are the texts. Prints one JSON line:
the trace id.
"""

import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PROMPT = os.environ["PROMPT"]
ANSWER = os.environ["ANSWER"]


def fake_openai():
    """A chat completions endpoint that answers ANSWER, with a usage of 11 input and 7 output tokens."""

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers.get("content-length", "0"))))
            out = json.dumps({
                "id": "chatcmpl-magpie-test",
                "object": "chat.completion",
                "created": 1,
                "model": body["model"],
                "choices": [{"index": 0, "message": {"role": "assistant", "content": ANSWER}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18},
            }).encode()
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)

        def log_message(self, *args):
            pass

    srv = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{srv.server_address[1]}/v1"


def chat(client):
    return client.chat.completions.create(
        model="gpt-4o-mini",
        messages=[{"role": "system", "content": "Answer in one line."}, {"role": "user", "content": PROMPT}],
    )


def otel(case):
    from opentelemetry import _logs, trace
    from opentelemetry.exporter.otlp.proto.http._log_exporter import OTLPLogExporter
    from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
    from opentelemetry.sdk._logs import LoggerProvider
    from opentelemetry.sdk._logs.export import BatchLogRecordProcessor
    from opentelemetry.sdk.trace import TracerProvider
    from opentelemetry.sdk.trace.export import BatchSpanProcessor

    tracer_provider = TracerProvider()
    tracer_provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter()))
    if case == "otel-both":
        tracer_provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter(endpoint=os.environ["SECOND_ENDPOINT"])))
    trace.set_tracer_provider(tracer_provider)
    logger_provider = LoggerProvider()
    logger_provider.add_log_record_processor(BatchLogRecordProcessor(OTLPLogExporter()))
    _logs.set_logger_provider(logger_provider)

    if case == "otel-eval":
        # As the reference scenario of the GenAI conventions (`reference/scenarios/deepeval`): the event is emitted
        # inside the span it judges.
        tracer = trace.get_tracer("magpie.test")
        with tracer.start_as_current_span("chat gpt-4o-mini", attributes={"gen_ai.operation.name": "chat", "gen_ai.input.messages": json.dumps([{"role": "user", "parts": [{"type": "text", "content": PROMPT}]}])}) as span:
            _logs.get_logger("magpie.test.eval").emit(_logs.LogRecord(
                event_name="gen_ai.evaluation.result",
                body="Evaluation result",
                attributes={
                    "gen_ai.evaluation.name": "Relevance",
                    "gen_ai.evaluation.score.value": 0.75,
                    "gen_ai.evaluation.score.label": "relevant",
                    "gen_ai.evaluation.explanation": ANSWER,
                },
            ))
            trace_id = format(span.get_span_context().trace_id, "032x")
    else:
        from openai import OpenAI
        from opentelemetry.instrumentation.openai_v2 import OpenAIInstrumentor

        OpenAIInstrumentor().instrument()
        chat(OpenAI(api_key="not-a-key", base_url=fake_openai()))
        trace_id = None

    tracer_provider.force_flush()
    logger_provider.force_flush()
    tracer_provider.shutdown()
    logger_provider.shutdown()
    return trace_id


def langfuse(case):
    from langfuse import get_client, propagate_attributes

    provider = None
    if case == "langfuse-both":
        from langfuse import Langfuse
        from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter
        from opentelemetry.sdk.trace import TracerProvider
        from opentelemetry.sdk.trace.export import BatchSpanProcessor

        provider = TracerProvider()
        provider.add_span_processor(BatchSpanProcessor(OTLPSpanExporter(endpoint=os.environ["SECOND_ENDPOINT"])))
        Langfuse(tracer_provider=provider)
    lf = get_client()
    if case in ("langfuse-openai", "langfuse-both"):
        from langfuse.openai import OpenAI

        with lf.start_as_current_observation(as_type="span", name="support-agent"):
            with propagate_attributes(user_id="user-lf-1", session_id="session-lf-1", tags=["switch-test"]):
                chat(OpenAI(api_key="not-a-key", base_url=fake_openai()))
            trace_id = lf.get_current_trace_id()
    else:
        with lf.start_as_current_observation(as_type="agent", name="support-agent", input={"question": PROMPT}) as agent:
            with propagate_attributes(user_id="user-lf-2", session_id="session-lf-2", tags=["switch-test", "manual"], metadata={"plan": "pro"}):
                with lf.start_as_current_observation(as_type="generation", name="llm-call", model="gpt-4o-mini", input=[{"role": "user", "content": PROMPT}]) as gen:
                    gen.update(output={"role": "assistant", "content": ANSWER}, usage_details={"input": 11, "output": 7}, cost_details={"input": 0.0011, "output": 0.0007})
                with lf.start_as_current_observation(as_type="tool", name="lookup", input={"order": "A-17"}, level="ERROR", status_message="order not found") as tool:
                    tool.update(output={"found": False})
            agent.update(output=ANSWER)
            trace_id = lf.get_current_trace_id()
    lf.flush()
    lf.shutdown()
    if provider is not None:
        provider.shutdown()
    return trace_id


def main():
    case = sys.argv[1]
    trace_id = otel(case) if case.startswith("otel-") else langfuse(case)
    print(json.dumps({"traceId": trace_id}))


if __name__ == "__main__":
    main()
