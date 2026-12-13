"""A load, its merge and the digest of its export, per side and data set. Counts, bytes and CPU seconds; no times."""
import json, os, subprocess as sp, sys, tempfile, shutil, threading, queue
from pathlib import Path
D = Path(os.environ["DATA"])
V = "zstd9-b1048576"
sides = [s.split("=") for s in os.environ["SIDES"].split()]  # label=binary=0|1
sets = sys.argv[1:]
lanes = int(os.getenv("LANES", "4"))
Path("/tmp/pwm").mkdir(exist_ok=True)
oracle = Path("/tmp/pwm/oracle.json")
oracle.write_text(json.dumps({"results": [{"key": "export", "answer": {"lines": 0, "multiset": "x"}}]}))
lock = threading.Lock()

def run(cpus, env, *cmd, ok=(0,)):
    with tempfile.TemporaryFile("w+") as out, tempfile.TemporaryFile("w+") as err:
        p = sp.Popen(["taskset", "-c", cpus, *map(str, cmd)], stdout=out, stderr=err, env={**os.environ, **env})
        _, st, ru = os.wait4(p.pid, 0)
        p.returncode = os.waitstatus_to_exitcode(st)
        out.seek(0); err.seek(0)
        if p.returncode not in ok:
            raise RuntimeError(f"{cmd[:2]} {p.returncode} {err.read()[-2000:]}")
        return out.read(), ru

def one(lane, label, binary, on, name):
    cpus = f"{8*lane}-{8*lane+7}"
    env = {"MAGPIE_BENCH_PIECES": on}
    with tempfile.TemporaryDirectory(dir="/tmp/pwm") as w:
        d = Path(w) / "store"
        _, ru = run(cpus, env, binary, "ingest", D / name, d, V)
        s = json.loads(d.with_suffix(".ingest.json").read_text())
        m, _ = run(cpus, env, binary, "merge", d, V)
        m = json.loads(m)
        every = sum(p.stat().st_size for p in d.rglob("*") if p.is_file())
        out = Path(w) / "digest.json"
        run(cpus, env, binary, "g6-digest", d, V, out, "--oracle", oracle, ok=(1,))
        g = json.loads(out.read_text())["results"][0]["answer"]
        pc = {k.split(" (")[0][:28]: v for k, v in s["writer_counts"].get("pieces", {}).items()}
        row = dict(set=name, side=label, on=on, spans=s["spans"], L=m["published_file_bytes"], W=every, seg=[s["segments"], m["segments_before"], m["segments_after"]],
                   groups=s["bulk_load"], cpu=round(ru.ru_utime + ru.ru_stime, 2), rss=s["peak_rss_bytes"], digest=g["multiset"], lines=g["lines"], counts=pc, budget=s["budget"])
        with lock:
            with open(os.environ["OUT"], "a") as f:
                f.write(json.dumps(row) + "\n")
            print(name, label, "L", row["L"], "cpu", row["cpu"], "rssMB", row["rss"] >> 20, row["groups"], row["seg"], row["digest"][:8], flush=True)

q = queue.Queue()
for name in sets:
    for s in sides:
        q.put((*s, name))
bad = []
def lane(k):
    while True:
        try: job = q.get_nowait()
        except queue.Empty: return
        try: one(k, *job)
        except Exception as e:
            bad.append((job, str(e))); print("FAILED", job, e, flush=True)
ts = [threading.Thread(target=lane, args=(k + int(os.getenv("LANE0", "0")),)) for k in range(lanes)]
[t.start() for t in ts]; [t.join() for t in ts]
sys.exit(bool(bad))
