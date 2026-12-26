"""Instructions (valgrind callgrind) of one warm POST /v1/traces/stats. usage: count.py <magpie-server> <store copy> <json body>"""
import http.client, json, re, signal, subprocess, sys, tempfile, time

binary, store, body = sys.argv[1:4]
out = tempfile.mkdtemp(prefix="stats-count-", dir="/tmp")
log = open(out + "/log", "w+")
p = subprocess.Popen(["valgrind", "--tool=callgrind", "--instr-atstart=no", f"--callgrind-out-file={out}/cg", binary, "--dir", store, "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--no-mcp"], stdout=log, stderr=log)
port = None
while port is None:
    assert p.poll() is None, open(out + "/log").read()
    time.sleep(0.2)
    port = re.search(r"http://127\.0\.0\.1:(\d+)", open(out + "/log").read())
c = http.client.HTTPConnection("127.0.0.1", int(port.group(1)), timeout=1200)


def post():
    c.request("POST", "/v1/traces/stats", body, {"content-type": "application/json"})
    r = c.getresponse()
    d = r.read()
    assert r.status == 200, d
    return json.loads(d)


post()
subprocess.run(["callgrind_control", "-i", "on", str(p.pid)], capture_output=True, check=True)
j = post()
subprocess.run(["callgrind_control", "-i", "off", str(p.pid)], capture_output=True, check=True)
p.send_signal(signal.SIGTERM)
p.wait()
n = sum(int(l.split()[1]) for l in open(out + "/cg") if l.startswith("totals:"))
print(f"{n:>15,} instructions  scanned {j['scanned']} complete {j['complete']}  {body}")
