# Sends made-up traffic for N seconds to the two servers of the dashboard check (README.md), so that every panel has
# data: OTLP/HTTP and OTLP/gRPC exports, bad bodies, gRPC errors, counts, searches, gets of a trace, 404s, two tenants.
#   python3 deploy/grafana/check/traffic.py 150
import json, os, struct, subprocess, sys, time, urllib.error, urllib.request

END = time.time() + float(sys.argv[1])
ONE = os.environ.get("ONE", "http://127.0.0.1:14318")   # the server with one store
TEN = os.environ.get("TEN", "http://127.0.0.1:24318")   # the server with --tenants-dir --auth trusted-header
GRPC = os.environ.get("GRPC", "127.0.0.1:14317")        # the gRPC port of the one store


def req(base, path, body=None, headers=None):
    r = urllib.request.Request(base + path, data=body, headers=headers or {})
    try:
        with urllib.request.urlopen(r, timeout=10) as a:
            return a.status
    except urllib.error.HTTPError as e:
        return e.code


def export(base, tenant=None):
    tid = os.urandom(16).hex()
    now = time.time_ns()
    span = {"traceId": tid, "spanId": os.urandom(8).hex(), "name": "agent.run", "kind": 1,
            "startTimeUnixNano": str(now - 5_000_000), "endTimeUnixNano": str(now),
            "attributes": [{"key": "gen_ai.prompt", "value": {"stringValue": "a made-up prompt about a pelican"}}]}
    body = json.dumps({"resourceSpans": [{"resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "traffic"}}]},
                                         "scopeSpans": [{"spans": [span]}]}]}).encode()
    h = {"content-type": "application/json"}
    if tenant:
        h["x-magpie-tenant"] = tenant
    return req(base, "/v1/traces", body, h), tid


def varint(n):
    out = b""
    while n > 0x7F:
        out += bytes([n & 0x7F | 0x80])
        n >>= 7
    return out + bytes([n])


def field(number, data):
    return varint(number << 3 | 2) + varint(len(data)) + data


def grpc_body():
    # ExportTraceServiceRequest { resource_spans { scope_spans { spans { trace_id span_id name kind start end } } } }
    now = time.time_ns()
    span = (field(1, os.urandom(16)) + field(2, os.urandom(8)) + field(5, b"grpc span") + b"\x30\x03"
            + b"\x39" + struct.pack("<Q", now - 5_000_000) + b"\x41" + struct.pack("<Q", now))
    msg = field(1, field(2, field(2, span)))
    return b"\x00" + struct.pack(">I", len(msg)) + msg


def grpc(extra=()):
    a = subprocess.run(["curl", "-s", "-o", "/dev/null", "-D", "-", "--http2-prior-knowledge", "-H", "content-type: application/grpc",
                        "-H", "te: trailers", *extra, "--data-binary", "@-",
                        f"http://{GRPC}/opentelemetry.proto.collector.trace.v1.TraceService/Export"],
                       input=grpc_body(), capture_output=True)
    return a.returncode


seen, tids, n = {}, [], 0
while time.time() < END:
    s, tid = export(ONE)
    tids.append(tid)
    seen[("export", s)] = seen.get(("export", s), 0) + 1
    grpc()
    if n % 5 == 0:
        grpc(["-H", "x-magpie-tenant: acme"])  # INVALID_ARGUMENT: a server with one store has no tenants
        req(ONE, "/v1/traces", b"{not json", {"content-type": "application/json"})  # 400
    for t in ("acme", "globex"):
        s, _ = export(TEN, t)
        seen[("tenant export", s)] = seen.get(("tenant export", s), 0) + 1
    s = req(ONE, "/v1/count", b"{}", {"content-type": "application/json"})
    seen[("count", s)] = seen.get(("count", s), 0) + 1
    req(ONE, "/v1/search", json.dumps({"filter": {"text": {"words": "pelican"}}, "limit": 5}).encode(), {"content-type": "application/json"})
    if len(tids) > 3:
        req(ONE, "/v1/traces/" + tids[-3])
    req(ONE, "/v1/traces/" + "0" * 31 + "1")  # 404
    req(TEN, "/v1/count", b"{}", {"content-type": "application/json", "x-magpie-tenant": "acme"})
    n += 1
    time.sleep(0.5)
print("rounds", n, sorted(seen.items()))
