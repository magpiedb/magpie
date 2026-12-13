#!/usr/bin/env python3
"""Starts a server on <store>, sends OTLP exports (JSON, 200 spans of about 2 KB each) from 8 connections for 6 seconds, and kills it
with SIGKILL while they go on. usage: writes.py <server program> <store>"""
import http.client, json, re, subprocess, sys, threading, time

program, store = sys.argv[1:3]
p = subprocess.Popen([program, "--dir", store, "--no-ui", "--durability", "os", "--http-addr", "127.0.0.1:43297", "--grpc-addr", "127.0.0.1:43298"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
taken = [0] * 8


def send(n):
    i = 0
    while p.poll() is None:
        t = time.time_ns()
        spans = [{"traceId": f"{n + 1:08x}{i:016x}{0:08x}", "spanId": f"{n + 1:04x}{i:08x}{k:04x}", "name": f"step {k}", "startTimeUnixNano": str(t + k), "endTimeUnixNano": str(t + k + 1000),
                  "attributes": [{"key": "input.value", "value": {"stringValue": " ".join(f"word{(i * 31 + k * 7 + j) % 5000}" for j in range(220))}}]} for k in range(200)]
        try:
            c = http.client.HTTPConnection("127.0.0.1", 43297, timeout=20)
            c.request("POST", "/v1/traces", json.dumps({"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]}), {"content-type": "application/json"})
            if c.getresponse().status == 200:
                taken[n] += 200
                i += 1
        except OSError:
            time.sleep(0.05)


threads = [threading.Thread(target=send, args=(n,)) for n in range(8)]
for t in threads:
    t.start()
while sum(taken) == 0:
    time.sleep(0.05)
time.sleep(6)
p.kill()
for t in threads:
    t.join()
print(json.dumps({"spans_answered_200": sum(taken)}))
