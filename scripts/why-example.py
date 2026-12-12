#!/usr/bin/env python3
# The example of "Why?" (docs-site/queries/why.mdx, ANU-135): starts magpie-server on a new temp folder (the server
# picks its ports), sends 600 made-up runs of a support agent over OTLP/JSON (150 of them fail at the tool
# issue_refund; in most of those the order was paid with a gift card), and prints the answer of POST /v1/traces/why
# for the failed runs. It counts the first fact again from the runs that it sent, and checks the 400 of a group with
# no condition and the MCP tool why_traces. Then it stops the server and deletes the folder.
#
#   python3 scripts/why-example.py [path of magpie-server]   # default: magpie-server on the PATH
#   python3 scripts/why-example.py target/release/magpie-server | jq '.facts[].fact'
#
# Python 3.9 or later, no packages.
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

START = 1_796_895_000_000  # 2026-12-10 09:30 UTC
RUNS, FAILED = 600, 150


def attr(k, v):
    return {"key": k, "value": {"intValue": str(v)} if isinstance(v, int) else {"stringValue": v}}


def make():
    """The runs: (trace id, failed, paid with, its spans). A fixed seed: the same runs each time."""
    r = random.Random(135)
    bad = set(r.sample(range(RUNS), FAILED))
    out = []
    for i in range(RUNS):
        failed = i in bad
        paid = "gift card" if r.random() < (0.74 if failed else 0.02) else r.choice(["visa", "mastercard", "paypal"])
        trace = f"{r.getrandbits(128):032x}"
        start = START + i * 60_000
        ns = lambda ms: str((start + ms) * 1_000_000)
        order = f"A-{r.randrange(10_000, 99_999)}"
        spans = []

        def span(n, parent, name, at, took, attrs, error=None):
            s = {"traceId": trace, "spanId": f"{n:02x}{trace[:14]}", "name": name, "kind": 1, "startTimeUnixNano": ns(at), "endTimeUnixNano": ns(at + took),
                 "attributes": attrs, "status": {"code": 2, "message": error} if error else {"code": 1}}
            if parent:
                s["parentSpanId"] = f"{parent:02x}{trace[:14]}"
            spans.append(s)

        def tool(n, name, at, took, args, result, error=None):
            attrs = [attr("gen_ai.operation.name", "execute_tool"), attr("gen_ai.tool.name", name), attr("gen_ai.tool.call.arguments", json.dumps(args))]
            span(n, 1, f"execute_tool {name}", at, took, attrs + ([attr("gen_ai.tool.call.result", json.dumps(result))] if result else []), error)

        def chat(n, at, text):
            span(n, 1, "chat gpt-4o", at, 400, [attr("gen_ai.operation.name", "chat"), attr("gen_ai.request.model", "gpt-4o"), attr("gen_ai.output.messages", text),
                                                attr("gen_ai.usage.input_tokens", r.randrange(180, 260)), attr("gen_ai.usage.output_tokens", r.randrange(15, 40))])

        span(1, None, "invoke_agent support", 0, 3000, [attr("gen_ai.operation.name", "invoke_agent"), attr("gen_ai.agent.name", "support")])
        chat(2, 100, f"Let me look at order {order}.")
        status = r.choice(["delivered", "shipped", "returned"])
        tool(3, "lookup_order", 600, 200, {"order_id": order}, {"order": order, "status": status, "total": f"{r.randrange(5, 200)}.{r.randrange(10, 99)}", "paid_with": paid})
        if r.random() < 0.5:
            tool(4, "read_policy", 900, 100, {"topic": "refund"}, {"days": 30})
        tool(5, "issue_refund", 1200, 300, {"order_id": order}, None if failed else {"refund": "ok"}, "refund refused: no card on this payment" if failed else None)
        chat(6, 1600, "Sorry, I could not refund this order." if failed else "Your refund is on its way.")
        out.append((trace, failed, paid, spans))
    return out


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else "magpie-server"
    folder = tempfile.mkdtemp(prefix="magpie-why-example-")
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
            sys.exit("why-example: the server stopped before its start line")

        def post(path, body, headers=None):
            h = {"content-type": "application/json", **(headers or {})}
            req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=json.dumps(body).encode(), headers=h)
            try:
                with urllib.request.urlopen(req, timeout=60) as r:
                    return r.status, json.loads(r.read())
            except urllib.error.HTTPError as e:
                return e.code, json.loads(e.read())

        runs = make()
        for i in range(0, RUNS, 100):
            spans = [s for run in runs[i:i + 100] for s in run[3]]
            status, body = post("/v1/traces", {"resourceSpans": [{"resource": {"attributes": [attr("service.name", "support")]}, "scopeSpans": [{"spans": spans}]}]})
            assert status == 200, (status, body)
        # The spans can be read after the next commit (about 1 s).
        for _ in range(150):
            status, body = post("/v1/traces/find", {"limit": 0})
            if body.get("count") == RUNS:
                break
            time.sleep(0.2)
        assert body["count"] == RUNS, body
        question = {"a": {"filter": {"hasError": True, "from": START}}}
        status, why = post("/v1/traces/why", question)
        assert status == 200, (status, why)
        # The counts of the first fact, from the runs that were sent.
        count = lambda failed: sum(paid == "gift card" for _, f, paid, _ in runs if f == failed)
        fact = why["facts"][0]
        assert (fact["a"], fact["b"]) == ({"with": count(True), "of": FAILED}, {"with": count(False), "of": RUNS - FAILED}), fact
        assert "gift card" in fact["fact"], fact
        status, body = post("/v1/traces/why", {"a": {}})
        assert (status, body) == (400, {"error": "invalid query: why: the group a has no condition: give it a filter or traceIds"}), (status, body)
        call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "why_traces", "arguments": question}}
        status, body = post("/mcp", call, {"accept": "application/json, text/event-stream", "mcp-protocol-version": "2025-06-18"})
        mcp = json.loads(body["result"]["content"][0]["text"])
        assert (mcp["facts"], mcp["errors"]) == (why["facts"], why["errors"]), mcp
        print(json.dumps(why, separators=(",", ":")))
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
