"""kill_load.py <old server binary> <folder> <n> [--tenants] [--pieces]: n times: start the 0.1.0 server on a new folder, send spans, upserts,
scores and deletes from 6 threads, SIGKILL at a random moment. Every write answered 200 goes to acked-<i>.json."""
import http.client, json, os, random, signal, subprocess, sys, threading, time
B, OUT, N = sys.argv[1], sys.argv[2], int(sys.argv[3])
ARG = sys.argv[4:]
PORT = 24518
os.makedirs(OUT, exist_ok=True)

def span(r, tid, sid, parent, seq, words):
    t = 1764000000000 + seq
    return {"traceId": tid, "spanId": sid, "name": f"s{seq}", "kind": 1, "startTimeUnixNano": str(t * 10**6), "endTimeUnixNano": str((t + 5) * 10**6), **({"parentSpanId": parent} if parent else {}),
            "attributes": [{"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}}, {"key": "gen_ai.request.model", "value": {"stringValue": "made-up"}}, {"key": "gen_ai.usage.input_tokens", "value": {"intValue": str(seq % 100)}},
                           {"key": "gen_ai.prompt", "value": {"stringValue": words}}]}

for i in range(N):
    r0 = random.Random(1000 + i)
    d = f"{OUT}/kill-{i}"
    dur = ["os", "disk"][i % 2]
    flags = (["--tenants-dir", d, "--auth", "trusted-header"] if "--tenants" in ARG else ["--dir", d]) + ["--durability", dur] + (["--pieces"] if "--pieces" in ARG else [])
    p = subprocess.Popen([B, *flags, "--http-addr", f"127.0.0.1:{PORT}", "--grpc-addr", f"127.0.0.1:{PORT-1}"], stdout=subprocess.DEVNULL, stderr=open(f"{OUT}/kill-{i}.log", "w"))
    for _ in range(100):
        try:
            c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=2); c.request("GET", "/healthz"); c.getresponse().read(); break
        except OSError: time.sleep(.05)
    lock, log, stop = threading.Lock(), [], threading.Event()
    def work(w):
        r = random.Random(i * 100 + w); seq = w * 10_000_000; mine = []
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=20)
        tenant = ["acme", "beta"][w % 2] if "--tenants" in ARG else None
        H = {"content-type": "application/json", **({"x-magpie-tenant": tenant} if tenant else {})}
        while not stop.is_set():
            k = r.random(); seq += 100
            if k < .78 or len(mine) < 8:
                tid = f"{r.getrandbits(128):032x}"; ids = [f"{r.getrandbits(64) | 1:016x}" for _ in range(r.randrange(1, 12))]
                word = f"uniq{w}x{seq}"
                big = " ".join(f"w{r.randrange(5000)}" for _ in range(r.choice([5, 60, 1500])))
                ss = [span(r, tid, x, ids[0] if j else None, seq + j, f"{word} {big}") for j, x in enumerate(ids)]
                path, body, rec = "/v1/traces", {"resourceSpans": [{"resource": {"attributes": []}, "scopeSpans": [{"spans": ss}]}]}, {"op": "spans", "trace": tid, "spans": ids, "word": word}
                if r.random() < .15 and mine:   # the same span ids again (a client's retry)
                    path, body, rec = mine[-1]["_req"]
            elif k < (.985 if "--long" in ARG else .92):
                m = r.choice(mine); sc = {"traceId": m["trace"], "name": f"q{seq}", "value": .5, "at": 1764000000000 + seq}
                path, body, rec = "/v1/scores", {"scores": [sc]}, {"op": "score", "trace": m["trace"], "name": sc["name"]}
            else:
                m = r.choice(mine[:-1]); path, body, rec = "/v1/traces/delete", {"traceIds": [m["trace"]]}, {"op": "delete", "trace": m["trace"]}
            t0 = time.monotonic()
            with lock: log.append({**{k: v for k, v in rec.items() if k != "_req"}, "tenant": tenant, "w": w, "t0": t0, "ok": False}); me = len(log) - 1
            try:
                c.request("POST", path, json.dumps(body), H); a = c.getresponse(); t = a.read()
            except (OSError, http.client.HTTPException): return
            if a.status == 200 and b"partialSuccess" not in t.replace(b'"partialSuccess":{}', b"").replace(b'"partialSuccess":null', b""):
                with lock: log[me]["ok"] = True; log[me]["t1"] = time.monotonic()
                if rec["op"] == "spans": mine.append({**rec, "_req": (path, body, rec)})
                if rec["op"] == "delete": mine[:] = [x for x in mine if x["trace"] != rec["trace"]]
            else: print("not taken", i, a.status, t[:200])
    ts = [threading.Thread(target=work, args=(w,)) for w in range(6)]
    for t in ts: t.start()
    at = (r0.random() * 9 + 4) if "--long" in ARG else r0.choice([.15, .3, .45, .52, .6, .8, 1.02, 1.3, 1.7, 2.4, 3.1, 4.5]) + r0.random() * .12
    time.sleep(at); p.send_signal(signal.SIGKILL); p.wait(); stop.set()
    for t in ts: t.join()
    json.dump({"killedAfterS": round(at, 3), "durability": dur, "log": log}, open(f"{OUT}/acked-{i}.json", "w"))
    print(json.dumps({"i": i, "killedAfterS": round(at, 3), "durability": dur, "writes": len(log), "answered": sum(x["ok"] for x in log), "spansAnswered": sum(len(x["spans"]) for x in log if x["ok"] and x["op"] == "spans"), "scores": sum(x["op"] == "score" and x["ok"] for x in log), "deletes": sum(x["op"] == "delete" and x["ok"] for x in log)}), flush=True)
