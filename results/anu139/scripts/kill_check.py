"""kill_check.py <server binary> <folder of kill_load.py> [--tenants] [--pieces] [--work <folder>]: opens a COPY of every killed store with the
binary and checks, from the log of the client: every span that was answered 200 is there exactly once, with its own word; every score that was
answered is there once; a trace whose delete was answered is gone (if nothing wrote it again later). Then one more write, a clean stop, a second
open, the same checks. Exit 1 on a fault. An operation with no answer (cut by the kill) may be there or not: it is counted, not judged."""
import http.client, json, os, shutil, signal, subprocess, sys, time, collections
B, D = sys.argv[1:3]; ARG = sys.argv[3:]
WORK = ARG[ARG.index("--work") + 1] if "--work" in ARG else "/tmp/rel-bar/work-kill"
PORT = 24618
T = "--tenants" in ARG

def start(d, log):
    flags = (["--tenants-dir", d, "--auth", "trusted-header"] if T else ["--dir", d]) + (["--pieces"] if "--pieces" in ARG else []) + ["--durability", "os"]
    p = subprocess.Popen([B, *flags, "--http-addr", f"127.0.0.1:{PORT}", "--grpc-addr", f"127.0.0.1:{PORT-1}"], stdout=log, stderr=log)
    for _ in range(600):
        if p.poll() is not None: raise SystemExit(f"the server did not start on {d}: exit {p.returncode}")
        try:
            c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5); c.request("GET", "/healthz"); r = c.getresponse(); r.read()
            if r.status == 200: return p
        except OSError: pass
        time.sleep(.05)
    raise SystemExit("no answer")

def stop(p):
    p.send_signal(signal.SIGTERM); rc = p.wait(60)
    if rc: raise SystemExit(f"stop: exit {rc}")

def check(i, log, tenant, extra):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
    H = {"content-type": "application/json", **({"x-magpie-tenant": tenant} if tenant else {})}
    def req(m, p, b=None):
        c.request(m, p, None if b is None else json.dumps(b), H); r = c.getresponse(); t = r.read().decode(); return r.status, t
    mine = [x for x in log if x["tenant"] == tenant]
    # Export everything once: every span and score line of the store.
    s, t = req("POST", "/v1/export", {}); assert s == 200, (s, t[:300])
    have = collections.Counter(); text = {}; per = collections.Counter()
    for l in t.split("\n"):
        if l:
            x = json.loads(l); k = (x["traceId"], x["spanId"]); have[k] += 1; text[k] = x.get("input") or ""; per[x["traceId"]] += 1
    s, t = req("POST", "/v1/export/scores", {}); assert s == 200, (s, t[:300])
    sc = collections.Counter((x["traceId"], x["name"]) for x in map(json.loads, filter(None, t.split("\n"))))
    f, n = [], collections.Counter()
    # The last answered delete of each trace, and whether a delete with no answer may have removed it.
    dele, maybe = {}, set()
    for x in mine:
        if x["op"] == "delete":
            if x["ok"]: dele[x["trace"]] = x
            else: maybe.add(x["trace"])
    for x in mine:
        if x["op"] != "spans" or not x["ok"]: continue
        if x["trace"] in dele or x["trace"] in maybe: continue
        n["writes"] += 1
        for sid in x["spans"]:
            k = (x["trace"], sid); n["spans"] += 1
            if have[k] != 1: f.append(("span", have[k], k))
            elif x["word"] not in text[k].split(): f.append(("text", k))
    for x in mine:
        if x["op"] == "score" and x["ok"] and x["trace"] not in dele and x["trace"] not in maybe:
            n["scores"] += 1
            if sc[(x["trace"], x["name"])] != 1: f.append(("score", sc[(x["trace"], x["name"])], x["trace"], x["name"]))
    for tr, x in dele.items():
        # a write or score of this trace that overlapped or came after the delete may be there
        if any(y["trace"] == tr and y is not x and y.get("t1", 1e18) > x["t0"] for y in mine): n["deletesNotJudged"] += 1; continue
        n["deletes"] += 1
        if per[tr]: f.append(("deleted trace is there", tr, per[tr]))
        if any(k[0] == tr for k in sc): f.append(("score of a deleted trace", tr))
    known = {x["trace"] for x in mine if x["op"] == "spans"} | extra
    for k in have:
        if k[0] not in known: f.append(("a span nobody sent", k))
    if any(v != 1 for v in have.values()): f.append(("a span twice", [k for k, v in have.items() if v != 1][:3]))
    # The index and the export agree: the unique word of 200 writes finds its spans; the counts agree.
    ask = [x for x in mine if x["op"] == "spans" and x["ok"] and x["trace"] not in dele and x["trace"] not in maybe]
    for x in ask[-120:] + ask[:80]:
        s, t = req("POST", "/v1/count", {"filter": {"text": {"words": x["word"]}}}); n["wordCounts"] += 1
        if s != 200 or json.loads(t)["count"] != len(set(x["spans"])): f.append(("word", x["word"], s, t[:100], len(x["spans"])))
    s, t = req("POST", "/v1/count", {"filter": {}}); total = json.loads(t)["count"]
    if total != len(have): f.append(("count against export", total, len(have)))
    unanswered = [x for x in mine if x["op"] == "spans" and not x["ok"]]
    n["noAnswerThere"] = sum(all(have[(x["trace"], s)] for s in x["spans"]) for x in unanswered); n["noAnswer"] = len(unanswered)
    part = [x["trace"] for x in unanswered if 0 < sum(bool(have[(x["trace"], s)]) for s in x["spans"]) < len(x["spans"])]
    if part: f.append(("a request was stored in part", part))
    return n, f

bad, tot = 0, collections.Counter()
for i in range(1000):
    a = f"{D}/acked-{i}.json"
    if not os.path.exists(a): break
    j = json.load(open(a)); log = j["log"]; d = f"{WORK}/kill-{i}"
    if os.path.exists(d): shutil.rmtree(d)
    os.makedirs(WORK, exist_ok=True); shutil.copytree(f"{D}/kill-{i}", d)
    tenants = sorted({x["tenant"] for x in log}, key=str)
    faults, sums, extra = [], collections.Counter(), {t: set() for t in tenants}
    with open(f"{WORK}/kill-{i}.server.log", "w") as L:
        for turn in (1, 2):
            p = start(d, L)
            try:
                for t in tenants:
                    n, f = check(i, log, t, extra[t]); faults += [(turn, t, *x) for x in f]
                    if turn == 1:
                        sums += n
                        tid = f"{i + 1:032x}"; extra[t].add(tid)
                        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=30)
                        c.request("POST", "/v1/traces", json.dumps({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": tid, "spanId": "00000000000000aa", "name": "after", "startTimeUnixNano": "1764000000000000000", "endTimeUnixNano": "1764000001000000000", "attributes": [{"key": "gen_ai.prompt", "value": {"stringValue": "writtenafterthekill"}}]}]}]}]}),
                                  {"content-type": "application/json", **({"x-magpie-tenant": t} if t else {})}); r = c.getresponse(); r.read(); assert r.status == 200
                    else:
                        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=30)
                        c.request("POST", "/v1/count", json.dumps({"filter": {"text": {"words": "writtenafterthekill"}}}), {"content-type": "application/json", **({"x-magpie-tenant": t} if t else {})}); r = c.getresponse(); v = r.read()
                        if json.loads(v) != {"count": 1}: faults.append((2, t, "the write after the kill", v.decode()))
            finally: stop(p)
    tot += sums; bad += bool(faults)
    print(json.dumps({"i": i, "killedAfterS": j["killedAfterS"], "durability": j["durability"], **sums, "faults": len(faults)}), flush=True)
    for x in faults[:8]: print("   FAULT", x, flush=True)
    shutil.rmtree(d)
print(json.dumps({"stores": i, "badStores": bad, **tot}))
sys.exit(1 if bad else 0)
