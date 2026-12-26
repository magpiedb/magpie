"""Old server against new: do /healthz and an OTLP write wait while another client reads a big answer? About a minute.

  python3 time.py <old magpie-server> <new magpie-server>      Linux, 4 cores (needs taskset and /proc)

Makes one store with made-up text (a trace of 10,000 spans, about 24 MB as JSON), gives each binary its own copy, and
runs old, new, old, new. The server has core 0 only, the clients (processes) have the others. Prints one JSON line per
case: p50, p99 and the largest time of the two probes, the big answers read, and the peak RSS of the server in the
case (VmHWM, set back before it). First: every answer of the two binaries must be the same bytes, else exit 1.
"""
import hashlib, http.client, json, multiprocessing as mp, os, random, re, shutil, subprocess, sys, tempfile, time

SECONDS = 2.6
TRACE = "%032x" % 7
BIG = ("GET", f"/v1/traces/{TRACE}", None)
LIST = ("POST", "/v1/search", {"limit": 2000})
CASES = [("no big read", BIG, 0), ("get_trace x1", BIG, 1), ("get_trace x4", BIG, 4), ("search 2,000 rows x1", LIST, 1), ("search 2,000 rows x4", LIST, 4)]


def call(c, method, path, body=None):
    t = time.perf_counter()
    c.request(method, path, None if body is None else json.dumps(body), {"content-type": "application/json"})
    r = c.getresponse()
    data = r.read()
    return (time.perf_counter() - t) * 1e3, r.status, r.getheader("content-type"), data


def conn(port):
    return http.client.HTTPConnection("127.0.0.1", port, timeout=60)


def otlp(trace, first, n, text):
    kv = lambda k, v: {"key": k, "value": {"stringValue": v}}
    at = 1_790_000_000_000_000_000
    spans = [{"traceId": trace, "spanId": "%016x" % (first + i + 1), "name": "chat", "startTimeUnixNano": str(at + (first + i) * 1_000_000), "endTimeUnixNano": str(at + (first + i + 5) * 1_000_000),
              "attributes": [kv("gen_ai.operation.name", "chat"), kv("gen_ai.request.model", "model-a"), kv("gen_ai.prompt", text()), kv("gen_ai.completion", text())]} for i in range(n)]
    return {"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]}


class Server:
    def __init__(self, binary, store, cores="0"):
        self.log = tempfile.TemporaryFile("w+")
        self.p = subprocess.Popen(["taskset", "-c", cores, binary, "--dir", store, "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--durability", "os"], stdout=self.log, stderr=subprocess.STDOUT)
        for _ in range(300):
            self.log.seek(0)
            m = re.search(r"Send traces.*?127\.0\.0\.1:(\d+)", self.log.read())
            if m:
                self.port = int(m[1])
                return
            time.sleep(0.1)
        self.stop()
        raise SystemExit("the server did not start")

    def stop(self):
        self.p.terminate()
        self.p.wait()

    def reset_peak(self):
        open(f"/proc/{self.p.pid}/clear_refs", "w").write("5")

    def peak_mb(self):
        return int(re.search(r"VmHWM:\s+(\d+)", open(f"/proc/{self.p.pid}/status").read())[1]) // 1024


def load(port, what, stop, done):
    os.sched_setaffinity(0, range(1, os.cpu_count()))
    c = conn(port)
    while not stop.is_set():
        assert call(c, *what)[1] == 200
        with done.get_lock():
            done.value += 1


def probe(port, what, stop, out, pause):
    os.sched_setaffinity(0, range(1, os.cpu_count()))
    c, times = conn(port), []
    while not stop.is_set():
        r = call(c, *what)
        assert r[1] == 200, r
        times.append(r[0])
        time.sleep(pause)
    out.put((what[1], times))


def numbers(t):
    t = sorted(t)
    return {"n": len(t), "p50_ms": round(t[len(t) // 2], 1), "p99_ms": round(t[int(len(t) * 0.99)], 1), "max_ms": round(t[-1], 1)}


def case(s, name, what, clients):
    stop, done, out = mp.Event(), mp.Value("i", 0), mp.Queue()
    s.reset_peak()
    ps = [mp.Process(target=load, args=(s.port, what, stop, done)) for _ in range(clients)]
    small = otlp("%032x" % 9, 0, 1, lambda: "a small write")
    ps += [mp.Process(target=probe, args=(s.port, ("GET", "/healthz", None), stop, out, 0.003)), mp.Process(target=probe, args=(s.port, ("POST", "/v1/traces", small), stop, out, 0.003))]
    [p.start() for p in ps]
    time.sleep(SECONDS)
    stop.set()
    got = dict(out.get(timeout=60) for _ in range(2))
    [p.join() for p in ps]
    assert all(p.exitcode == 0 for p in ps), "a client failed"
    return {"case": name, "healthz": numbers(got["/healthz"]), "otlp_write": numbers(got["/v1/traces"]), "big_answers": done.value, "peak_rss_mb": s.peak_mb()}


def answers(s):
    c, out = conn(s.port), {}
    for name, what in [("get_trace", BIG), ("missing trace", ("GET", "/v1/traces/nope", None)), ("search", LIST), ("find traces", ("POST", "/v1/traces/find", {})), ("find sessions", ("POST", "/v1/sessions/find", {})),
                       ("spans", ("GET", f"/v1/traces/{TRACE}/spans?limit=2000", None)), ("bad query", ("POST", "/v1/search", {"cursor": "secret"})), ("missing session", ("GET", "/v1/sessions/nope", None))]:
        _, status, ct, body = call(c, *what)
        out[name] = [status, ct, len(body), hashlib.sha256(body).hexdigest()[:16], body[-1:] == b"\n"]
    return out


def make(binary, store):
    rng = random.Random(1)
    words = ["".join(rng.choices("abcdefghijklmnopqrstuvwxyz", k=rng.randint(3, 10))) for _ in range(20_000)]
    text = lambda: " ".join(rng.choices(words, k=130))
    s = Server(binary, store)
    try:
        c = conn(s.port)
        for first in range(0, 10_000, 1000):
            assert call(c, "POST", "/v1/traces", otlp(TRACE, first, 1000, text))[1] == 200
        for _ in range(100):
            if call(c, "POST", "/v1/count", {})[3] == b'{"count":10000}\n':
                break
            time.sleep(0.2)
        else:
            raise SystemExit("the spans did not come")
    finally:
        s.stop()


def main(old, new):
    root = tempfile.mkdtemp(prefix="magpie-get-trace-json-")
    try:
        store = f"{root}/store"
        make(old, store)
        seen = {}
        for turn, (label, binary) in enumerate([("old", old), ("new", new)] * 2):
            mine = f"{root}/{turn}"
            shutil.copytree(store, mine)
            s = Server(binary, mine)
            try:
                if turn < 2:
                    seen[label] = answers(s)
                    if label == "new":
                        print(json.dumps({"answers": seen["new"], "same_as_old": seen["old"] == seen["new"]}), flush=True)
                        if seen["old"] != seen["new"]:
                            raise SystemExit(f"FAIL: the answers differ. old: {seen['old']}")
                for name, what, clients in CASES:
                    print(json.dumps({"server": label, "round": turn // 2 + 1, **case(s, name, what, clients)}), flush=True)
            finally:
                s.stop()
                shutil.rmtree(mine)
    finally:
        shutil.rmtree(root)


if __name__ == "__main__":
    main(*sys.argv[1:3])
