#!/usr/bin/env python3
"""ANU-151: does the input of RUSTSEC-2026-0650 (serde_json < 1.0.157, a stack overflow through the reserved key
`$serde_json::private::RawValue`) stop a magpie-server? Sends that input to every JSON door, in every place of a
body, as JSON and as the text of a string. A server that ends is the finding.

usage: rawvalue_probe.py <magpie-server binary> <repo root> <work dir> [extra server flags...]
"""
import collections, http.client, json, os, shutil, subprocess, sys, threading, time

BIN, REPO, WORK = sys.argv[1], sys.argv[2], sys.argv[3]
EXTRA = sys.argv[4:]
KEY = os.environ.get("PROBE_KEY")  # an API key, when the server has keys
ONLY_PUBLIC = os.environ.get("PROBE_ONLY_PUBLIC") == "1"
SENT = "@@P@@"


def payload(layers):
    """The input of the advisory, as it is written there."""
    nested = "1"
    for _ in range(layers):
        text = ("[" * 120 + nested + "]" * 120).replace("\\", "\\u005c").replace('"', "\\u0022")
        nested = '{"$serde_json::private::RawValue":"%s"}' % text
    return nested


LAYERS = tuple(int(x) for x in os.environ.get("PROBE_LAYERS", "2,400,1000").split(","))
ROUTES_ONLY = set(filter(None, os.environ.get("PROBE_ROUTES", "").split(",")))
P = {n: payload(n) for n in LAYERS}


class Server:
    def __init__(self):
        self.n = 0
        self.start()

    def start(self):
        self.n += 1
        d = os.path.join(WORK, "store-%d" % self.n)
        shutil.rmtree(d, ignore_errors=True)
        self.p = subprocess.Popen([BIN, "--dir", d, "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", *EXTRA],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, errors="replace")
        self.port, self.err = None, []
        ready = threading.Event()

        def read():
            for line in self.p.stderr:
                self.err.append(line)
                if "Send traces" in line and self.port is None:
                    self.port = int(line.split("://127.0.0.1:")[1].split(" ")[0])
                    ready.set()
            ready.set()
        threading.Thread(target=read, daemon=True).start()
        ready.wait(60)
        if self.port is None:
            sys.exit("the server did not start:\n" + "".join(self.err))

    def call(self, method, path, body, ctype="application/json"):
        """(status or the error's name, did the server end)"""
        try:
            c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
            h = {"content-type": ctype, "accept": "application/json, text/event-stream"}
            if KEY:
                h["authorization"] = "Bearer " + KEY
            c.request(method, path, body=body.encode() if body is not None else None, headers=h)
            r = c.getresponse()
            r.read()
            status = r.status
            c.close()
        except Exception as e:  # a reset: the server may have ended
            status = type(e).__name__
            time.sleep(0.5)
        return status, self.p.poll()


def nodes(v, path=()):
    """Every place of a JSON value: the value itself, each member, each item."""
    yield path
    if isinstance(v, dict):
        for k, x in v.items():
            yield from nodes(x, path + (k,))
    elif isinstance(v, list):
        for i, x in enumerate(v):
            yield from nodes(x, path + (i,))


def put(v, path, new):
    if not path:
        return new
    v = json.loads(json.dumps(v))
    at = v
    for k in path[:-1]:
        at = at[k]
    at[path[-1]] = new
    return v


def shape(path):
    return "/".join("*" if isinstance(k, int) else k for k in path)


OTLP = {"resourceSpans": [{"resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "s"}}]}, "scopeSpans": [{"scope": {"name": "x"}, "spans": [{
    "traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174", "name": "chat", "kind": 1,
    "startTimeUnixNano": "1700000000000000000", "endTimeUnixNano": "1700000001000000000",
    "attributes": [{"key": "gen_ai.input.messages", "value": {"stringValue": "[{\"role\":\"user\",\"content\":\"hi\"}]"}},
                   {"key": "gen_ai.prompt", "value": {"stringValue": "hi"}}, {"key": "input.value", "value": {"stringValue": "{\"a\":1}"}},
                   {"key": "gen_ai.request.model", "value": {"stringValue": "m"}},
                   {"key": "k", "value": {"kvlistValue": {"values": [{"key": "a", "value": {"intValue": "1"}}]}}},
                   {"key": "l", "value": {"arrayValue": {"values": [{"doubleValue": 1.5}]}}}],
    "events": [{"name": "gen_ai.user.message", "timeUnixNano": "1700000000000000000", "attributes": [{"key": "content", "value": {"stringValue": "hi"}}]}],
    "status": {"code": 1}}]}]}]}
LOGS = {"resourceLogs": [{"resource": {"attributes": []}, "scopeLogs": [{"logRecords": [{"timeUnixNano": "1700000000000000000", "traceId": "5b8efff798038103d269b633813fc60c",
        "spanId": "eee19b7ec3c1b174", "eventName": "gen_ai.user.message", "body": {"kvlistValue": {"values": [{"key": "content", "value": {"stringValue": "hi"}}]}},
        "attributes": [{"key": "event.name", "value": {"stringValue": "gen_ai.user.message"}}]}]}]}]}
METRICS = {"resourceMetrics": [{"scopeMetrics": [{"metrics": [{"name": "m", "sum": {"dataPoints": [{"asInt": "1", "attributes": []}]}}]}]}]}
MCP = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}},
       {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
       {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "search", "arguments": {"filter": {"text": {"words": "hi"}}, "limit": 3}}},
       {"jsonrpc": "2.0", "id": 4, "method": "prompts/get", "params": {"name": "x", "arguments": {"a": "b"}}}]
OAUTH = [("/oauth/register", {"client_name": "c", "redirect_uris": ["http://127.0.0.1:9/cb"], "grant_types": ["authorization_code"], "token_endpoint_auth_method": "none",
                              "response_types": ["code"], "scope": "read"})]


def bodies():
    """(route, a body) for every JSON door."""
    out = [(p, b) for p, b in OAUTH]
    if ONLY_PUBLIC:
        return out
    ex = json.load(open(os.path.join(REPO, "testdata/query-examples.json")))
    route = {"search": "/v1/search", "searchPage": "/v1/search", "findTraces": "/v1/traces/find", "aggregate": "/v1/aggregate", "aggregateScores": "/v1/scores/aggregate",
             "findSessions": "/v1/sessions/find", "diffTraces": "/v1/traces/diff", "whyTraces": "/v1/traces/why"}
    filters = []
    for e in ex["examples"]:
        c, a = e["call"], e["arg"]
        if c in route:
            out.append((route[c], a))
        elif c == "count":
            out.append(("/v1/count", {"filter": a}))
            filters.append(a)
        elif c == "writeScores":
            out.append(("/v1/scores", {"scores": a}))
    out.append(("/v1/scores", {"scores": ex["scores"][:3]}))
    for f in filters:  # the doors with no example of their own take a filter
        out += [("/v1/export", {"filter": f}), ("/v1/export/scores", {"filter": f}), ("/v1/traces/stats", {"filter": f}), ("/v1/traces/delete", {"filter": f}), ("/v1/purge", {"filter": f})]
    out += [("/v1/traces/delete", {"traceIds": ["t1"]}), ("/v1/purge", {}), ("/v1/export", {}), ("/v1/traces/stats", {})]
    out += [("/v1/traces", OTLP), ("/api/public/otel/v1/traces", OTLP), ("/v1/logs", LOGS), ("/v1/metrics", METRICS)]
    out += [("/mcp", m) for m in MCP]
    return out


def main():
    os.makedirs(WORK, exist_ok=True)
    srv = Server()
    if not ONLY_PUBLIC and not KEY:
        print("seed", srv.call("POST", "/v1/traces", json.dumps(OTLP)), flush=True)
    seen, sent, status, ended = set(), 0, collections.Counter(), []

    def one(path, text, what, layers):
        nonlocal sent
        st, code = srv.call("POST", path, text)
        sent += 1
        status[(path, st)] += 1
        if code is not None:
            ended.append({"route": path, "place": what, "layers": layers, "exit": code, "stderr": "".join(srv.err)[-400:]})
            print("ENDED", ended[-1], flush=True)
            srv.start()

    for path, body in bodies():
        if ROUTES_ONLY and path not in ROUTES_ONLY:
            continue
        for node in nodes(body):
            for kind in ("json", "string", "added"):
                key = (path, shape(node), kind)
                if key in seen:
                    continue
                seen.add(key)
                if kind == "added":  # a member that the door does not know, next to this place
                    at = body
                    for k in node:
                        at = at[k]
                    if not isinstance(at, dict):
                        continue
                    new = put(body, node + ("zz",), SENT)
                else:
                    new = put(body, node, SENT)
                text = json.dumps(new)
                layers = LAYERS if (not node or os.environ.get("PROBE_ALL_SIZES")) else LAYERS[1:2]
                for n in layers:
                    p = P[n] if kind != "string" else json.dumps(P[n])
                    one(path, text.replace('"%s"' % SENT, p), "%s as %s" % (shape(node) or "(the body)", kind), n)
        print(path, "sent", sent, "ended", len(ended), flush=True) if sent % 50 < 3 else None
    alive = srv.call("GET", "/v1/version", None)
    srv.p.terminate()
    by_route = collections.defaultdict(dict)
    for (path, st), n in sorted(status.items(), key=str):
        by_route[path][str(st)] = n
    report = {"server": subprocess.run([BIN, "--version"], capture_output=True, text=True).stdout.strip(), "serverFlags": [f for f in EXTRA if not f.startswith("/")], "layers": list(LAYERS), "routesOnly": sorted(ROUTES_ONLY), "payloadBytes": {str(n): len(p) for n, p in P.items()}, "requests": sent, "places": len(seen), "serverEnded": len(ended),
              "ended": ended, "answersByRoute": by_route, "aliveAtTheEnd": alive[0]}
    json.dump(report, open(os.path.join(WORK, "report.json"), "w"), indent=1)
    print(json.dumps({k: report[k] for k in ("requests", "places", "serverEnded", "aliveAtTheEnd", "payloadBytes")}))


main()
