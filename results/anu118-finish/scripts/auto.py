#!/usr/bin/env python3
"""A server with --upgrade auto on <store>, from its start to its first accepted write. One line of JSON.
usage: auto.py <store> <label> <program name> <set> <program> <log file>"""
import http.client, json, re, signal, subprocess, sys, time

store, label, name, set_, program, log = sys.argv[1:7]
port = 43197
t0 = time.monotonic()
p = subprocess.Popen([program, "--dir", store, "--upgrade", "auto", "--no-ui", "--http-addr", f"127.0.0.1:{port}", "--grpc-addr", f"127.0.0.1:{port + 1}"], stdout=subprocess.DEVNULL, stderr=open(log, "w"))


def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        c.request(method, path, body, {"content-type": "application/json"} if body else {})
        r = c.getresponse()
        return r.status, r.read().decode()
    except OSError:
        return None, ""
    finally:
        c.close()


now = lambda: round(time.monotonic() - t0, 2)
first = ready = write = None
steps, refused = {}, 0
while write is None and p.poll() is None:
    s, text = ask("GET", "/healthz")
    if s is not None and first is None:
        first = (now(), s)
    m = re.search(r"step (\d) of", text)
    if m:
        steps.setdefault(m.group(1), now())
    if s == 200 and ready is None:
        ready = now()
    w, _ = ask("POST", "/v1/traces", '{"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":"0af7651916cd43dd8448eb211c80319c","spanId":"b7ad6b7169203331","name":"after the upgrade","startTimeUnixNano":"1765432100000000000","endTimeUnixNano":"1765432101000000000"}]}]}]}')
    if w == 200:
        write = now()
    elif w == 503:
        refused += 1
    time.sleep(0.02)
s, count = ask("POST", "/v1/count", "{}")
p.send_signal(signal.SIGTERM)
rc = p.wait()
print(json.dumps({"label": label, "bin": name, "set": set_, "first_answer_s": first and first[0], "first_status": first and first[1], "step_began_s": steps, "ready_s": ready, "first_write_taken_s": write, "writes_refused": refused,
                  "spans_after": json.loads(count).get("count") if s == 200 else None, "rc": rc}))
