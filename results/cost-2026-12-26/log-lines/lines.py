#!/usr/bin/env python3
"""Lines in the log of `magpie-server --s3` while the bucket cannot be used: old build against new build.

  python3 lines.py <old magpie-server> <new magpie-server> <minio> [seconds of trouble, default 40] [out.json]

Three cases, each for both builds, all six at once (these are counts, not times), each with a MinIO of its own on this
machine. It takes the seconds of trouble plus about 30 s.
  403      a proxy answers every request with 403 AccessDenied (writer and reader)
  down     the MinIO is killed: could not connect (writer and reader)
  newer    a manifest of a newer format, then the next one every 5 s (reader only; the writer has stopped)
"""
import collections, http.client, http.server, json, os, random, re, shutil, signal, socket, socketserver, subprocess, sys, tempfile, threading, time

OLD, NEW, MINIO = (os.path.abspath(p) for p in sys.argv[1:4])
SECS = int(sys.argv[4]) if len(sys.argv) > 4 else 40
USER, PASS = "magpie-test-user", "magpie-test-not-a-secret"  # of the MinIO that this script starts
WORK = tempfile.mkdtemp(prefix="magpie-lines-")
ENV = {"PATH": os.environ["PATH"], "HOME": WORK, "AWS_ACCESS_KEY_ID": USER, "AWS_SECRET_ACCESS_KEY": PASS, "AWS_REGION": "us-east-1",
       "MINIO_ROOT_USER": USER, "MINIO_ROOT_PASSWORD": PASS, "NO_PROXY": "*"}


def http_do(port, method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    c.request(method, path, body, {"Content-Type": "application/json"} if body else {})
    r = c.getresponse()
    return r.status, r.read()


def until(what, f, secs=60):
    end = time.time() + secs
    while time.time() < end:
        try:
            v = f()
            if v:
                return v
        except OSError:
            pass
        time.sleep(0.1)
    raise RuntimeError(f"timeout: {what}")


class Run:
    def __init__(self, build, binary, case):
        self.binary, self.root, self.procs = binary, f"{WORK}/{case}-{build}", []
        os.makedirs(self.root + "/minio/bkt")
        self.minio = self.start("minio", [MINIO, "server", self.root + "/minio", "--address", "127.0.0.1:0"])
        self.s3 = until("minio", lambda: int((re.findall(r"API: http://127\.0\.0\.1:(\d+)", self.log("minio")) or [0])[0]))
        self.deny = False

    def start(self, name, args):
        p = subprocess.Popen(args, env=ENV, stdout=open(f"{self.root}/{name}.log", "w"), stderr=subprocess.STDOUT)
        self.procs.append(p)
        return p

    def log(self, name):
        return open(f"{self.root}/{name}.log").read()

    def proxy(self):
        run = self

        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(*_):
                pass

            def go(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0)) or None
                if run.deny:
                    code, out, heads = 403, b"<Error><Code>AccessDenied</Code></Error>", []
                else:
                    c = http.client.HTTPConnection("127.0.0.1", run.s3)
                    c.putrequest(self.command, self.path, skip_host=True, skip_accept_encoding=True)
                    for k, v in self.headers.items():
                        c.putheader(k, v)
                    c.endheaders(body)
                    r = c.getresponse()
                    code, out = r.status, r.read()
                    heads = [(k, v) for k, v in r.getheaders() if k.lower() not in ("content-length", "connection", "transfer-encoding")]
                    c.close()
                self.send_response_only(code)
                for k, v in heads:
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)
            do_GET = do_PUT = do_POST = do_DELETE = do_HEAD = go

        class T(socketserver.ThreadingMixIn, http.server.HTTPServer):
            daemon_threads = True

            def handle_error(*_):
                pass  # a server that went away in the middle of a request
        t = T(("127.0.0.1", 0), H)
        threading.Thread(target=t.serve_forever, daemon=True).start()
        return t.server_address[1]

    def server(self, name, args, s3):
        p = self.start(name, [self.binary, "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--s3", "s3://bkt/p", "--s3-endpoint", f"http://127.0.0.1:{s3}"] + args)
        port = until(name, lambda: p.poll() is None and int((re.findall(r"://127\.0\.0\.1:(\d+)[^\n]* \(OTLP/gRPC", self.log(name)) or [0])[0]))
        return p, port

    def write(self, port):
        t, h = time.time_ns(), lambda n: "".join(random.choice("0123456789abcdef") for _ in range(n))
        span = {"traceId": h(32), "spanId": h(16), "name": "chat", "kind": 1, "startTimeUnixNano": str(t), "endTimeUnixNano": str(t + 10**6),
                "attributes": [{"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}}, {"key": "gen_ai.prompt", "value": {"stringValue": "made up text " + h(8)}}]}
        code, out = http_do(port, "POST", "/v1/traces", json.dumps({"resourceSpans": [{"resource": {"attributes": []}, "scopeSpans": [{"scope": {"name": "x"}, "spans": [span]}]}]}))
        assert code == 200, (code, out)

    def s3_do(self, *args):
        return subprocess.run(["curl", "-sS", "--fail", "--noproxy", "*", "--aws-sigv4", "aws:amz:us-east-1:s3", "--user", f"{USER}:{PASS}", *args], capture_output=True, check=True).stdout


def one(build, binary, case, out):
    r = Run(build, binary, case)
    try:
        time.sleep(1)
        px = r.proxy() if case == "403" else r.s3
        w, port = r.server("writer", ["--dir", r.root + "/w"], px)
        r.write(port)
        until("the first upload", lambda: json.loads(http_do(port, "GET", "/v1/storage")[1])["notUploadedForMs"] is None)
        time.sleep(1)
        _, rport = r.server("reader", ["--read-only", "--cache-dir", r.root + "/c"], px)
        if case == "newer":
            w.send_signal(signal.SIGTERM)
            w.wait()
            time.sleep(6)
        skip = {n: len(r.log(n).splitlines()) for n in ("writer", "reader")}
        end = time.time() + SECS
        if case == "403":
            r.deny = True
        elif case == "down":
            r.minio.kill()
        if case == "newer":
            url = f"http://127.0.0.1:{r.s3}/bkt"
            key = re.findall(r"<Key>([^<]+)", r.s3_do(url + "?list-type=2&prefix=p%2Fmanifest%2F").decode())[-1]
            m = json.loads(r.s3_do(f"{url}/{key}"))
            for f in ("spans_meta", "traces_meta"):
                meta = json.loads(m[f])
                payload = json.loads(meta["payload"])
                payload["schema_version"] += 1
                meta["payload"] = json.dumps(payload)
                m[f] = json.dumps(meta)
            while time.time() < end:
                m["n"] += 1
                open(r.root + "/m.json", "w").write(json.dumps(m))
                r.s3_do("-T", r.root + "/m.json", f"{url}/p/manifest/{m['n']:020}.json")
                time.sleep(max(0, min(5, end - time.time())))
        else:
            r.write(port)
            time.sleep(SECS)
        res = {}
        for n in ("writer", "reader"):
            lines = r.log(n).splitlines()[skip[n]:]
            res[n] = {"lines": len(lines), "distinct": len(set(lines)), "first": lines[0].replace(r.root, "") if lines else None}
        field = json.loads(http_do(rport, "GET", "/v1/storage")[1])
        res["reader status"] = {k: bool(field[k]) for k in ("lastRefreshError", "refused") if k in field}
        if case == "403":  # and the end of the trouble
            r.deny = False
            time.sleep(7)
            res["after it works again"] = [l for n in ("writer", "reader") for l in r.log(n).splitlines() if "again (it failed" in l]
        out[case][build] = res
    finally:
        for p in r.procs:
            if p.poll() is None:
                p.kill()
            p.wait()


out = collections.defaultdict(dict)
try:
    ts = [threading.Thread(target=one, args=(b, p, c, out)) for c in ("403", "down", "newer") for b, p in (("old", OLD), ("new", NEW))]
    [t.start() for t in ts]
    [t.join() for t in ts]
finally:
    shutil.rmtree(WORK, ignore_errors=True)
print(f"lines in {SECS} s of trouble   writer old -> new   reader old -> new")
for c in ("403", "down", "newer"):
    if len(out[c]) != 2:
        sys.exit(f"{c}: NOT MEASURED (a run failed, see above)")
    o, n = out[c]["old"], out[c]["new"]
    print(f"{c:<28}{o['writer']['lines']:>10} -> {n['writer']['lines']:<8}{o['reader']['lines']:>10} -> {n['reader']['lines']}")
if len(sys.argv) > 5:
    json.dump({"seconds": SECS, **out}, open(sys.argv[5], "w"), indent=1)
    open(sys.argv[5], "a").write("\n")
