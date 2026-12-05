#!/usr/bin/env python3
"""A probe, not a test: the server binary on a 40 MB disk image that fills (the steps of the user review, F2 and F3).
Usage: probe.py <magpie-server binary> [extra server flags...]. It ends its server and detaches its image."""
import http.client, json, os, re, subprocess, sys, tempfile, time, shutil

binary, extra = sys.argv[1], sys.argv[2:]
root = tempfile.mkdtemp(prefix="magpie-probe-")
mnt = os.path.join(root, "mnt"); os.mkdir(mnt)
image = os.path.join(root, "disk.dmg")
subprocess.run(["hdiutil", "create", "-size", "40m", "-fs", "APFS", "-volname", "magpie-probe", "-quiet", image], check=True)
subprocess.run(["hdiutil", "attach", image, "-mountpoint", mnt, "-nobrowse", "-quiet"], check=True)
procs = []

def free():
    s = os.statvfs(mnt); return s.f_bavail * s.f_frsize

def start():
    p = subprocess.Popen([binary, "--dir", os.path.join(mnt, "store"), "--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"] + extra,
                         stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    procs.append(p)
    t0 = time.time()
    while True:
        line = p.stderr.readline()
        if not line:
            print("  the server ended at its start:", p.wait()); return p, None
        m = re.search(r"OTLP/HTTP and query API on http://127\.0\.0\.1:(\d+)", line)
        if m:
            return p, int(m.group(1))
        print("  log:", line.strip()[:400])
        if time.time() - t0 > 60:
            return p, None

def call(port, method, path, body=""):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
    c.request(method, path, body=body, headers={"content-type": "application/json", "host": "127.0.0.1"})
    r = c.getresponse(); text = r.read().decode(errors="replace"); c.close()
    return r.status, text

def export(n, size):
    words, x = ["needle%d" % n], (n * 2654435761) & 0xffffffff | 1
    total = len(words[0])
    while total < size:
        x ^= (x << 13) & 0xffffffff; x ^= x >> 17; x ^= (x << 5) & 0xffffffff
        w = "w%08x" % x; words.append(w); total += len(w) + 1
    span = {"traceId": "%032x" % n, "spanId": "%016x" % n, "name": "chat gpt-4o", "kind": 3,
            "startTimeUnixNano": str(1764000000000000000 + n * 1000000), "endTimeUnixNano": str(1764000000100000000 + n * 1000000),
            "attributes": [{"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}}, {"key": "gen_ai.prompt", "value": {"stringValue": " ".join(words)}}]}
    return json.dumps({"resourceSpans": [{"scopeSpans": [{"spans": [span]}]}]})

def stop(p):
    p.send_signal(2)
    try: p.wait(timeout=60)
    except subprocess.TimeoutExpired: p.kill(); p.wait()
    rest = p.stderr.read()
    for line in rest.splitlines(): print("  log:", line[:400])

try:
    filler = os.path.join(mnt, "filler")
    with open(filler, "wb") as f: f.write(os.urandom(14 << 20)); f.flush(); os.fsync(f.fileno())
    print("free at the start:", free())
    p, port = start()
    accepted, t0 = 0, time.time()
    for n in range(1, 400):
        status, text = call(port, "POST", "/v1/traces", export(n, 256 << 10))
        if status != 200:
            print("first refusal at request", n, "status", status, text[:300]); break
        accepted += 1
    print("accepted:", accepted, "in %.1f s;" % (time.time() - t0), "free:", free())
    print("count:", call(port, "POST", "/v1/count", '{"filter":{}}'))
    print("healthz:", call(port, "GET", "/healthz"))
    os.remove(filler); time.sleep(1)
    print("-- the filler is gone; free:", free())
    for wait in (0, 2, 4):
        time.sleep(wait)
        print("  a small write:", tuple(str(x)[:200] for x in call(port, "POST", "/v1/traces", export(100000 + wait, 2000))))
    print("  delete:", tuple(str(x)[:200] for x in call(port, "POST", "/v1/traces/delete", '{"userId":"nobody"}')))
    print("count:", call(port, "POST", "/v1/count", '{"filter":{}}'), "healthz:", call(port, "GET", "/healthz"))
    def files(label):
        out = {}
        for d, _, names in os.walk(os.path.join(mnt, "store")):
            for name in names:
                ext = (os.path.basename(d) + "/" if d.endswith(("wal", "traces", "spool")) else "") + (name.rsplit(".", 1)[-1] if "." in name else name)
                out[ext] = out.get(ext, 0) + os.path.getsize(os.path.join(d, name))
        print(label, "free:", free(), "files by kind:", dict(sorted(out.items(), key=lambda kv: -kv[1])[:8]))
    files("-- before the stop;")
    print("-- stop")
    stop(p)
    files("-- after the stop;")
    print("-- another program fills the disk; then a start")
    try:
        with open(os.path.join(mnt, "rest"), "wb") as f:
            for size in (65536, 4096, 512, 1):
                try:
                    while True: f.write(os.urandom(size)); f.flush()
                except OSError: pass
    except OSError as e:
        print("  the disk is full already: no file can be made:", e)
    print("free:", free())
    p, port = start()
    if port:
        print("count:", call(port, "POST", "/v1/count", '{"filter":{}}'), "healthz:", call(port, "GET", "/healthz"))
        print("  a small write:", tuple(str(x)[:200] for x in call(port, "POST", "/v1/traces", export(200000, 2000))))
        if os.path.exists(os.path.join(mnt, "rest")): os.remove(os.path.join(mnt, "rest"))
        time.sleep(3)
        print("-- room again; free:", free())
        print("  a small write:", tuple(str(x)[:200] for x in call(port, "POST", "/v1/traces", export(200001, 2000))))
        time.sleep(1.5)
        print("count:", call(port, "POST", "/v1/count", '{"filter":{}}'), "healthz:", call(port, "GET", "/healthz"))
        stop(p)
finally:
    for p in procs:
        if p.poll() is None: p.kill(); p.wait()
    subprocess.run(["hdiutil", "detach", mnt, "-force", "-quiet"])
    shutil.rmtree(root, ignore_errors=True)
