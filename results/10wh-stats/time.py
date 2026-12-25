"""Wall and CPU time, the answers and the peak memory of POST /v1/traces/stats, two builds on copies of the same stores.
usage: time.py <old magpie-server> <new magpie-server> <store>...  (a store is copied before it is opened)"""
import hashlib, http.client, json, os, re, shutil, signal, subprocess, sys, tempfile, time

old, new, stores = sys.argv[1], sys.argv[2], sys.argv[3:]
QUERIES = [
    ("every trace", {}),
    ("one user", {"filter": {"userId": "user_7"}}),
    ("failed", {"filter": {"hasError": True}}),
    ("a span condition", {"anySpan": [{"kind": "model_generation"}]}),
]


class Server:
    def __init__(self, binary, folder):
        self.log = open(folder + ".log", "w+")
        self.p = subprocess.Popen([binary, "--dir", folder, "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--no-mcp"], stdout=self.log, stderr=self.log)
        port = None
        while port is None:
            assert self.p.poll() is None, open(self.log.name).read()
            time.sleep(0.05)
            port = re.search(r"http://127\.0\.0\.1:(\d+)", open(self.log.name).read())
        self.c = http.client.HTTPConnection("127.0.0.1", int(port.group(1)), timeout=600)

    def post(self, body):
        self.c.request("POST", "/v1/traces/stats", json.dumps(body), {"content-type": "application/json"})
        r = self.c.getresponse()
        data = r.read()
        assert r.status == 200, data
        return data

    def cpu(self):
        return time.clock_gettime_ns((~self.p.pid << 3) | 2) / 1e6

    def peak(self, reset=False):
        if reset:
            open(f"/proc/{self.p.pid}/clear_refs", "w").write("5")
        rows = dict(l.split(":", 1) for l in open(f"/proc/{self.p.pid}/status") if ":" in l)
        return [int(rows[k].split()[0]) / 1024 for k in ("RssAnon", "VmHWM", "VmRSS")]

    def stop(self):
        self.p.send_signal(signal.SIGTERM)
        self.p.wait()


work = tempfile.mkdtemp(prefix="stats-time-", dir="/tmp")
bad = False
try:
    for store in stores:
        name = os.path.basename(store.rstrip("/"))
        copy = os.path.join(work, name)
        shutil.copytree(store, copy)
        seen = {}
        for build, binary in (("old", old), ("new", new)):
            s = Server(binary, copy)
            for what, q in QUERIES:
                body = {"query": q}
                answer = s.post(body)
                s.post(body)
                a = s.peak(reset=True)
                reps, wall, cpu = 3, [], s.cpu()
                for _ in range(reps):
                    t = time.perf_counter()
                    assert s.post(body) == answer
                    wall.append((time.perf_counter() - t) * 1e3)
                cpu = (s.cpu() - cpu) / reps
                b = s.peak()
                seen[build, what] = answer
                j = json.loads(answer)
                print(f"{name:8} {build} {what:18} wall ms median {sorted(wall)[reps // 2]:8.1f}  cpu ms {cpu:8.1f}  peak rss over idle MB {b[1] - a[2]:6.1f}  scanned {j['scanned']} complete {j['complete']} sha {hashlib.sha256(answer).hexdigest()[:12]}", flush=True)
            s.stop()
        for what, _ in QUERIES:
            if seen["old", what] != seen["new", what]:
                bad = True
                print(f"FAIL: {name}, {what}: the answers differ")
        shutil.rmtree(copy)
finally:
    shutil.rmtree(work)
print("FAIL" if bad else "OK: every answer of the new build is byte for byte the answer of the old one")
sys.exit(bad)
