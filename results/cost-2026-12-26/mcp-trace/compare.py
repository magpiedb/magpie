#!/usr/bin/env python3
"""MCP get_trace, an old magpie-server against a new one: python3 compare.py OLD NEW [--callgrind]

Makes one store of synthetic spans (sent by OTLP/JSON to OLD), gives each binary a copy of it, and asks both for the
same pages. Every answer must be the same bytes, else exit 1. Then the time of each page (old and new in turns), or
with --callgrind the instructions of one call (12 calls less 2 calls, over 10; the whole server process)."""
import http.client, json, random, re, shutil, statistics, subprocess, sys, tempfile, time
from pathlib import Path

OLD, NEW = sys.argv[1:3]
T0 = 1_790_000_000_000
ROWS = {"9 spans": ("%032x" % 9, 25), "25 of 2,000 spans": ("%032x" % 2000, 25), "50 of 2,000 spans": ("%032x" % 2000, 50)}


class Server:
    def __init__(self, binary, folder, under=()):
        self.log = tempfile.TemporaryFile("w+")
        args = [*under, binary, "--dir", str(folder), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]
        self.p = subprocess.Popen(args, stdout=self.log, stderr=subprocess.STDOUT)
        for _ in range(1200):
            self.log.seek(0)
            m = re.search(r"Send traces.*?127\.0\.0\.1:(\d+)", self.log.read())
            if m:
                self.c = http.client.HTTPConnection("127.0.0.1", int(m[1]), timeout=300)
                return
            if self.p.poll() is not None:
                break
            time.sleep(0.1)
        self.log.seek(0)
        sys.exit("the server did not start:\n" + self.log.read())

    def post(self, path, body):
        self.c.request("POST", path, json.dumps(body), {"content-type": "application/json", "accept": "application/json, text/event-stream", "mcp-protocol-version": "2025-06-18"})
        r = self.c.getresponse()
        data = r.read()
        assert r.status == 200, (r.status, data[:500])
        return data

    def page(self, trace, limit, cursor=None):
        args = {"traceId": trace, "limit": limit, "cursor": cursor}
        return self.post("/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_trace", "arguments": args}})

    def stop(self):
        self.c.close()
        self.p.terminate()
        self.p.wait()


def fill(server):
    rnd = random.Random(42)
    words = ["".join(rnd.choices("abcdefghijklmnopqrstuvwxyz", k=rnd.randint(3, 10))) for _ in range(20_000)]
    text = lambda n: " ".join(words[int(rnd.random() ** 3 * 20_000)] for _ in range(n))
    traces = [2000, 9] + [rnd.randint(5, 60) for _ in range(500)]
    batch = []
    for t, n in enumerate(traces):
        trace = "%032x" % (n if t < 2 else 10_000 + t)
        for i in range(n):
            start = T0 + t * 40_000 + i * 37
            size = rnd.randint(200, 1400) if rnd.random() < 0.12 else rnd.randint(10, 70)
            attrs = {"gen_ai.operation.name": "execute_tool", "gen_ai.tool.name": "search", "gen_ai.tool.call.arguments": text(size), "gen_ai.tool.call.result": text(rnd.randint(20, 220))}
            batch.append({"traceId": trace, "spanId": "%016x" % (t * 100_000 + i + 1), "parentSpanId": "%016x" % (t * 100_000 + i // 3 + 1) if i else "", "name": "step %d" % (i % 9), "kind": 1,
                          "startTimeUnixNano": str(start * 10**6), "endTimeUnixNano": str((start + 100) * 10**6), "status": {}, "attributes": [{"key": k, "value": {"stringValue": v}} for k, v in attrs.items()]})
        if len(batch) > 1500 or t == len(traces) - 1:
            server.post("/v1/traces", {"resourceSpans": [{"resource": {}, "scopeSpans": [{"scope": {}, "spans": batch}]}]})
            batch = []


def answers(server):
    out = [server.page(t, n) for t, n in ROWS.values()]
    cursor, pages = None, 0
    while pages < 20:  # 20 pages of the long trace
        out.append(server.page(ROWS["25 of 2,000 spans"][0], 25, cursor))
        cursor = json.loads(json.loads(out[-1])["result"]["content"][0]["text"])["nextCursor"]
        pages += 1
    return out


def instructions(binary, folder, work, trace, limit):
    def run(calls):
        out = work / "callgrind.out"
        s = Server(binary, folder, ["valgrind", "--tool=callgrind", f"--callgrind-out-file={out}"])
        for _ in range(calls):
            s.page(trace, limit)
        s.stop()
        return int(re.search(r"^(?:totals|summary): (\d+)", out.read_text(), re.M)[1])
    return (run(12) - run(2)) / 10


work = Path(tempfile.mkdtemp(prefix="magpie-mcp-trace-"))
try:
    s = Server(OLD, work / "old")
    fill(s)
    time.sleep(3)  # the commit of the last batch
    s.stop()
    shutil.copytree(work / "old", work / "new")
    old, new = Server(OLD, work / "old"), Server(NEW, work / "new")
    a, b = answers(old), answers(new)
    if a != b:
        sys.exit("FAIL: the answers differ")
    print(f"{len(a)} answers, {sum(map(len, a))} bytes: the same")
    if "--callgrind" not in sys.argv:
        for name, (trace, limit) in ROWS.items():
            times = ([], [])
            for _ in range(200):
                for server, ts in zip((old, new), times):
                    t = time.perf_counter()
                    server.page(trace, limit)
                    ts.append((time.perf_counter() - t) * 1e3)
            o, n = map(statistics.median, times)
            print(f"{name}: old p50 {o:.2f} ms, new p50 {n:.2f} ms, {o / n:.1f}x (200 calls each)")
    old.stop()
    new.stop()
    if "--callgrind" in sys.argv:
        for name, (trace, limit) in ROWS.items():
            o, n = instructions(OLD, work / "old", work, trace, limit), instructions(NEW, work / "new", work, trace, limit)
            print(f"{name}: old {o / 1e6:.1f} M instructions, new {n / 1e6:.1f} M, {o / n:.1f}x")
finally:
    shutil.rmtree(work)
