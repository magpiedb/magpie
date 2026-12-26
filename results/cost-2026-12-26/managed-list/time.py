#!/usr/bin/env python3
"""Small OTLP batches to two builds of magpie-server: the disk flushes of each batch, and the time until its trace is found.

    time.py <old magpie-server> <new magpie-server> [rounds] > out.json        (about 1.5 minutes for each round)

Flushes: counted by strace (fsync and fdatasync), 20 batches of 5 spans, each in a commit of its own.
Time: from the answer to the write until a find of its trace id gives 1, with 0, 1 and 3 ms added to EVERY flush
(slow.c, LD_PRELOAD). The added time is SIMULATED: it stands for a slower disk and is not a measurement of one.
Needs Linux, strace and gcc. The spans are made up.
"""
import collections, http.client, json, os, random, re, shutil, signal, socket, statistics, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
hexes = lambda n: "".join(random.choice("0123456789abcdef") for _ in range(n))


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, binary, work, delay_ms=0, trace=None):
        self.dir = tempfile.mkdtemp(dir=work)
        http_port, env = port(), dict(os.environ)
        if delay_ms:
            env |= {"LD_PRELOAD": work + "/slow.so", "SLOW_US": str(int(delay_ms * 1000))}
        cmd = ["strace", "-f", "-y", "-e", "trace=fsync,fdatasync", "-o", trace] if trace else []
        cmd += [os.path.abspath(binary), "--dir", self.dir + "/store", "--http-addr", f"127.0.0.1:{http_port}", "--grpc-addr", f"127.0.0.1:{port()}"]
        self.traced = bool(trace)
        self.p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.c = http.client.HTTPConnection("127.0.0.1", http_port, timeout=20)
        for _ in range(400):
            try:
                return self.ask("GET", "/healthz") and None
            except OSError:
                self.c.close()
                time.sleep(0.05)
        raise SystemExit("the server did not start")

    def ask(self, method, path, body=None):
        self.c.request(method, path, json.dumps(body) if body is not None else None, {"content-type": "application/json"})
        r = self.c.getresponse()
        data = r.read()
        assert r.status == 200, data[:300]
        return data

    def send(self):
        now, trace = time.time_ns(), hexes(32)
        spans = [{"traceId": trace, "spanId": hexes(16), "name": "chat", "kind": 1, "startTimeUnixNano": str(now + i), "endTimeUnixNano": str(now + i + 10**6), "attributes": [{"key": "gen_ai.prompt", "value": {"stringValue": "hello " + hexes(8)}}]} for i in range(5)]
        t = time.perf_counter()
        self.ask("POST", "/v1/traces", {"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]})
        return trace, (time.perf_counter() - t) * 1e3

    def found(self, trace):
        return json.loads(self.ask("POST", "/v1/traces/find", {"filter": {"traceId": trace}, "limit": 0}))["count"]

    def close(self):
        pid = self.p.pid
        if self.traced:  # the server is the child of strace
            pid = int(open(f"/proc/{pid}/task/{pid}/children").read().split()[0])
        os.kill(pid, signal.SIGINT)
        self.p.wait()
        shutil.rmtree(self.dir)


def flushes(path):
    kinds = collections.Counter()
    for line in open(path):
        m = re.search(r"f(?:data)?sync\(\d+<([^>]*)>", line)
        if m:
            f = m.group(1)
            kinds["list of managed files" if ".managed.json" in f else "write log" if "/wal/" in f else "meta.json" if "meta.json" in f else "segment files" if re.search(r"/[0-9a-f]{32}\.", f) else "folders and other"] += 1
    return kinds


def count(binary, work, batches=20):
    trace = work + "/strace.out"
    s = Server(binary, work, trace=trace)
    s.send()
    time.sleep(2)
    before = flushes(trace)
    for _ in range(batches):
        t, _ = s.send()
        while not s.found(t):
            time.sleep(0.02)
        time.sleep(0.6)
    time.sleep(1)
    n = flushes(trace) - before
    assert s.found(t) == 1
    s.close()
    os.remove(trace)
    return {k: v / batches for k, v in sorted(n.items())} | {"sum": sum(n.values()) / batches}


def clock(binary, work, delay, batches=15):
    s = Server(binary, work, delay)
    s.send()
    time.sleep(1.2)
    ack, seen = [], []
    for _ in range(batches):
        t, ms = s.send()
        a = time.perf_counter()
        ack.append(ms)
        while not s.found(t):
            time.sleep(0.001)
        seen.append((time.perf_counter() - a) * 1e3)
        time.sleep(0.3)
    s.close()
    return ack, seen


def main():
    old, new = sys.argv[1:3]
    rounds = int(sys.argv[3]) if len(sys.argv) > 3 else 1
    work = tempfile.mkdtemp(prefix="magpie-managed-list-")
    try:
        subprocess.run(["gcc", "-O2", "-shared", "-fPIC", "-o", work + "/slow.so", HERE + "/slow.c"], check=True)
        bins = {"old": old, "new": new}
        out = {"flushes_per_batch": {name: count(b, work) for name, b in bins.items()}, "simulated_ms_added_to_each_flush": {}}
        for delay in (0, 1, 3):
            got = {name: ([], []) for name in bins}
            for r in range(rounds):
                for name in list(bins)[:: 1 if r % 2 == 0 else -1]:
                    for kept, more in zip(got[name], clock(bins[name], work, delay)):
                        kept += more
            out["simulated_ms_added_to_each_flush"][delay] = {
                name: {"batches": len(ack), "answer_ms_p50": round(statistics.median(ack), 1), "searchable_ms_p50": round(statistics.median(seen), 1), "searchable_ms_min_max": [round(min(seen), 1), round(max(seen), 1)]}
                for name, (ack, seen) in got.items()
            }
        print(json.dumps(out, indent=1))
    finally:
        shutil.rmtree(work, ignore_errors=True)


main()
