#!/usr/bin/env python3
"""Sends a known set of made-up agent traces to magpie-server over OTLP/HTTP (JSON), and prints what it sent.

    python3 e2e/traffic.py --url http://127.0.0.1:4318 [--key mgp_...] [--tenant acme] [--traces 24] [--now-ms N]

Every text is made up (no real data set). The traces are spread over the 3 hours before --now-ms (default: now),
so a Grafana time range of "Last 6 hours" holds all of them. The summary on stdout (JSON) has the counts and sums
that the end-to-end checks also read back from the Magpie API.
"""
import argparse
import hashlib
import json
import sys
import time
import urllib.request

SERVICES = ["checkout-api", "search-api"]
ENVS = ["prod", "staging"]
MODELS = ["model-alpha", "model-beta", "model-gamma"]
PLANS = ["pro", "free"]
QUESTIONS = [
    "where is my kettle order",
    "please refund the blue teapot",
    "change the delivery address for order 4411",
    "is the copper kettle back in stock",
]
ANSWERS = [
    "your kettle ships tomorrow",
    "the refund for the blue teapot is on its way",
    "the address of order 4411 is changed",
    "the copper kettle is back next week",
]


def hexid(seed, n):
    return hashlib.sha256(seed.encode()).hexdigest()[:n]


def attr(k, v):
    if isinstance(v, bool):
        return {"key": k, "value": {"boolValue": v}}
    if isinstance(v, int):
        return {"key": k, "value": {"intValue": str(v)}}
    if isinstance(v, float):
        return {"key": k, "value": {"doubleValue": v}}
    return {"key": k, "value": {"stringValue": str(v)}}


def span(trace_id, span_id, parent, name, start_ms, end_ms, attrs, error=None):
    s = {
        "traceId": trace_id,
        "spanId": span_id,
        "name": name,
        "kind": 1,
        "startTimeUnixNano": str(start_ms * 1_000_000),
        "endTimeUnixNano": str(end_ms * 1_000_000),
        "attributes": [attr(k, v) for k, v in attrs.items()],
        "status": {"code": 2, "message": error} if error else {"code": 1},
    }
    if parent:
        s["parentSpanId"] = parent
    return s


def build(n, now_ms):
    """The traces, grouped by resource (service, environment), and the summary."""
    groups = {}
    summary = {"traces": 0, "spans": 0, "failedTraces": 0, "failedSpans": 0, "inputTokens": 0, "outputTokens": 0,
               "costNanos": 0, "byModel": {}, "byService": {}, "traceIds": [], "slowestTraceId": None, "from": None, "to": None}
    slowest = -1
    for i in range(n):
        service = SERVICES[i % 2]
        env = ENVS[(i // 2) % 2]
        model = MODELS[i % 3]
        plan = PLANS[(i // 3) % 2]
        user = f"user-{i % 4 + 1}"
        trace_id = hexid(f"magpie-grafana-e2e-trace-{i}", 32)
        root_id = hexid(f"root-{i}", 16)
        start = now_ms - 3 * 3600 * 1000 + i * (3 * 3600 * 1000 // n) + 1000
        model_calls = 1 + (i % 4 == 0)  # every 4th trace makes two model calls
        tool_fails = i % 5 == 0  # every 5th trace has a failed tool call
        spans = []
        t = start + 50
        for c in range(model_calls):
            sid = hexid(f"model-{i}-{c}", 16)
            inp, out = 120 + 7 * i + 31 * c, 40 + 3 * i + 11 * c
            cost_nanos = (inp * 3 + out * 15) * 1000  # made-up price, exact nano-dollars
            dur = 400 + 90 * (i % 7) + 25 * c
            spans.append(span(trace_id, sid, root_id, f"chat {model}", t, t + dur, {
                "gen_ai.operation.name": "chat",
                "gen_ai.request.model": model,
                "gen_ai.usage.input_tokens": inp,
                "gen_ai.usage.output_tokens": out,
                "gen_ai.usage.cost": cost_nanos / 1e9,
                "gen_ai.input.messages": json.dumps([{"role": "user", "parts": [{"type": "text", "content": QUESTIONS[i % 4]}]}]),
                "gen_ai.output.messages": json.dumps([{"role": "assistant", "parts": [{"type": "text", "content": ANSWERS[i % 4]}]}]),
                "user.id": user,
                "user.plan": plan,
            }))
            summary["inputTokens"] += inp
            summary["outputTokens"] += out
            summary["costNanos"] += cost_nanos
            m = summary["byModel"].setdefault(model, {"spans": 0, "costNanos": 0, "inputTokens": 0, "outputTokens": 0})
            m["spans"] += 1
            m["costNanos"] += cost_nanos
            m["inputTokens"] += inp
            m["outputTokens"] += out
            t += dur + 20
        tid = hexid(f"tool-{i}", 16)
        tdur = 150 + 1000 * (i % 6)
        spans.append(span(trace_id, tid, root_id, "execute_tool lookup_order", t, t + tdur, {
            "gen_ai.operation.name": "execute_tool",
            "gen_ai.tool.name": "lookup_order",
            "gen_ai.tool.call.arguments": json.dumps({"order": 4400 + i}),
            "gen_ai.tool.call.result": "made-up order store timed out" if tool_fails else f"order {4400 + i} is packed",
        }, error="timeout reading the made-up order store" if tool_fails else None))
        t += tdur + 30
        end = t
        spans.insert(0, span(trace_id, root_id, None, "invoke_agent support-agent", start, end, {
            "gen_ai.operation.name": "invoke_agent",
            "gen_ai.agent.name": "support-agent",
            "user.id": user,
            "session.id": f"session-{i // 2}",
            "user.plan": plan,
            "gen_ai.input.messages": json.dumps([{"role": "user", "parts": [{"type": "text", "content": QUESTIONS[i % 4]}]}]),
            "gen_ai.output.messages": json.dumps([{"role": "assistant", "parts": [{"type": "text", "content": ANSWERS[i % 4]}]}]),
        }))
        groups.setdefault((service, env), []).extend(spans)
        summary["traces"] += 1
        summary["spans"] += len(spans)
        summary["failedTraces"] += 1 if tool_fails else 0
        summary["failedSpans"] += 1 if tool_fails else 0
        summary["traceIds"].append(trace_id)
        s = summary["byService"].setdefault(service, {"traces": 0, "spans": 0})
        s["traces"] += 1
        s["spans"] += len(spans)
        if end - start > slowest:
            slowest, summary["slowestTraceId"] = end - start, trace_id
        summary["from"] = start if summary["from"] is None else min(summary["from"], start)
        summary["to"] = end if summary["to"] is None else max(summary["to"], end)
    body = {"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", svc), attr("deployment.environment.name", env)]},
        "scopeSpans": [{"scope": {"name": "magpie-grafana-e2e", "version": "1"}, "spans": spans}],
    } for (svc, env), spans in sorted(groups.items())]}
    return body, summary


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", required=True)
    ap.add_argument("--key")
    ap.add_argument("--tenant")
    ap.add_argument("--traces", type=int, default=24)
    ap.add_argument("--now-ms", type=int, default=int(time.time() * 1000))
    ap.add_argument("--seed", default="", help="a word that makes other trace ids (for a second store)")
    a = ap.parse_args()
    body, summary = build(a.traces, a.now_ms)
    if a.seed:
        text = json.dumps(body)
        for tid in summary["traceIds"]:
            text = text.replace(tid, hexid(a.seed + tid, 32))
        summary["traceIds"] = [hexid(a.seed + t, 32) for t in summary["traceIds"]]
        summary["slowestTraceId"] = hexid(a.seed + summary["slowestTraceId"], 32)
        body = json.loads(text)
    headers = {"content-type": "application/json"}
    if a.key:
        headers["authorization"] = "Bearer " + a.key
    if a.tenant:
        headers["x-magpie-tenant"] = a.tenant
    req = urllib.request.Request(a.url.rstrip("/") + "/v1/traces", data=json.dumps(body).encode(), headers=headers, method="POST")
    with urllib.request.urlopen(req, timeout=30) as r:
        answer = json.loads(r.read() or b"{}")
    if answer.get("partialSuccess", {}).get("rejectedSpans"):
        print("rejected spans: " + json.dumps(answer), file=sys.stderr)
        sys.exit(1)
    json.dump(summary, sys.stdout)
    print()


if __name__ == "__main__":
    main()
