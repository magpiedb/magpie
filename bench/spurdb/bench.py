#!/usr/bin/env python3
"""bench/spurdb: SpurDB and Magpie on one machine, the same bytes, every answer checked (ANU-137).

  bench.py load     <engine> <data> [--conns N] [--seconds S]   an empty store, the pool of <data>, then the store at rest
  bench.py queries  <engine> <data> [--runs 20] [--cold 20]     the questions on the store that `load` kept
  bench.py visible  <engine> [--n 20] [--mbps M]                how long until a sent span is found (idle, or under a load)
  bench.py kills    <engine> <data> [--mbps M] [--kills 10]     SIGKILL during a load; accepted against found
  bench.py acks     <engine> <data>                             the system calls of ONE request, until the 200 (strace)
  bench.py disk     <engine> <data> --label <l>                 the sizes of a store again (after compact.py)
  bench.py sender-alone                                         the sender against a server that does nothing

<engine> = name[+option...]@storage, for example:
  spurdb-iceberg@local  spurdb-parquet@s3  magpie@local  magpie+pieces+t4@local  magpie+os@local  magpie@s3
Options of Magpie: pieces (--pieces on; without it --pieces off), tN (N indexing threads: a build for this test only, magpie-threads.patch),
os (--durability os). Options of both: c8 (8 CPUs, not 4), b2 / any word: a label only.

A server runs alone in its own systemd unit: AllowedCPUs 0-3 (or 0-7), MemoryMax 16G, no swap. The sender and the
query clients run on CPUs 8-15. Results: one JSON file per step in $OUT. No text of a data set goes into them.
"""
import argparse, atexit, datetime, hashlib, http.client, json, os, random, re, shutil, signal, socket, subprocess, sys, threading, time

W = os.environ.get("W", "/mnt/nvme")                 # everything of the run is under this folder
OUT = os.environ.get("OUT", f"{W}/out")
LOCAL = os.environ.get("LOCAL_TEST") == "1"           # a try on a laptop: no systemd, no cgroup, no cache drop
SPURLOAD = os.environ.get("SPURLOAD", f"{W}/bin/spurload")
SPURDB = os.environ.get("SPURDB", f"{W}/venv/bin/spurdb")
MAGPIE = os.environ.get("MAGPIE", f"{W}/bin/magpie-server")
MAGPIE_T = os.environ.get("MAGPIE_T", f"{W}/bin/magpie-server-threads")
BUCKET = os.environ.get("BUCKET", "")
CLIENT_CPUS = "8-15"
MEM = 16 << 30
PORT = int(os.environ.get("PORT", "24500"))          # never 4318 or 14318: a Magpie of the user can listen there
SQLPORT = PORT + 1


def now():
    return time.time()


def say(*a):
    print(datetime.datetime.now(datetime.timezone.utc).strftime("%H:%M:%S"), *a, flush=True)


def hashed(text):
    """A text of a server or of an error can hold a part of a real text: it goes to the screen, its hash to the result file."""
    say("text:", text)
    return f"sha256:{hashlib.sha256(text.encode()).hexdigest()[:16]}"


def reason(x):
    """The type of an error, its code (such as TIMEOUT) and the hash of its text."""
    code = re.match(r"[A-Z_]{4,}", str(x))
    return f"{type(x).__name__}: {code.group() + ' ' if code else ''}{hashed(str(x)[:300])}"


def q_rank(v, p):
    v = sorted(v)
    import math
    return v[max(0, math.ceil(p * len(v)) - 1)] if v else None


def timing(ms):
    return {"runs": len(ms), "median_ms": round(q_rank(ms, 0.5), 3), "p95_ms": round(q_rank(ms, 0.95), 3), "min_ms": round(min(ms), 3), "max_ms": round(max(ms), 3)}


class Engine:
    def __init__(self, spec):
        self.spec = spec
        name, self.storage = spec.split("@")
        self.name, *self.opts = name.split("+")
        self.spur = self.name.startswith("spurdb")
        self.cpus = "0-7" if "c8" in self.opts else "0-3"
        self.unit = "bench-" + re.sub(r"[^a-z0-9]+", "-", spec)
        self.proc = None
        self.log = f"{OUT}/log/{self.unit}.log"
        atexit.register(lambda: self.alive() and self.stop())  # no server stays behind after an error
        os.makedirs(f"{OUT}/log", exist_ok=True)

    def store(self, data):
        self.data = data
        # the CPU count and the labels of a query run do not make another store
        self.key = re.sub(r"[^a-z0-9]+", "-", self.spec) + "-" + data
        self.dir = f"{W}/store/{self.key}"
        self.s3 = f"s3://{BUCKET}/{self.key}"
        return self

    def wipe(self):
        shutil.rmtree(self.dir, ignore_errors=True)
        if self.storage == "s3":
            subprocess.run(["aws", "s3", "rm", "--recursive", "--only-show-errors", self.s3 + "/"], check=True)
        os.makedirs(self.dir)

    def command(self, read_only=False):
        env = {}
        if self.spur:
            fmt = "parquet" if "parquet" in self.name else "iceberg"
            h = "127.0.0.1"
            env = {"SPURDB_TABLE_FORMAT": fmt, "SPURDB_WRITER_HOST": f"{h}:{PORT}", "SPURDB_QUERY_HOST": f"{h}:{SQLPORT}", "SPURDB_DASHBOARD_HOST": f"{h}:{PORT+2}",
                   "SPURDB_QUERY_METRICS_HOST": f"{h}:{PORT+3}", "SPURDB_DASHBOARD_METRICS_ADDR": f"{h}:{PORT+4}", "SPURDB_QUERY_CACHE_DIR": f"{self.dir}/cache", "SPURDB_LOG_LEVEL": "info",
                   "HOME": f"{W}/home", "AWS_REGION": "us-east-1", "AWS_DEFAULT_REGION": "us-east-1"}
            path = f"{self.dir}/db" if self.storage == "local" else self.s3
            if self.storage == "s3":
                env["SPURDB_ICEBERG_CATALOG_URI"] = f"sqlite://{self.dir}/catalog.db?mode=rwc"
            if "kills" in self.opts or "rows" in self.opts:
                env["SPURDB_QUERY_MAX_ROWS"] = "100000000"
            cmd = [SPURDB, "start-server", "--storage-path", path]
            if "writer" in self.opts:
                cmd += ["--services", "writer"]
            return cmd, env
        t = next((int(o[1:]) for o in self.opts if re.fullmatch(r"t\d+", o)), None)
        env = {"AWS_REGION": "us-east-1", "AWS_DEFAULT_REGION": "us-east-1"}
        if t is not None:
            env["MAGPIE_BENCH_INDEXING_THREADS"] = str(t)
        cmd = [MAGPIE if t is None else MAGPIE_T]
        ports = ["--http-addr", f"127.0.0.1:{PORT}", "--grpc-addr", f"127.0.0.1:{PORT+1}"]
        if read_only:
            return cmd + ["--s3", self.s3, "--read-only", "--cache-dir", f"{self.dir}/cache", "--cache-mb", "200000"] + ports, env
        cmd += ["--dir", f"{self.dir}/db"] + ports
        cmd += ["--pieces", "on" if "pieces" in self.opts else "off"]
        if "os" in self.opts:
            cmd += ["--durability", "os"]
        if self.storage == "s3":
            cmd += ["--s3", self.s3]
        return cmd, env

    def start(self, read_only=False):
        cmd, env = self.command(read_only)
        self.ro = read_only
        # On 2026-12-12 a local try found a port in use by another Magpie, its own server ended, and the ready check
        # and the sender talked to the OTHER server. So: every port must be free before the start, and the process
        # that listens must be ours before anything is sent (`ours`).
        for p in range(PORT, PORT + 5):
            with socket.socket() as k:
                if k.connect_ex(("127.0.0.1", p)) == 0:
                    sys.exit(f"bench.py: port {p} is in use by another program: nothing is started, nothing is sent")
        t0 = now()
        if LOCAL:
            self.proc = subprocess.Popen(cmd, env={**os.environ, **env}, stdout=open(self.log, "ab"), stderr=subprocess.STDOUT, cwd=self.dir, start_new_session=True)
        else:
            subprocess.run(["systemctl", "reset-failed", self.unit], capture_output=True)
            p = ["systemd-run", "--quiet", f"--unit={self.unit}", "--collect", "-p", f"AllowedCPUs={self.cpus}", "-p", f"MemoryMax={MEM}", "-p", "MemorySwapMax=0", "-p", "LimitNOFILE=1048576",
                 "-p", f"StandardOutput=append:{self.log}", "-p", f"StandardError=append:{self.log}", "-p", "TimeoutStopSec=900", "-p", f"WorkingDirectory={self.dir}", "-p", "KillMode=mixed"]
            p += [f"--setenv={k}={v}" for k, v in env.items()]
            subprocess.run(p + cmd, check=True)
        self.wait_ready(t0)
        self.ours()
        return now() - t0

    def ours(self):
        """The process that listens on PORT is the one that this script started."""
        if LOCAL:
            pids = subprocess.run(["lsof", "-nP", "-t", f"-iTCP:{PORT}", "-sTCP:LISTEN"], capture_output=True, text=True).stdout.split()
        else:
            pids = re.findall(r"pid=(\d+)", subprocess.run(["ss", "-Hltnp", f"sport = :{PORT}"], capture_output=True, text=True).stdout)
        kids = {str(self.pid())}
        ps = [l.split() for l in subprocess.run(["ps", "-A", "-o", "pid=,ppid="], capture_output=True, text=True).stdout.splitlines()]
        for _ in range(4):
            kids |= {a for a, b in ps if b in kids}
        if not pids or not set(pids) <= kids:
            sys.exit(f"bench.py: port {PORT} is served by {pids}, not by the server of this run: nothing is sent")

    def wait_ready(self, t0, limit=900):
        c = last = None
        while True:
            if not self.alive():
                raise RuntimeError(f"{self.spec}: the server ended at its start: {self.tail()}")
            try:
                if self.spur and "writer" in self.opts:
                    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5)
                    c.request("GET", "/health")
                    if c.getresponse().status == 200:
                        return
                elif self.spur:
                    c = Client(self)
                    c.sql("SELECT count(*) AS n FROM traces WHERE start_time < TIMESTAMP '1971-01-01 00:00:00'") if self.has_table() else c.sql("SELECT 1 AS n")
                    c.close()
                    return
                else:
                    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5)
                    c.request("GET", "/healthz")
                    if c.getresponse().status == 200:
                        return
                last = "not ready"
            except Exception as e:
                last = e
                if c is not None:
                    c.close()
            if now() - t0 > limit:
                raise RuntimeError(f"{self.spec}: the server did not start: {last}: {self.tail()}")
            time.sleep(0.02)

    def has_table(self):
        return "parquet" not in self.name

    def tail(self):
        return subprocess.run(["tail", "-n", "5", self.log], capture_output=True, text=True).stdout[-1500:]

    def pid(self):
        if LOCAL:
            return self.proc.pid
        return int(subprocess.run(["systemctl", "show", "-p", "MainPID", "--value", self.unit], capture_output=True, text=True).stdout or 0)

    def alive(self):
        if LOCAL:
            return self.proc is not None and self.proc.poll() is None
        return subprocess.run(["systemctl", "is-active", "--quiet", self.unit]).returncode == 0

    def stop(self):
        t0 = now()
        if LOCAL:
            self.proc.terminate()
            self.proc.wait(900)
            code = self.proc.returncode
        else:
            r = subprocess.run(["systemctl", "stop", self.unit], capture_output=True)
            code = r.returncode
        return {"seconds": round(now() - t0, 3), "code": code}

    def kill(self):
        if LOCAL:
            os.killpg(self.proc.pid, signal.SIGKILL)
            self.proc.wait()
        else:
            subprocess.run(["systemctl", "kill", "-s", "KILL", self.unit], check=True)
            while self.alive() or subprocess.run(["systemctl", "show", "-p", "LoadState", "--value", self.unit], capture_output=True, text=True).stdout.strip() == "loaded":
                time.sleep(0.01)

    def cgroup(self):
        return f"/sys/fs/cgroup/system.slice/{self.unit}.service"

    # ---- the three sizes of the store (bench/fair-disk.mjs: W, A, L), read after a clean stop ----
    def disk(self):
        root = f"{self.dir}/db"
        out = {"state": "the server is stopped"}
        if self.storage == "s3":
            r = subprocess.run(["aws", "s3api", "list-objects-v2", "--bucket", BUCKET, "--prefix", self.key + "/", "--query", "Contents[].[Size,Key]", "--output", "json"], capture_output=True, text=True, check=True)
            files = [(k, n) for n, k in json.loads(r.stdout) or []]
            out["allocated_bytes"] = None
        else:
            files = [(os.path.relpath(os.path.join(d, f), root), os.path.getsize(os.path.join(d, f))) for d, _, fs in os.walk(root) for f in fs]
            out["allocated_bytes"] = int(subprocess.run(["du", "-s", "--block-size=1" if sys.platform == "linux" else "-k", root], capture_output=True, text=True).stdout.split()[0]) * (1 if sys.platform == "linux" else 1024)
        out["file_bytes"], out["files"] = sum(n for _, n in files), len(files)
        try:
            out.update(self.live(files))
        except Exception as e:
            out["live_bytes"], out["live_error"] = None, f"{type(e).__name__}: {str(e)[:300]}"
        return out

    def files(self):
        """The .parquet files of the store now."""
        if self.storage == "s3":
            r = subprocess.run(["aws", "s3api", "list-objects-v2", "--bucket", BUCKET, "--prefix", self.key + "/", "--query", "Contents[].[Key]", "--output", "text"], capture_output=True, text=True)
            return sum(k.endswith(".parquet") for k in r.stdout.split())
        return sum(f.endswith(".parquet") for _, _, fs in os.walk(f"{self.dir}/db") for f in fs)

    def live(self, files):
        if self.spur and "parquet" in self.name:
            p = [n for k, n in files if k.endswith(".parquet")]
            return {"live_bytes": sum(p), "live_files": len(p), "live_is": "every .parquet file (a plain Parquet table has no list of files)"}
        if self.spur:
            import sqlite3
            from pyiceberg.table import StaticTable
            cat = f"{self.dir}/db/catalog.db" if self.storage == "local" else f"{self.dir}/catalog.db"
            loc = sqlite3.connect(cat).execute("select metadata_location from iceberg_tables where table_name='traces_table'").fetchone()[0]
            t = StaticTable.from_metadata(loc, {"s3.region": "us-east-1"})
            f = t.inspect.files().select(["file_size_in_bytes", "record_count"]).to_pylist()
            days = len(t.inspect.partitions())
            return {"live_bytes": sum(x["file_size_in_bytes"] for x in f), "live_files": len(f), "live_rows": sum(x["record_count"] for x in f), "day_partitions": days,
                    "snapshots": len(t.metadata.snapshots), "live_is": "the data files of the current Iceberg snapshot"}
        if self.storage == "s3":
            m = sorted(k for k, _ in files if "/manifest/" in k)[-1]
            man = json.loads(subprocess.run(["aws", "s3", "cp", "--only-show-errors", f"s3://{BUCKET}/{m}", "-"], capture_output=True, text=True, check=True).stdout)
            sizes = [f["size"] if isinstance(f, dict) else f[1] for f in (man["files"].values() if isinstance(man["files"], dict) else man["files"])]
            return {"live_bytes": sum(sizes), "live_files": len(sizes), "live_is": "the files of the newest manifest in the bucket"}
        ids = set()
        segs = 0
        for m in ("meta.json", "traces/meta.json"):
            s = json.load(open(f"{self.dir}/db/{m}"))["segments"]
            ids |= {(os.path.dirname(m), x["segment_id"].replace("-", "")) for x in s}
            segs += len(s) if m == "meta.json" else 0
        live = [n for k, n in files if (os.path.dirname(k), os.path.basename(k).split(".")[0]) in ids]
        return {"live_bytes": sum(live), "live_files": len(live), "span_segments": segs, "log_bytes": sum(n for k, n in files if k.startswith("wal")), "live_is": "the segment files that both meta.json name"}


class Client:
    """One client connection, as a program uses it: HTTP/1.1 and JSON for Magpie, ADBC Flight SQL and Arrow for SpurDB."""

    def __init__(self, e):
        self.e = e
        if e.spur:
            import warnings
            warnings.filterwarnings("ignore")
            import adbc_driver_flightsql.dbapi as f
            self.c = f.connect(f"grpc://127.0.0.1:{SQLPORT}", db_kwargs={"adbc.flight.sql.client_option.with_max_msg_size": str(1 << 30)})
            self.k = self.c.cursor()
        else:
            self.c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=600)

    def sql(self, s):
        if self.k is None:
            self.k = self.c.cursor()
        self.k.execute(s)
        return self.k.fetch_arrow_table().to_pylist()

    def post(self, path, body):
        self.c.request("POST", path, json.dumps(body), {"content-type": "application/json"})
        return self._json(path)

    def get(self, path):
        self.c.request("GET", path)
        return self._json(path)

    def _json(self, path):
        r = self.c.getresponse()
        b = r.read()
        if r.status != 200:
            raise RuntimeError(f"{path}: HTTP {r.status} {b[:200]}")
        return json.loads(b)

    def close(self):
        if self.e.spur:
            self.k.close()
        self.c.close()


def count(e, c=None):
    own = c is None
    c = c or Client(e)
    try:
        return c.sql("SELECT count(*) AS n FROM traces")[0]["n"] if e.spur else c.post("/v1/count", {})["count"]
    finally:
        if own:
            c.close()


# ---------- what a server used: its cgroup, every 0.5 s ----------
class Sampler(threading.Thread):
    def __init__(self, e):
        super().__init__(daemon=True)
        self.e, self.rows, self.stop_ = e, [], threading.Event()

    def read(self):
        if LOCAL:
            return None
        g = self.e.cgroup()
        try:
            m = dict(l.split() for l in open(f"{g}/memory.stat"))
            cpu = int(open(f"{g}/cpu.stat").read().split("usage_usec ")[1].split()[0]) / 1e6
            cur = int(open(f"{g}/memory.current").read())
        except (FileNotFoundError, IndexError, OSError):
            return None
        wr = 0
        for l in open("/proc/diskstats"):
            f = l.split()
            if f[2] == NVME:
                wr, rd, busy = int(f[9]) * 512, int(f[5]) * 512, int(f[12])
        return {"t": now(), "cpu_s": cpu, "anon": int(m["anon"]), "file": int(m["file"]), "current": cur, "disk_written": wr, "disk_read": rd, "disk_busy_ms": busy}

    def run(self):
        while not self.stop_.is_set():
            r = self.read()
            if r:
                self.rows.append(r)
            self.stop_.wait(0.5)

    def between(self, a, b):
        v = [r for r in self.rows if a <= r["t"] <= b]
        if len(v) < 2:
            return None
        s = v[-1]["t"] - v[0]["t"]
        d = lambda k: v[-1][k] - v[0][k]
        return {"seconds": round(s, 2), "cpu_seconds": round(d("cpu_s"), 2), "mean_cpus": round(d("cpu_s") / s, 3), "anon_max_mb": round(max(r["anon"] for r in v) / 1e6, 1),
                "memory_current_max_mb": round(max(r["current"] for r in v) / 1e6, 1), "disk_written_mb": round(d("disk_written") / 1e6, 1), "disk_read_mb": round(d("disk_read") / 1e6, 1),
                "disk_busy_share": round(d("disk_busy_ms") / 1000 / s, 3)}

    def finish(self):
        self.stop_.set()
        self.join()


NVME = os.path.basename(subprocess.run(["findmnt", "-no", "SOURCE", W], capture_output=True, text=True).stdout.strip()) if not LOCAL else ""


def sender(e, data, args, out, wait=True):
    cmd = ([] if LOCAL else ["taskset", "-c", CLIENT_CPUS]) + [SPURLOAD, "send", "--pool", f"{W}/pool/{data}", "--url", f"http://127.0.0.1:{PORT}/v1/traces", "--threads", "8", "--out", out] + [str(a) for a in args]
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=open(f"{OUT}/log/sender.log", "ab"), text=True)
    if not wait:
        return p
    o, _ = p.communicate()
    ru = None
    if p.returncode != 0:
        raise RuntimeError(f"the sender failed: {o[-500:]}")
    return json.load(open(out))


def drop_caches():
    if not LOCAL:
        subprocess.run("sync; echo 3 > /proc/sys/vm/drop_caches", shell=True, check=True)


def save(step, e, data, r):
    r = {"step": step, "engine": e.spec if e else None, "data": data, "unix": now(), "machine": MACHINE, **r}
    n = f"{step}--{re.sub(r'[^a-zA-Z0-9]+', '-', e.spec) if e else 'none'}--{data}.json"
    path = f"{OUT}/{n}"
    if os.path.exists(path):  # never over an older result
        i = 2
        while os.path.exists(f"{path[:-5]}.{i}.json"):
            i += 1
        path = f"{path[:-5]}.{i}.json"
    json.dump(r, open(path, "w"), indent=1)
    say("->", path)


MACHINE = os.environ.get("MACHINE", "local try")


def default_conns(e, data):
    """The best of the steps c2, c2b and d1: connections of the closed loop of the sender."""
    if not e.spur:
        return 32
    return 64 if data == "heavy" else 2048 if e.storage == "s3" or "c8" in e.opts else 1024




def sender_cpu(pid):
    try:
        f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")
    except (FileNotFoundError, IndexError):
        return None


def load(a):
    e = Engine(a.engine).store(a.data)
    truth = json.load(open(f"{W}/pool/{a.data}.truth.json")) if not a.seconds else None
    conns = a.conns or default_conns(e, a.data)
    e.wipe()
    drop_caches()
    started = e.start()
    s = Sampler(e)
    s.start()
    time.sleep(1)
    tmp = f"{W}/tmp/send-{os.getpid()}.json"
    sargs = ["--conns", conns] + (["--seconds", a.seconds, "--window", a.window] if a.seconds else ["--rounds", truth["rule"]["rounds"]]) + (["--mbps", a.mbps] if a.mbps else [])
    p = sender(e, a.data, sargs, tmp, wait=False)
    top = 0.0
    c0 = None
    while p.poll() is None:
        x = sender_cpu(p.pid)
        top = max(top, x or 0)
        time.sleep(0.2)
    o = p.stdout.read()
    if p.returncode != 0:
        raise RuntimeError(f"the sender failed: {o[-500:]}")
    t = json.load(open(tmp))
    os.remove(tmp)
    sent_from, sent_to = t["unix_start"], t["unix_start"] + t["seconds"]
    r = {"cpus": e.cpus, "start_seconds": round(started, 3), "send": t, "sender_cpu_seconds": round(top, 2), "sender_mean_cpus": round(top / t["seconds"], 2), "during_send": s.between(sent_from, sent_to)}
    if t["seconds"] > 30:
        r["during_steady_window"] = s.between(sent_from + 10, min(sent_to, sent_from + 10 + (a.window if a.seconds else 1e9)))
    # found: the time from the last 200 until every accepted span is counted
    want = t["spans"]
    if "writer" not in e.opts:
        c = Client(e)
        got, errors = -1, {}
        while now() - sent_to < (600 if not errors else 60):
            try:
                got = count(e, c)
            except Exception as x:  # a server that refuses the count: said in the result, and asked again for a minute
                k = reason(x)
                errors[k] = errors.get(k, 0) + 1
                c.close()
                c = Client(e)
                time.sleep(1)
            if got >= want:
                break
            time.sleep(0.05)
        r["found"] = {"spans_accepted": want, "spans_found": got, "seconds_after_the_last_200": round(now() - sent_to, 3), "ok": got == want, "errors": errors}
        if errors:
            r["found"]["server_log"] = [hashed(re.sub(r"\x1b\[[0-9;]*m", "", l)[:400]) for l in open(e.log, errors="replace").read().splitlines() if "ERROR" in l][-3:]
        c.close()
        r["seconds_until_all_found"] = round(now() - sent_from, 3)
    if e.storage == "s3" and not e.spur:
        c = Client(e)
        while now() - sent_to < 900:
            st = c.get("/v1/storage")
            if st.get("notUploadedForMs") is None and st.get("walSeq") == st.get("localWalSeq"):
                break
            time.sleep(0.2)
        r["all_in_the_bucket_seconds_after_the_last_200"] = round(now() - sent_to, 3)
        c.close()
    # quiet: the work that goes on after the load (merges), until the server uses under 0.1 CPU for 5 s
    if not LOCAL:
        t1 = now()
        while now() - t1 < 900:
            time.sleep(5)
            b = s.between(now() - 5.2, now())
            if b and b["mean_cpus"] < 0.1:
                break
        r["quiet_seconds_after_the_last_200"] = round(now() - sent_to - 5, 1)
        r["until_quiet"] = s.between(sent_from, now())
        try:
            r["memory_peak_mb"] = round(int(open(f"{e.cgroup()}/memory.peak").read()) / 1e6, 1)
        except OSError:
            pass
        r["oom_kills"] = open(f"{e.cgroup()}/memory.events").read().split()
    if not e.spur:
        m = http.client.HTTPConnection("127.0.0.1", PORT)
        m.request("GET", "/metrics")
        r["server_metrics"] = [l for l in m.getresponse().read().decode().splitlines() if l and not l.startswith("#") and "_bucket" not in l and "route" not in l][:200]
    s.finish()
    r["stop"] = e.stop()
    r["disk"] = e.disk()
    save("steady" if a.seconds else "load", e, a.data, r)
    say(e.spec, a.data, f"{t['mb_per_s']:.1f} MB/s {t['spans_per_s']:.0f} spans/s", "found", r.get("found"), "disk", r["disk"].get("live_bytes"), "cpu", (r["during_send"] or {}).get("mean_cpus"))
    if a.drop:
        e.wipe()


# ---------- the questions ----------
def ts(ms):
    return datetime.datetime.fromtimestamp(ms / 1000, datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S.%f")


def day(ms, plus=0):
    return (datetime.datetime.fromtimestamp(ms / 1000, datetime.timezone.utc).date() + datetime.timedelta(days=plus)).isoformat()


COLS = "span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output"


def spur_queries(t, table="traces"):
    n, p = t["needles"], t["params"]
    like = lambda w: f"(input LIKE '%{w}%' OR output LIKE '%{w}%')"
    word = lambda w: f"(input ~ '\\b{w}\\b' OR output ~ '\\b{w}\\b')"
    agg = f"TIMESTAMP '{ts(p['AGG_FROM'])}'"
    last24 = f"start_time >= TIMESTAMP '{ts(t['newest_start'] - 86400000)}'"
    user = f"user_id = '{p['Q5_USER']}' AND is_app_root"
    failed = "type = 'TOOL' AND observation_level = 'ERROR'"
    ran = f"type = 'GENERATION' AND provided_model_name = '{p['Q7_MODEL']}'"
    one = lambda q, d: f"SELECT {COLS} FROM {table} WHERE trace_id = '{q['traceId']}'" + (f" AND start_time >= TIMESTAMP '{day(q['start'])} 00:00:00' AND start_time < TIMESTAMP '{day(max(s['start'] for s in q['spans']), 1)} 00:00:00'" if d else "")
    ids = lambda r: [x["id"] for x in r]
    num = lambda r: r[0]["n"]
    return {
        "trace_by_id": [("with the days of the trace", lambda i: one(t["q4"][i % len(t["q4"])], True), "q4"), ("no time filter", lambda i: one(t["q4"][i % len(t["q4"])], False), "q4")],
        "count_rare_word": [("LIKE", f"SELECT count(*) AS n FROM {table} WHERE {like(n['RARE'])}", (num, t["q1_rare_spans"])), ("whole word by a regular expression", f"SELECT count(*) AS n FROM {table} WHERE {word(n['RARE'])}", (num, t["q1_rare_spans"]))],
        "newest50_common_word": [("LIKE, the last 24 hours", f"SELECT span_id AS id FROM {table} WHERE {like(n['COMMON'])} AND {last24} ORDER BY start_time DESC, span_id LIMIT 50", (ids, t["q2_newest50"])),
                                  ("LIKE, no time filter", f"SELECT span_id AS id FROM {table} WHERE {like(n['COMMON'])} ORDER BY start_time DESC, span_id LIMIT 50", (ids, t["q2_newest50"]))],
        "count_phrase": [("LIKE", f"SELECT count(*) AS n FROM {table} WHERE {like(n['PHRASE'])}", (num, t["q3_phrase_spans"]))],
        "newest50_traces_of_user": [("no time filter", f"SELECT trace_id AS id FROM {table} WHERE {user} ORDER BY start_time DESC, trace_id LIMIT 50", (ids, t["q5_newest50"]))],
        "tokens_per_model": [("the time filter of the question", f"SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM {table} WHERE type = 'GENERATION' AND start_time >= {agg} GROUP BY provided_model_name",
                              (lambda r: {x["m"]: x["n"] for x in r}, t["q6_tokens_by_model"]))],
        "traces_failed_tool_and_model": [
            ("one pass, grouped by trace", f"SELECT trace_id AS id, count(*) OVER () AS n FROM {table} GROUP BY trace_id HAVING max(CASE WHEN {failed} THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN {ran} THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50",
             (lambda r: [r[0]["n"], ids(r)] if r else [0, []], [t["q7_traces"], t["q7_newest50"]])),
            ("two lists of traces", f"SELECT trace_id AS id, count(*) OVER () AS n FROM {table} WHERE is_app_root AND trace_id IN (SELECT trace_id FROM {table} WHERE {failed}) AND trace_id IN (SELECT trace_id FROM {table} WHERE {ran}) ORDER BY start_time DESC, trace_id LIMIT 50",
             (lambda r: [r[0]["n"], ids(r)] if r else [0, []], [t["q7_traces"], t["q7_newest50"]]))],
        "count_common_tool_since": [("LIKE", f"SELECT count(*) AS n FROM {table} WHERE {like(n['COMMON'])} AND type = 'TOOL' AND start_time >= {agg}", (num, t["q8_spans"]))],
    }


def magpie_queries(t):
    n, p = t["needles"], t["params"]
    find = lambda r: [x["traceId"] for x in r["traces"]]
    return {
        "trace_by_id": [("GET /v1/traces/:id", lambda i: ("GET", f"/v1/traces/{t['q4'][i % len(t['q4'])]['traceId']}", None), "q4")],
        "count_rare_word": [("POST /v1/count", ("POST", "/v1/count", {"filter": {"text": {"words": n["RARE"]}}}), (lambda r: r["count"], t["q1_rare_spans"]))],
        "newest50_common_word": [("POST /v1/search", ("POST", "/v1/search", {"filter": {"text": {"words": n["COMMON"]}}, "sort": "newest", "limit": 50}), (lambda r: [x["spanId"] for x in r["spans"]], t["q2_newest50"]))],
        "count_phrase": [("POST /v1/count", ("POST", "/v1/count", {"filter": {"text": {"phrase": n["PHRASE"]}}}), (lambda r: r["count"], t["q3_phrase_spans"]))],
        "newest50_traces_of_user": [("POST /v1/traces/find", ("POST", "/v1/traces/find", {"filter": {"userId": p["Q5_USER"]}, "limit": 50}), (find, t["q5_newest50"]))],
        "tokens_per_model": [("POST /v1/aggregate", ("POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": p["AGG_FROM"]}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}),
                              (lambda r: {x["key"]: x["sums"][0] for x in r["rows"]}, t["q6_tokens_by_model"]))],
        "traces_failed_tool_and_model": [("POST /v1/traces/find", ("POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": True}, {"kind": "model_generation", "model": p["Q7_MODEL"]}], "limit": 50}),
                                          (lambda r: [r["count"], find(r)], [t["q7_traces"], t["q7_newest50"]]))],
        "count_common_tool_since": [("POST /v1/count", ("POST", "/v1/count", {"filter": {"text": {"words": n["COMMON"]}, "kind": "tool_call", "from": p["AGG_FROM"]}}), (lambda r: r["count"], t["q8_spans"]))],
    }


def plain_words(s):
    """The words of a plain text, as `words` of loadgen/src/main.rs."""
    return hashlib.sha256(" ".join(sorted(w.lower() if w.isascii() else w for w in re.findall(r"[A-Za-z0-9]+|[^\x00-\x7f\s]", s))).encode()).hexdigest()[:32]


def trace_is_right(e, want, r, seen):
    """Every span of the trace, every field, both texts. SpurDB keeps a text as it was sent. Magpie's GenAI mapping
    writes a JSON text as plain lines: then the words must be equal (`words_sha` and `data_words_sha` of the loadgen)."""
    sha = lambda s: hashlib.sha256((s or "").encode()).hexdigest()[:32]
    spans = r if e.spur else r["spans"]
    if len(spans) != len(want["spans"]):
        return f"{len(spans)} spans, not {len(want['spans'])}"
    by = {s["spanId"]: s for s in want["spans"]}
    ms = lambda d: round(d.replace(tzinfo=datetime.timezone.utc).timestamp() * 1000)
    kinds = {"agent_run": "AGENT", "model_generation": "GENERATION", "tool_call": "TOOL"}
    for x in spans:
        s = by.pop(x["span_id"] if e.spur else x["spanId"], None)
        if s is None:
            return "a span that is not in the trace, or twice"
        if e.spur:
            got = (ms(x["start_time"]), ms(x["end_time"]), x["type"], x["user_id"], x["provided_model_name"], int((x["usage_input"] or 0) + (x["usage_output"] or 0)), x["observation_level"] == "ERROR",
                   None if x["parent_span_id"].startswith("t-") else x["parent_span_id"])
            exp = (s["start"], s["end"], kinds[s["kind"]], s["userId"], s["model"], s["tokens"], s["failed"], s["parentSpanId"])
        else:
            got = (x["startedAt"], x["endedAt"], x["kind"], x.get("userId"), x.get("model"), (x.get("inputTokens") or 0) + (x.get("outputTokens") or 0), bool(x.get("error")), x.get("parentSpanId"))
            exp = (s["start"], s["end"], s["kind"], s["userId"], s["model"], s["tokens"], s["failed"], s["parentSpanId"])
        if got != exp:
            return "a field differs"
        for f in ("input", "output"):
            if sha(x.get(f)) == s[f]:
                seen["texts_equal"] += 1
            elif not e.spur and plain_words(x.get(f) or "") == s[f + "Words"]:
                seen["texts_equal_by_words"] += 1
            else:
                seen["texts_different"] += 1
                return f"the {f} of a span differs"
    return None


def run_query(c, e, q, i):
    q = q(i) if callable(q) else q
    t0 = time.perf_counter()
    r = c.sql(q) if e.spur else (c.get(q[1]) if q[0] == "GET" else c.post(q[1], q[2]))
    return (time.perf_counter() - t0) * 1000, r


def queries(a):
    e = Engine(a.engine).store(a.data)
    if a.of:  # the store of another load (for example the same store with 8 CPUs)
        e.dir, e.s3, e.key = (lambda x: (x.dir, x.s3, x.key))(Engine(a.of).store(a.data))
    t = json.load(open(f"{W}/pool/{a.data}.truth.json"))
    t["newest_start"] = t["newest_start"] if "newest_start" in t else t["params"]["END"]
    ro = e.storage == "s3" and not e.spur
    Q = spur_queries(t, a.table) if e.spur else magpie_queries(t)
    only = a.only.split(",") if a.only else list(Q)
    out = {"cpus": e.cpus, "store_of": a.of or a.engine, "label": a.label, "read_only_from_the_bucket": ro, "table": a.table if e.spur else None, "queries": {}}

    def fresh(cold=True):
        if e.alive():
            e.stop()
        if cold:
            drop_caches()
            if e.storage == "s3":
                shutil.rmtree(f"{e.dir}/cache", ignore_errors=True)
        return e.start(read_only=ro)

    def check(kind, want, r, i, seen):
        if want == "q4":
            return trace_is_right(e, t["q4"][i % len(t["q4"])], r, seen)
        shape, truth = want
        got = shape(r)
        return None if got == truth else "answer sha " + hashlib.sha256(json.dumps(got).encode()).hexdigest()[:12] + (f" ({got}, truth {truth})" if isinstance(got, int) else "")

    out["start_seconds"] = round(fresh(), 3)
    for name in only:
        for label, q, want in Q[name]:
            runs, cold_ms, bad, seen = [], [], None, {"texts_equal": 0, "texts_equal_by_words": 0, "texts_different": 0}
            try:
                c = Client(e)
                first = None
                begin = now()
                # warm: the same question ran before. A whole trace: each of the 20 traces was read once before.
                # The regular expression is there for its answer (a whole word), and 3 times slower: 5 runs.
                for i in range(-(20 if want == "q4" and a.runs >= 20 else a.warmups), 5 if "regular" in label else a.runs):
                    ms, r = run_query(c, e, q, i)
                    bad = bad or check(name, want, r, i, seen)
                    if i >= 0:
                        runs.append(ms)
                    elif first is None:
                        first = ms
                    if i >= 4 and a.max_s and now() - begin > a.max_s:
                        break
                c.close()
            except Exception as x:
                bad = reason(x)
                if not e.alive():
                    bad += " | the server is gone: " + hashed(e.tail()[-300:])
                    fresh()
            rec = {"how": label, "ok": bad is None, "warm": timing(runs) if runs and bad is None else None}
            if name == "trace_by_id":
                rec.update(seen)
            if bad:
                rec["why"] = bad
            rec["sql" if e.spur else "request"] = (q(0) if callable(q) else q) if e.spur else list(q(0) if callable(q) else q)
            out["queries"].setdefault(name, []).append(rec)
            say(e.spec, a.data, name, label, rec["warm"] if bad is None else "FAIL " + bad)
    if a.cold:
        # Cold: the server starts again and the OS cache (and the read cache of S3 blocks) is empty before EVERY run.
        for name in only:
            recs = out["queries"][name]
            best = min((x for x in recs if x["ok"]), key=lambda x: x["warm"]["median_ms"], default=None)
            if best is None:
                continue
            label, q, want = next(x for x in Q[name] if x[0] == best["how"])
            ms_, bad, seen = [], None, {"texts_equal": 0, "texts_equal_by_words": 0, "texts_different": 0}
            for i in range(a.cold):
                fresh()
                c = Client(e)
                ms, r = run_query(c, e, q, i)
                bad = bad or check(name, want, r, i, seen)
                c.close()
                ms_.append(ms)
            best["cold"] = timing(ms_) if bad is None else {"why": bad}
            say(e.spec, a.data, name, "cold", best["cold"])
    e.stop()
    save("queries" + (f"-{a.label}" if a.label else ""), e, a.data, out)


# ---------- found after how long ----------
def probe_body(tid, sid, ms):
    v = lambda s: {"stringValue": s}
    return json.dumps({"resourceSpans": [{"resource": {"attributes": [{"key": "service.name", "value": v("probe")}]}, "scopeSpans": [{"scope": {"name": "probe"}, "spans": [
        {"traceId": tid, "spanId": sid, "name": "agent run", "kind": 1, "startTimeUnixNano": str(ms * 1000000), "endTimeUnixNano": str(ms * 1000000 + 5000000),
         "attributes": [{"key": "gen_ai.operation.name", "value": v("invoke_agent")}, {"key": "input.value", "value": v("hello probe")}, {"key": "output.value", "value": v("ok")}]}]}]}]})


def visible(a):
    e = Engine(a.engine).store("visible")
    e.wipe()
    e.start()
    p = None
    tmp = f"{W}/tmp/visible-{os.getpid()}.json"
    if a.mbps:
        p = sender(e, a.data, ["--conns", a.conns or default_conns(e, a.data), "--seconds", 3600, "--mbps", a.mbps], tmp, wait=False)
        time.sleep(15)
    w = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
    c = Client(e)
    rnd = random.Random(137)
    ack, found, polls, refused = [], [], [], None
    for i in range(a.n):
        time.sleep(rnd.random() * 1.5)
        tid, sid, ms = f"{rnd.getrandbits(128):032x}", f"{rnd.getrandbits(64):016x}", int(now() * 1000)
        t0 = time.perf_counter()
        while True:
            w.request("POST", "/v1/traces", probe_body(tid, sid, ms), {"content-type": "application/json"})
            r = w.getresponse()
            r.read()
            if r.status == 200:
                break
            time.sleep(0.02)
        t1 = time.perf_counter()
        n = 0
        sql = f"SELECT count(*) AS n FROM traces WHERE trace_id = '{tid}' AND start_time >= TIMESTAMP '{day(ms)} 00:00:00' AND start_time < TIMESTAMP '{day(ms, 1)} 00:00:00'"
        while True:
            n += 1
            if e.spur:
                try:
                    ok = c.sql(sql)[0]["n"] == 1
                except Exception as x:
                    refused = {"probe": i, "why": reason(x), "server_log": hashed(e.tail()[-600:]), "files": e.files()}
                    say(e.spec, "the question was refused", refused)
                    break
            else:
                ok = c.post("/v1/count", {"filter": {"traceId": tid}})["count"] == 1
            if ok:
                break
            if time.perf_counter() - t1 > 120:
                raise RuntimeError("a probe was not found in 120 s")
            time.sleep(0.01)
        if refused:
            break
        t2 = time.perf_counter()
        ack.append((t1 - t0) * 1000)
        found.append((t2 - t1) * 1000)
        polls.append(n)
    sent = None
    if p:
        p.send_signal(signal.SIGINT)
        p.wait(120)
        sent = json.load(open(tmp))
        sent.pop("accepted_bytes_each_second")
    e.stop()
    save("visible" + ("-load" if a.mbps else "-idle"), e, a.data if a.mbps else "none", {"offered_mbps": a.mbps, "until_200_ms": timing(ack), "found_after_the_200_ms": timing(found), "polls": sum(polls), "refused": refused, "load": sent})
    say(e.spec, "found after", timing(found), "ack", timing(ack))
    e.wipe()


# ---------- with how many files the questions on plain Parquet stop ----------
def many_files(a):
    e = Engine(a.engine).store("files")
    e.wipe()
    e.start()
    tmp = f"{W}/tmp/files-{os.getpid()}.json"
    p = sender(e, a.data, ["--conns", a.conns or default_conns(e, a.data), "--seconds", 3600, "--mbps", a.mbps or 25], tmp, wait=False)
    t = json.load(open(f"{W}/pool/{a.data}.truth.json"))
    newest, asked = t.get("newest_start") or t["params"]["END"], []

    def ask(when, c=None, where=""):
        before = e.files()
        try:
            c = c or Client(e)
            ok, why = c.sql("SELECT count(*) AS n FROM traces" + where)[0]["n"] > 0, None
        except Exception as x:
            ok, why = False, e.tail()[-400:]
        finally:
            try:
                c.close()   # SIGTERM waits for every open SQL connection
            except Exception:
                pass
        asked.append({"when": when, "parquet_files_before": before, "parquet_files_after": e.files(), "answered": ok, "why": why})
        say(e.spec, asked[-1])
        return ok

    time.sleep(10)
    t0 = now()
    while now() - t0 < (a.seconds or 240) and ask("load"):
        time.sleep(1)
    p.send_signal(signal.SIGINT)
    p.wait(120)
    sent = json.load(open(tmp))
    sent.pop("accepted_bytes_each_second")
    time.sleep(5)
    ask("5 s after the load, a new connection")
    ask("the same with a filter on one hour", where=f" WHERE start_time >= TIMESTAMP '{ts(newest - 3600000)}'")
    e.stop()
    e.start()
    ask("after a restart of the server")
    e.stop()
    save("many-files", e, a.data, {"asked": asked, "load": sent})
    e.wipe()


# ---------- SIGKILL during a load ----------
def kills(a):
    e = Engine(a.engine).store("kills")
    e.opts.append("rows")
    e.wipe()
    e.start()
    tmp, acks = f"{W}/tmp/kills-{os.getpid()}.json", f"{W}/tmp/kills-{os.getpid()}.acks"
    args = ["--conns", a.conns or default_conns(e, a.data), "--seconds", 36000, "--acks", acks] + (["--mbps", a.mbps] if a.mbps else [])
    p = sender(e, a.data, args, tmp, wait=False)
    rnd = random.Random(137)
    starts = []
    for i in range(a.kills):
        time.sleep(4 + rnd.random() * 6)
        e.kill()
        starts.append(round(e.start(), 3))
    time.sleep(8)
    p.send_signal(signal.SIGINT)
    p.wait(300)
    sent = json.load(open(tmp))
    sent.pop("accepted_bytes_each_second")
    ids = f"{W}/tmp/kills-{os.getpid()}.ids"
    subprocess.run([SPURLOAD, "ids", "--pool", f"{W}/pool/{a.data}", "--acks", acks, "--out", ids], check=True)
    raw = open(ids, "rb").read()
    accepted = {raw[i:i + 24] for i in range(0, len(raw), 24)}
    # The count must hold still: SpurDB takes the files that no snapshot names at its start, and again every 60 s
    # when they are 60 s old (its docs); Magpie applies its log at the start.
    c = Client(e)
    t0, last, still = now(), -1, now()
    seen = []
    while now() - t0 < 600:
        n = count(e, c)
        if n != last:
            last, still = n, now()
            seen.append([round(now() - t0, 1), n])
        if now() - still > (150 if e.spur else 10):
            break
        time.sleep(1)
    found, rows = set(), 0
    if e.spur:
        c.k.execute("SELECT trace_id AS t, span_id AS s, count(*) AS n FROM traces GROUP BY trace_id, span_id")
        for r in c.k.fetch_record_batch():
            for t, s, n in zip(r["t"].to_pylist(), r["s"].to_pylist(), r["n"].to_pylist()):
                found.add(bytes.fromhex(t + s))
                rows += n
        latest = c.sql("SELECT count(*) AS n FROM traces_latest")[0]["n"]
    else:
        h = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
        h.request("POST", "/v1/export", "{}", {"content-type": "application/json"})
        r = h.getresponse()
        for line in r:
            x = json.loads(line)
            found.add(bytes.fromhex(x["traceId"] + x["spanId"]))
            rows += 1
        latest = count(e)   # a new connection: the server has closed `c`, which was idle during the export
    c.close()
    out = {"kills": a.kills, "restart_seconds": starts, "send": sent, "spans_accepted": len(accepted), "spans_found": len(found), "accepted_and_not_found": len(accepted - found),
           "found_and_not_accepted": len(found - accepted), "rows_stored": rows, "rows_more_than_once": rows - len(found), "rows_of_the_table_with_one_row_per_span": latest, "count_over_time_after_the_load": seen}
    e.stop()
    save("kills", e, a.data, out)
    say(e.spec, {k: v for k, v in out.items() if k not in ("send", "count_over_time_after_the_load")})
    for f in (tmp, acks, ids):
        os.remove(f)
    e.wipe()


def sender_alone(a):
    """The sender against a server that reads the body and answers 200, both on the machine: the most it can send."""
    n = subprocess.Popen(["taskset", "-c", a.null_cpus, SPURLOAD, "null", "--addr", f"127.0.0.1:{PORT}", "--threads", "8"])
    atexit.register(n.kill)
    time.sleep(0.5)
    res = {}
    e = type("E", (), {"spec": "null", "spur": False})
    for conns in (32, 256, 1024):
        r = sender(e, a.data, ["--conns", conns, "--seconds", 20, "--warm", 3, "--window", 15], f"{W}/tmp/null.json")
        r.pop("accepted_bytes_each_second")
        res[str(conns)] = r
        say("null server,", conns, "connections:", round(r["mb_per_s"]), "MB/s", round(r["spans_per_s"]), "spans/s")
    n.terminate()
    save("sender-alone", None, a.data, {"null_server_cpus": a.null_cpus, "conns": res})


def acks(a):
    """What is on the disk when the server answers 200: strace of the server around one request of the pool. Only the
    calls that make, sync or rename a file or write to a socket; no data (-s 0), the paths relative to the store."""
    e = Engine(a.engine).store("acks")
    e.wipe()
    e.start()
    body, tr = f"{W}/tmp/one.bin", f"{W}/tmp/acks.strace"
    subprocess.run([SPURLOAD, "cut", "--pool", f"{W}/pool/{a.data}", "--request", "3", "--out", body], check=True)
    h = http.client.HTTPConnection("127.0.0.1", PORT, timeout=60)
    h.request("POST", "/v1/traces", probe_body("ab" * 16, "cd" * 8, int(now() * 1000)), {"content-type": "application/json"})  # the first request makes folders and tables
    h.getresponse().read()
    time.sleep(6)
    st = subprocess.Popen(["strace", "-f", "-y", "-ttt", "-s", "0", "-e", "trace=fsync,fdatasync,sync_file_range,rename,renameat,renameat2,openat,sendto,sendmsg,write,writev,pwrite64", "-p", str(e.pid()), "-o", tr], stderr=subprocess.DEVNULL)
    time.sleep(2)
    t0 = now()
    h.request("POST", "/v1/traces", open(body, "rb").read(), {"content-type": "application/x-protobuf"})
    r = h.getresponse()
    r.read()
    t1 = now()
    time.sleep(6)
    st.send_signal(signal.SIGINT)
    st.wait(30)
    rows = []
    for l in open(tr, errors="replace"):
        m = re.match(r"(\d+) +(\d+\.\d+) (.*)", l)
        if not m or not t0 - 0.01 <= float(m[2]) <= t1 + 5:
            continue
        x = m[3]
        sock = "TCP:[127.0.0.1:%d->" % PORT in x or "TCP:[[::ffff:127.0.0.1]:%d->" % PORT in x
        if not sock and e.dir not in x:
            continue
        if x.startswith("openat") and "O_CREAT" not in x:
            continue
        x = re.sub(r"[0-9a-f]{8}-[0-9a-f-]{27}|[0-9a-f]{16,}|(?<=->127.0.0.1:)\d+", "*", x.replace(e.dir, "<store>") if not sock else x)
        rows.append([round((float(m[2]) - t0) * 1000, 2), x[:260]])
    k = []   # many writes to one file in a row are one line
    for ms, x in rows:
        key = re.sub(r"\(\d+|= \d+.*|\d+", "", x)
        if k and k[-1]["key"] == key:
            k[-1]["times"] += 1
        else:
            k.append({"ms": ms, "call": x, "times": 1, "key": key})
    for x in k:
        x.pop("key")
    e.stop()
    save("acks", e, a.data, {"status": r.status, "answer_after_ms_with_strace": round((t1 - t0) * 1000, 2), "calls": k[:400]})
    say(e.spec, r.status, len(k), "calls")
    e.wipe()


def disk_again(a):
    e = Engine(a.engine).store(a.data)
    r = e.disk()
    save("disk" + (f"-{a.label}" if a.label else ""), e, a.data, {"disk": r})
    say(e.spec, a.data, a.label, r)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("cmd")
    p.add_argument("engine", nargs="?")
    p.add_argument("data", nargs="?", default="long")
    p.add_argument("--conns", type=int)
    p.add_argument("--seconds", type=float)
    p.add_argument("--window", type=int, default=300)
    p.add_argument("--mbps", type=float)
    p.add_argument("--runs", type=int, default=20)
    p.add_argument("--warmups", type=int, default=2)
    p.add_argument("--cold", type=int, default=0)
    p.add_argument("--max-s", type=float, default=0)
    p.add_argument("--only")
    p.add_argument("--of")
    p.add_argument("--label", default="")
    p.add_argument("--table", default="traces")
    p.add_argument("--n", type=int, default=20)
    p.add_argument("--kills", type=int, default=10)
    p.add_argument("--drop", type=int, default=0)
    p.add_argument("--null-cpus", default="0-7")
    a = p.parse_args()
    os.makedirs(f"{W}/tmp", exist_ok=True)
    os.makedirs(f"{W}/home", exist_ok=True)
    os.makedirs(f"{OUT}/log", exist_ok=True)
    {"load": load, "queries": queries, "visible": visible, "kills": kills, "acks": acks, "disk": disk_again, "many-files": many_files, "sender-alone": sender_alone}[a.cmd](a)


main()
