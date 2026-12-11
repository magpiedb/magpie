# Untimed check of ANU-113 with real Python clients: a wrong key and a body of 1, 4, 20 MB, 10 tries each.
import logging, sys, time, urllib.request, urllib.error
import requests

port, key = int(sys.argv[1]), sys.argv[2]
url = f"http://127.0.0.1:{port}/v1/traces"
MB = 1_000_000

def by_urllib(body):
    req = urllib.request.Request(url, data=body, method="POST", headers={"content-type": "application/x-protobuf", "authorization": f"Bearer {key}"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return str(r.status)
    except urllib.error.HTTPError as e:
        return str(e.code)
    except Exception as e:
        return type(e).__name__ + ": " + str(getattr(e, "reason", e))[:60]

def by_requests(body):
    try:
        r = requests.post(url, data=body, headers={"content-type": "application/x-protobuf", "authorization": f"Bearer {key}"}, timeout=30)
        return str(r.status_code)
    except Exception as e:
        return type(e).__name__

for name, f in [("urllib", by_urllib), ("requests", by_requests)]:
    for size in (MB, 4 * MB, 20 * MB):
        body = b"x" * size
        out = [f(body) for _ in range(10)]
        counts = {k: out.count(k) for k in sorted(set(out))}
        print(f"{name} {size // MB} MB: {counts}")

# The OpenTelemetry Python exporter: spans with a large attribute, so the request is about the size.
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter
from opentelemetry.exporter.otlp.proto.http.trace_exporter import OTLPSpanExporter

class Grab(logging.Handler):
    def __init__(self):
        super().__init__(); self.lines = []
    def emit(self, rec):
        self.lines.append(rec.getMessage())
grab = Grab()
logging.getLogger("opentelemetry").addHandler(grab)
logging.getLogger("opentelemetry").setLevel(logging.INFO)
mem = InMemorySpanExporter()
tp = TracerProvider(); tp.add_span_processor(SimpleSpanProcessor(mem))
tracer = tp.get_tracer("check")
for size in (MB, 4 * MB, 20 * MB):
    mem.clear()
    for i in range(size // (500_000)):
        with tracer.start_as_current_span("s") as s:
            s.set_attribute("gen_ai.prompt", "x" * 500_000)
    spans = mem.get_finished_spans()
    out = []
    for _ in range(10):
        grab.lines.clear()
        exp = OTLPSpanExporter(endpoint=url, headers={"authorization": f"Bearer {key}"}, timeout=10)
        t = time.monotonic()
        exp.export(spans)
        took = time.monotonic() - t
        text = " | ".join(grab.lines)
        kind = "401" if "401" in text else ("connection error" if ("Connection" in text or "retry" in text.lower() or "Transient" in text) else text[:80] or "no log")
        out.append(kind)
        exp.shutdown()
    counts = {k: out.count(k) for k in sorted(set(out))}
    print(f"otel exporter {len(spans)} spans (~{size // MB} MB): {counts}")
