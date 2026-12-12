#!/usr/bin/env python3
"""Makes the writes and the questions of the 0.1.0 -> new check (made-up text only, fixed seeds).

gen.py <out folder>: writes.jsonl (calls of the library), otlp.jsonl (the same runs as calls of the server),
queries.jsonl (questions for every door), more-writes.jsonl and more-otlp.jsonl (what the new code writes later)."""
import json, random, sys, os

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
T0, MIN, HOUR, DAY = 1764000000000, 60_000, 3_600_000, 86_400_000
WORDS = ("order refund invoice shipping damaged kettle lamp policy manager window answer account password reset email "
         "address delivery courier warehouse stock price discount voucher garden chair table blue green red small large "
         "customer agent handoff weather flight hotel booking city train ticket seat meal doctor appointment clinic "
         "report summary translate sentence poem recipe flour sugar oven minutes degrees battery screen phone laptop").split()
RARE = ["zephyrine", "quixotry", "marmalade", "obelisk", "kumquat", "ORD-12345678", "e-mail", "naïve", "Straße", "REFUNDED", "refunding"]
SCRIPTS = ["人人生而自由，在尊严和权利上一律平等。", "すべての人間は、生まれながらにして自由であり", "모든 인간은 태어날 때부터 자유로우며",
           "يولد جميع الناس أحرارًا متساوين", "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกัน", "a smile \U0001F600 and a family \U0001F468‍\U0001F469‍\U0001F467", "line one\nline two\ttab \"quoted\" back\\slash"]
MODELS = ["gpt-4o", "claude-sonnet-4", "gpt-4o-mini", "made-up-large", "made-up-small"]
TOOLS = ["lookup_order", "issue_refund", "search_web", "send_email", "get_weather"]
ERRORS = ["timeout after 5000 ms", "refund refused by policy", "connection reset by peer", "rate limit: try again in 20 s"]
SERVICES, ENVS = ["checkout", "support", "travel"], ["prod", "staging", "dev"]


TEXT = float(os.environ.get("TEXT", "1"))


def text(r, n):
    n = max(1, int(n * TEXT))
    w = [r.choice(WORDS) for _ in range(n)]
    if r.random() < .12: w.insert(r.randrange(len(w) + 1), r.choice(RARE))
    if r.random() < .06: w.insert(r.randrange(len(w) + 1), r.choice(SCRIPTS))
    if r.random() < .05: w.insert(r.randrange(len(w) + 1), f"write to {r.choice(WORDS)}.{r.choice(WORDS)}@example.com now")
    if r.random() < .10: w.insert(r.randrange(len(w) + 1), "refund policy applies")
    return " ".join(w)


def hexid(r, n): return "".join(r.choice("0123456789abcdef") for _ in range(n))


def trace(r, i, t0=T0, tag="old"):
    """One made-up run: an agent span, model calls, tool calls, sometimes an error, a retry, long repeated texts."""
    tid, user, sess = hexid(r, 32), f"user-{r.randrange(60)}", (f"session-{i // 4}" if r.random() < .7 else None)
    start = t0 + i * 97_000 + r.randrange(50_000)
    svc, env = r.choice(SERVICES), r.choice(ENVS)
    root = {"traceId": tid, "spanId": hexid(r, 16), "name": r.choice(["support-agent", "travel-agent", "planner"]), "kind": "agent_run", "userId": user,
            "service": svc, "environment": env, "tags": r.sample(["beta", "vip", "nightly", tag], r.randrange(0, 4)), "startedAt": start,
            "input": text(r, r.randrange(4, 60)), "output": text(r, r.randrange(4, 60)), "status": "ok",
            "attributes": {"plan": r.choice(["free", "pro"]), "nested": {"level": r.randrange(5), "ok": r.random() < .5}, "ratio": r.randrange(8) / 4}}
    if sess: root["sessionId"] = sess
    spans, t = [root], start
    history = ""
    for k in range(r.randrange(1, 5)):
        t += r.randrange(1, 900)
        ask = text(r, r.randrange(10, 80))
        history += "\n" + ask
        llm = {"traceId": tid, "spanId": hexid(r, 16), "parentSpanId": root["spanId"], "name": "chat", "kind": "model_generation", "model": r.choice(MODELS), "userId": user,
               "service": svc, "environment": env, "startedAt": t, "endedAt": t + r.randrange(20, 4000), "inputTokens": r.randrange(10, 9000), "outputTokens": r.randrange(1, 900),
               "input": history.strip(), "output": text(r, r.randrange(5, 50)), "status": "ok"}
        if r.random() < .5: llm["cost"] = r.randrange(1, 4_000_000) / 1e9
        if r.random() < .3: llm["cacheReadTokens"] = r.randrange(0, llm["inputTokens"])
        if r.random() < .3: llm["reasoningTokens"] = r.randrange(0, llm["outputTokens"] + 1)
        if r.random() < .4: llm["timeToFirstTokenMs"] = r.randrange(1, 900)
        if r.random() < .2: llm["inputCost"], llm["outputCost"] = 0.001, 0.0025
        if r.random() < .1: llm["events"] = [{"name": "gen_ai.choice", "time": t + 5, "attributes": {"index": 0}}]
        spans.append(llm)
        if r.random() < .7:
            t += r.randrange(1, 500)
            bad = r.random() < .25
            tool = {"traceId": tid, "spanId": hexid(r, 16), "parentSpanId": llm["spanId"], "name": r.choice(TOOLS), "kind": "tool_call", "service": svc, "environment": env, "startedAt": t,
                    "endedAt": t + r.randrange(1, 3000), "input": json.dumps({"order": r.randrange(1000, 1100), "note": text(r, 4)}), "output": "" if bad else text(r, 12),
                    "attributes": {"attempt": r.randrange(3), "tool.mode": r.choice(["fast", "slow"])}}
            tool["status"] = "error" if bad else "ok"
            if bad: tool["error"] = r.choice(ERRORS)
            spans.append(tool)
    if r.random() < .04:  # a long context, repeated in the trace (what `pieces` keeps once)
        big = " ".join(text(r, 40) for _ in range(60))
        for s in spans[1:3]: s["input"] = big + "\n" + s["input"]
    if r.random() < .95: root["endedAt"] = max(s.get("endedAt", 0) for s in spans[1:]) + r.randrange(1, 60)
    return spans


def scores(r, spans):
    res, tid, at = [], spans[0]["traceId"], spans[0]["startedAt"]
    if r.random() < .5: res.append({"traceId": tid, "name": "quality", "value": r.randrange(0, 101) / 100, "at": at + 9, "source": r.choice(["human", "llm-judge"]), "evalId": f"eval-{r.randrange(3)}"})
    if r.random() < .3: res.append({"traceId": tid, "spanId": spans[-1]["spanId"], "name": "helpful", "value": float(r.random() < .6), "type": "boolean", "at": at + 10})
    if r.random() < .3: res.append({"traceId": tid, "name": "tone", "label": r.choice(["polite", "rude", "neutral"]), "at": at + 11, "comment": text(r, 6)})
    if spans[0].get("sessionId") and r.random() < .2: res.append({"sessionId": spans[0]["sessionId"], "name": "resolved", "value": 1.0, "type": "boolean", "at": at + 12, "authorId": "judge-1"})
    return res


def ot(v):
    if isinstance(v, bool): return {"boolValue": v}
    if isinstance(v, int): return {"intValue": str(v)}
    if isinstance(v, float): return {"doubleValue": v}
    if isinstance(v, dict): return {"kvlistValue": {"values": [{"key": k, "value": ot(x)} for k, x in v.items()]}}
    if isinstance(v, list): return {"arrayValue": {"values": [ot(x) for x in v]}}
    return {"stringValue": v}


def msgs(role, t): return json.dumps([{"role": role, "parts": [{"type": "text", "content": t}]}], ensure_ascii=False)


def otlp(spans):
    """A request of the spans, as an OpenTelemetry SDK with the GenAI names sends them."""
    by = {}
    for s in spans: by.setdefault((s.get("service"), s.get("environment")), []).append(s)
    rs = []
    for (svc, env), group in by.items():
        ss = []
        for s in group:
            a = dict(s.get("attributes") or {})
            a["gen_ai.operation.name"] = {"agent_run": "invoke_agent", "model_generation": "chat", "tool_call": "execute_tool"}[s["kind"]]
            if s["kind"] == "tool_call":
                a["gen_ai.tool.name"], a["gen_ai.tool.call.arguments"], a["gen_ai.tool.call.result"] = s["name"], s["input"], s["output"]
            else:
                a["gen_ai.input.messages"], a["gen_ai.output.messages"] = msgs("user", s["input"]), msgs("assistant", s["output"])
            for k, n in (("model", "gen_ai.request.model"), ("userId", "user.id"), ("sessionId", "session.id"), ("inputTokens", "gen_ai.usage.input_tokens"), ("outputTokens", "gen_ai.usage.output_tokens"),
                         ("cacheReadTokens", "gen_ai.usage.cache_read.input_tokens"), ("reasoningTokens", "gen_ai.usage.reasoning.output_tokens"), ("cost", "gen_ai.usage.cost")):
                if s.get(k) is not None: a[n] = s[k]
            o = {"traceId": s["traceId"], "spanId": s["spanId"], "name": s["name"], "kind": 1, "startTimeUnixNano": str(s["startedAt"] * 10**6),
                 "attributes": [{"key": k, "value": ot(v)} for k, v in a.items()], "status": {"code": {"ok": 1, "error": 2}.get(s.get("status"), 0), **({"message": s["error"]} if s.get("error") else {})}}
            if s.get("endedAt"): o["endTimeUnixNano"] = str(s["endedAt"] * 10**6)
            if s.get("parentSpanId"): o["parentSpanId"] = s["parentSpanId"]
            if s.get("events"): o["events"] = [{"name": e["name"], "timeUnixNano": str(e["time"] * 10**6), "attributes": [{"key": k, "value": ot(v)} for k, v in e["attributes"].items()]} for e in s["events"]]
            ss.append(o)
        rs.append({"resource": {"attributes": [{"key": "service.name", "value": ot(svc)}, {"key": "deployment.environment.name", "value": ot(env)}]}, "scopeSpans": [{"scope": {"name": "made-up", "version": "1"}, "spans": ss}]})
    return {"resourceSpans": rs}


def batches(seed, runs, t0, per, tag):
    """Calls in order: spans, scores, an upsert of open spans, commits; then deletes."""
    r = random.Random(seed)
    made = [trace(r, i, t0, tag) for i in range(runs)]
    calls = []
    for i in range(0, runs, per):
        group = made[i:i + per]
        flat = [s for t in group for s in t]
        half = [dict(s) for s in flat[:5]]  # written open first, then again with their end
        for s in half: s.pop("endedAt", None); s["output"] = ""
        calls.append({"call": "upsert", "arg": half})
        calls.append({"call": "upsert", "arg": flat})
        sc = [x for t in group for x in scores(r, t)]
        if sc: calls.append({"call": "writeScores", "arg": sc})
        calls.append({"call": "commit"})
        if i % (per * 7) == per * 3:
            calls.append({"call": "deleteTraces", "arg": {"traceIds": [made[i - 1][0]["traceId"], made[i - 2][0]["traceId"]]}})
    calls += [{"call": "deleteTraces", "arg": {"userId": f"user-{seed % 50}"}}, {"call": "deleteTraces", "arg": {"sessionId": "session-11"}},
              {"call": "deleteTraces", "arg": {"filter": {"hasError": True, "service": "travel", "environment": "dev"}}}]
    r2 = random.Random(seed + 1)  # rows after the last commit call: the close, or the timer, commits them
    tail = [trace(r2, runs + k, t0, tag) for k in range(3)]
    calls.append({"call": "upsert", "arg": [s for t in tail for s in t]})
    return made + tail, calls


def queries(made, seed=5):
    r = random.Random(seed)
    q = []
    add = lambda call, arg: q.append({"call": call, "arg": arg})
    ids = [t[0]["traceId"] for t in made]
    lo, hi = made[0][0]["startedAt"], made[-1][0]["startedAt"] + DAY
    def txt():
        k = r.randrange(8)
        if k == 0: return {"words": r.choice(WORDS)}
        if k == 1: return {"words": " ".join(r.sample(WORDS, 2))}
        if k == 2: return {"phrase": r.choice(["refund policy applies", "refund policy", "policy applies", r.choice(WORDS) + " " + r.choice(WORDS)])}
        if k == 3: return {"contains": r.choice(["efun", "ett", "olicy appl", "und pol", "assw", "kumq", "example com"])}
        if k == 4: return {"prefix": r.choice(["refund", "refund pol", "dis", "ma", "zeph", "book"])}
        if k == 5: return {"words": r.choice(RARE)}
        if k == 6: return {"words": r.choice(["人人生而", "자유로우며", "أحرارًا", "\U0001F600", "nosuchword"])}
        return {"contains": r.choice(["由", "尊严", "example", "12345678"])}
    def leaf():
        k = r.randrange(16)
        return [lambda: {"text": txt()}, lambda: {"kind": r.choice(["agent_run", "model_generation", "tool_call", "none"])}, lambda: {"model": r.choice(MODELS)}, lambda: {"userId": f"user-{r.randrange(60)}"},
                lambda: {"sessionId": f"session-{r.randrange(100)}"}, lambda: {"name": r.choice(TOOLS + ["chat", "planner"])}, lambda: {"service": r.choice(SERVICES)}, lambda: {"environment": r.choice(ENVS)},
                lambda: {"tag": r.choice(["beta", "vip", "nightly", "old", "new"])}, lambda: {"hasError": r.random() < .5}, lambda: {"rootOnly": True}, lambda: {"errorText": r.choice([{"words": "timeout"}, {"phrase": "refused by policy"}, {"contains": "eset"}])},
                lambda: {"from": r.randrange(lo, hi)}, lambda: {"to": r.randrange(lo, hi)}, lambda: {"attributes": [r.choice([["plan", "pro"], ["nested.level", 3], ["nested.ok", True], ["ratio", 0.5], ["attempt", 2], ["tool.mode", "fast"], ["gen_ai.tool.name", "lookup_order"]])]},
                lambda: {"traceId": r.choice(ids)}][k]()
    def filt(depth=0):
        f = {}
        for _ in range(r.choice([1, 1, 2, 3])): f.update(leaf())
        if depth < 2 and r.random() < .3: f["or"] = [filt(depth + 1) for _ in range(r.randrange(1, 4))]
        if depth < 2 and r.random() < .2: f["not"] = filt(depth + 1)
        if depth < 2 and r.random() < .15: f["and"] = [filt(depth + 1), filt(depth + 1)]
        return f
    def tfilt(depth=0):
        f = {}
        for _ in range(r.choice([1, 1, 2])):
            k = r.randrange(14)
            f.update([lambda: {"userId": f"user-{r.randrange(60)}"}, lambda: {"sessionId": f"session-{r.randrange(100)}"}, lambda: {"name": "planner"}, lambda: {"hasError": r.random() < .5}, lambda: {"from": r.randrange(lo, hi)},
                      lambda: {"tag": r.choice(["beta", "vip"])}, lambda: {"service": r.choice(SERVICES)}, lambda: {"spanCount": {"min": r.randrange(2, 8)}}, lambda: {"costNanos": {"min": r.randrange(0, 3_000_000)}}, lambda: {"durationMs": {"max": r.randrange(100, 9000)}},
                      lambda: {"totalTokens": {"min": 1000, "max": r.randrange(2000, 30000)}}, lambda: {"anySpan": [filt(2), filt(2)]}, lambda: {"anyScore": [{"name": "quality", "min": r.randrange(10) / 10}]}, lambda: {"root": filt(2)}][k]())
        if depth < 1 and r.random() < .3: f["or"] = [tfilt(1), tfilt(1)]
        if depth < 1 and r.random() < .2: f["not"] = tfilt(1)
        return f
    for w in WORDS[:30] + RARE + ["人人生而", "자유로우며", "nosuchword"]:
        add("count", {"text": {"words": w}}); add("search", {"filter": {"text": {"words": w}}, "limit": 20})
    for p in ["refund policy applies", "refund policy", "policy applies", "line one line two"]:
        add("count", {"text": {"phrase": p}}); add("search", {"filter": {"text": {"phrase": p}}, "limit": 50, "previewChars": 80, "sort": "oldest"})
    for p in ["efun", "ett", "olicy appl", "q", "由"]: add("count", {"text": {"contains": p}})
    for p in ["refund", "refund pol", "re", "zeph"]: add("count", {"text": {"prefix": p}})
    for _ in range(250):
        f = filt(); add("count", f); add("search", {"filter": f, "limit": r.choice([5, 50, 300]), "sort": r.choice(["newest", "oldest"]), **({"previewChars": r.choice([0, 30, 250])} if r.random() < .3 else {})})
    for _ in range(250):
        x = {"filter": tfilt(), "limit": r.choice([0, 5, 50, 500]), "sort": r.choice(["newest", "oldest"])}
        if r.random() < .4: x["anySpan"] = [filt(1) for _ in range(r.randrange(1, 3))]
        if r.random() < .2: x["root"] = filt(2)
        if r.random() < .2: x["anyScore"] = [{"name": r.choice(["quality", "helpful", "tone"]), **({"source": "human"} if r.random() < .5 else {})}]
        if r.random() < .4: x["previewChars"] = r.choice([10, 200, 201, 2000])
        add("findTraces", x)
    M = ["inputTokens", "outputTokens", "totalTokens", "costNanos", "durationMs", "errorCount", "cacheReadTokens", "cacheWriteTokens", "reasoningTokens", "inputCostNanos", "outputCostNanos", "timeToFirstTokenMs"]
    G = ["all"] + [{"field": f} for f in ["traceId", "kind", "model", "userId", "sessionId", "name", "tag"]] + [{"attribute": a} for a in ["plan", "nested.level", "nested.ok", "ratio", "attempt", "tool.mode"]] + [{"time": {"bucketMs": b}} for b in [HOUR, DAY, 7 * MIN]]
    for g in G:
        add("aggregate", {"groupBy": g, "metrics": M, "percentiles": [{"p": 50}, {"p": 95, "of": "costNanos"}, {"p": 99, "approx": True}]})
        add("aggregate", {"groupBy": g, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 7})
        add("aggregate", {"groupBy": g, "metrics": M[:4], "filter": {"text": {"words": "refund"}}})
        for _ in range(4): add("aggregate", {"groupBy": g, "metrics": r.sample(M, 3), "filter": filt(1), "sort": {"by": "count", "order": r.choice(["asc", "desc"])}, "limit": r.randrange(1, 30)})
    for t in [{"field": "model"}, {"field": "tag"}, {"attribute": "plan"}]:
        add("aggregate", {"groupBy": {"time": {"bucketMs": DAY}}, "thenBy": t, "metrics": ["totalTokens", "costNanos"], "percentiles": [{"p": 90}], "sort": {"by": {"sum": 1}}, "limit": 3})
    for n in ["quality", "helpful", "tone", "resolved", "none"]:
        for g in ["all", {"time": {"bucketMs": DAY}}] + [{"traceField": f} for f in ["model", "userId", "sessionId", "name", "tag", "environment", "service"]] + [{"rootAttribute": "plan"}]:
            add("aggregateScores", {"score": {"name": n}, "groupBy": g, "percentiles": [50, 99]})
        add("aggregateScores", {"score": {"name": n, "min": .3}, "traces": tfilt(), "groupBy": {"time": {"bucketMs": DAY}}, "thenBy": {"traceField": "model"}, "sort": {"by": "avg"}, "limit": 2})
    for _ in range(25):
        add("findSessions", {"filter": r.choice([{}, {"userId": f"user-{r.randrange(60)}"}, {"from": r.randrange(lo, hi)}]), "limit": r.choice([0, 3, 50, 500]), "sort": r.choice(["newest", "oldest"])})
    for k in range(0, 60): add("getSession", f"session-{k}")
    for k in range(0, 60, 3): add("getSessionScores", f"session-{k}")
    for t in r.sample(made, min(len(made), 150)):
        add("getTrace", t[0]["traceId"]); add("getScores", t[0]["traceId"]); add("traceSpans", {"traceId": t[0]["traceId"], "limit": 3}); add("getSpan", {"traceId": t[0]["traceId"], "spanId": t[-1]["spanId"]})
    add("getTrace", "0" * 31 + "1")
    # wrong questions: the same refusal
    for c, a in [("count", {"nofield": 1}), ("search", {"limit": 10001}), ("findTraces", {"cursor": "x"}), ("aggregate", {"groupBy": {"field": "nofield"}}), ("count", {"text": {"words": ""}}), ("search", {"filter": {"text": {"phrase": "!!"}}})]: add(c, a)
    for c, x in [("searchPage", {"filter": {"kind": "model_generation"}, "limit": 400}), ("findTraces", {"limit": 60}), ("findTraces", {"limit": 60, "sort": "oldest", "filter": {"hasError": False}}), ("findSessions", {"limit": 20})]: q.append({"call": c, "arg": x, "walk": True})
    add("export", {}); add("export", {"filter": {"text": {"words": "refund"}}}); add("exportScores", {}); add("spanCount", None); add("traceCount", None)
    return q


dump = lambda name, rows: open(os.path.join(out, name), "w", encoding="utf-8").write("".join(json.dumps(x, ensure_ascii=False) + "\n" for x in rows))
conv = lambda calls: [({"call": "otlp", "arg": otlp(c["arg"])} if c["call"] in ("write", "upsert") else c) for c in calls]
RUNS = int(os.environ.get("RUNS", "1200"))
made, calls = batches(7, RUNS, T0, 25, "old")
dump("writes.jsonl", calls); dump("otlp.jsonl", conv(calls)); dump("queries.jsonl", queries(made))
made2, calls2 = batches(8, RUNS // 4, T0 + 30 * DAY, 25, "new")
# the new code also replaces an old span and deletes an old trace
fix = dict(made[40 % len(made)][1]); fix["output"] = "replaced by the new version marmalade"
calls2 += [{"call": "upsert", "arg": [fix]}, {"call": "deleteTraces", "arg": {"traceIds": [made[50 % len(made)][0]["traceId"]]}}, {"call": "writeScores", "arg": [{"traceId": made[60 % len(made)][0]["traceId"], "name": "quality", "value": 0.125, "at": T0 + 31 * DAY}]}]
dump("more-writes.jsonl", calls2); dump("more-otlp.jsonl", conv(calls2)); dump("more-queries.jsonl", queries(made + made2, 6))
print("runs", len(made), "spans", sum(map(len, made)), "calls", len(calls), "questions", len(queries(made)))
