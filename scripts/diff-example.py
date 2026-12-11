#!/usr/bin/env python3
# The example of run diff (docs-site/queries/diff.mdx, ANU-110): starts magpie-server on a new temp folder (the
# server picks its ports), sends two made-up runs of a support agent over OTLP/JSON (in run b the tool lookup_order
# fails after 7.3 s), and prints the answer of POST /v1/traces/diff. It also checks the 404 of a trace with no span,
# the 400 of a wrong body and the MCP tool diff_traces. Then it stops the server and deletes the folder.
#
#   python3 scripts/diff-example.py [path of magpie-server]   # default: magpie-server on the PATH
#   python3 scripts/diff-example.py target/release/magpie-server | jq '.firstDifference'
#
# Python 3.9 or later, no packages.
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

A, B = "4bf92f3577b34da6a3ce929d0e0e4736", "0af7651916cd43dd8448eb211c80319c"


def attr(k, v):
    return {"key": k, "value": {"intValue": str(v)} if isinstance(v, int) else {"stringValue": v}}


def run(trace, ok):
    """One run as OTLP/JSON: the agent, a model call, the tool lookup_order, and the answer of a last model call."""
    ns = lambda ms: str((1_796_895_000_000 + ms) * 1_000_000)
    sid = lambda n: f"{n:02x}{trace[:14]}"

    def span(n, parent, name, start, end, attrs, status):
        s = {"traceId": trace, "spanId": sid(n), "name": name, "kind": 1, "startTimeUnixNano": ns(start), "endTimeUnixNano": ns(end), "attributes": attrs, "status": status}
        if parent:
            s["parentSpanId"] = sid(parent)
        return s

    fine = {"code": 1}
    tool = [attr("gen_ai.operation.name", "execute_tool"), attr("gen_ai.tool.name", "lookup_order"), attr("gen_ai.tool.call.arguments", '{"order_id": "A-17"}')]
    if ok:
        tool.append(attr("gen_ai.tool.call.result", "shipped on monday"))
    answer = "your order shipped on monday" if ok else "sorry, I could not look it up"
    model = lambda tokens_in, tokens_out: [attr("gen_ai.operation.name", "chat"), attr("gen_ai.request.model", "gpt-4o"), attr("gen_ai.usage.input_tokens", tokens_in), attr("gen_ai.usage.output_tokens", tokens_out)]
    spans = [
        span(1, None, "invoke_agent support", 0, 4000 if ok else 9000, [attr("gen_ai.operation.name", "invoke_agent"), attr("gen_ai.agent.name", "support")], fine),
        span(2, 1, "chat gpt-4o", 100, 600, model(200, 20), fine),
        span(3, 1, "execute_tool lookup_order", 700, 900 if ok else 8000, tool, fine if ok else {"code": 2, "message": "lookup timed out"}),
        span(4, 1, "chat gpt-4o", 1000 if ok else 8100, 1500 if ok else 8600, model(260, 30) + [attr("gen_ai.output.messages", answer)], fine),
    ]
    return {"resourceSpans": [{"resource": {"attributes": [attr("service.name", "support")]}, "scopeSpans": [{"spans": spans}]}]}


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else "magpie-server"
    folder = tempfile.mkdtemp(prefix="magpie-diff-example-")
    server = subprocess.Popen([binary, "--dir", os.path.join(folder, "store"), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    try:
        port = None
        for line in server.stderr:
            m = re.search(r"OTLP/HTTP and query API on http://127\.0\.0\.1:(\d+)", line)
            if m:
                port = int(m.group(1))
                break
        if port is None:
            sys.exit("diff-example: the server stopped before its start line")

        def post(path, body, headers=None):
            h = {"content-type": "application/json", **(headers or {})}
            req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=json.dumps(body).encode(), headers=h)
            try:
                with urllib.request.urlopen(req, timeout=30) as r:
                    return r.status, json.loads(r.read())
            except urllib.error.HTTPError as e:
                return e.code, json.loads(e.read())

        for trace, ok in [(A, True), (B, False)]:
            status, body = post("/v1/traces", run(trace, ok))
            assert status == 200, (status, body)
        # The spans can be read after the next commit (about 1 s): until then a run has no span (404).
        for _ in range(150):
            status, diff = post("/v1/traces/diff", {"a": A, "b": B})
            if status != 404:
                break
            time.sleep(0.2)
        assert status == 200, (status, diff)
        status, body = post("/v1/traces/diff", {"a": A, "b": "ffffffffffffffffffffffffffffffff"})
        assert (status, body) == (404, {"error": "invalid query: diff: trace b not found: no span has its trace id"}), (status, body)
        status, body = post("/v1/traces/diff", {"a": A, "b": B, "maxSteps": 0})
        assert (status, body) == (400, {"error": "invalid query: diff: maxSteps must be from 1 to 2000"}), (status, body)
        call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "diff_traces", "arguments": {"a": A, "b": B}}}
        status, body = post("/mcp", call, {"accept": "application/json, text/event-stream", "mcp-protocol-version": "2025-06-18"})
        mcp = json.loads(body["result"]["content"][0]["text"])
        assert mcp["firstDifference"]["summary"] == diff["firstDifference"]["summary"], mcp
        print(json.dumps(diff, separators=(",", ":")))
    finally:
        server.terminate()
        try:
            server.wait(20)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
        shutil.rmtree(folder, ignore_errors=True)


if __name__ == "__main__":
    main()
