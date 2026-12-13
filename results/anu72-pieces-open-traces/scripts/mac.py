"""One load, its merges and the digest of its export, per side and data set, one after the other (a shared Mac): bytes,
counts, CPU seconds and instructions (`/usr/bin/time -l`), no times.
DATA=<folder of the sets> OUT=<file> SIDES="<label>=<magpie-bench>=<0 or 1> ..." [MODE=live] [DIGEST=0] [ENV="K=V ..."] python3 mac.py <set> ...
VARIANT=zstd9-b1048576-one: both indexes are merged into one segment at the end, so no old version is in the sizes.
MODE=live: many open traces with small commits (ENV="MAGPIE_BENCH_WINDOW=<traces> MAGPIE_BENCH_COMMIT_EVERY=<upserts>")."""
import json, os, re, subprocess as sp, sys, tempfile, time
from pathlib import Path
D, V = Path(os.environ["DATA"]), os.getenv("VARIANT", "zstd9-b1048576")
WORK = Path(os.getenv("WORK", tempfile.gettempdir())) / "open-traces"
WORK.mkdir(parents=True, exist_ok=True)
oracle = WORK / "oracle.json"
oracle.write_text(json.dumps({"results": [{"key": "export", "answer": {"lines": 0, "multiset": "x"}}]}))
more = dict(x.split("=", 1) for x in os.getenv("ENV", "").split())

def run(env, *cmd, ok=(0,)):
    while os.getloadavg()[0] > float(os.getenv("LOADMAX", "20")):
        time.sleep(10)
    p = sp.run(["nice", "-n", "15", "/usr/bin/time", "-l", *map(str, cmd)], capture_output=True, text=True, env={**os.environ, **more, **env})
    if p.returncode not in ok:
        raise RuntimeError(f"{cmd[:2]} {p.returncode} {p.stderr[-2000:]}")
    n = lambda what: int(re.search(rf"(\d+)\s+{what}", p.stderr)[1])
    cpu = re.search(r"([\d.]+) user\s+([\d.]+) sys", p.stderr)
    return p.stdout, dict(cpu=round(float(cpu[1]) + float(cpu[2]), 1), ginstr=round(n("instructions retired") / 1e9, 1), footprint=n("peak memory footprint"))

def files(d):
    """The bytes of the files that `meta.json` names, of the spans and of `traces/`; documents and deleted ones."""
    out = {}
    for name, f in (("spans", d), ("traces", d / "traces")):
        if not (f / "meta.json").exists():
            f = next(p.parent for p in d.rglob("meta.json") if (p.parent.name == "traces") == (name == "traces"))
        segs = json.loads((f / "meta.json").read_text())["segments"]
        ids = {s["segment_id"].replace("-", "") for s in segs}
        dead = sum((s.get("deletes") or {}).get("num_deleted_docs", 0) for s in segs)
        out[name] = dict(bytes=sum(p.stat().st_size for p in f.iterdir() if p.name[:32] in ids), segments=len(segs), docs=sum(s["max_doc"] for s in segs), dead=dead)
    return out

for name in sys.argv[1:]:
    for side in os.environ["SIDES"].split():
        label, binary, on = side.split("=")
        with tempfile.TemporaryDirectory(dir=WORK) as w:
            d, env = Path(w) / "store", {"MAGPIE_BENCH_PIECES": on}
            _, use = run(env, binary, os.getenv("MODE", "ingest"), D / name, d, V)
            s = json.loads(d.with_suffix(".ingest.json").read_text())
            before = files(d)
            m, mu = run(env, binary, "merge", d, V)
            m = json.loads(m)
            after, g = files(d), {}
            if os.getenv("DIGEST", "1") == "1":
                out = Path(w) / "digest.json"
                run(env, binary, "g6-digest", d, V, out, "--oracle", oracle, ok=(1,))
                g = json.loads(out.read_text())["results"][0]["answer"]
            pc = {k.split(" (")[0][:40]: v for k, v in s["writer_counts"].get("pieces", {}).items() if v}
            row = dict(set=name, side=label, on=on, spans=s["spans"], L=m["published_file_bytes"], loaded=before, merged=after, groups=s.get("bulk_load") or s.get("segment_files"), env=more, **use,
                       merge_ginstr=mu["ginstr"], digest=g.get("multiset"), lines=g.get("lines"), counts=pc, budget=s["budget"])
            with open(os.environ["OUT"], "a") as f:
                f.write(json.dumps(row) + "\n")
            t = after["traces"]
            print(name, label, "L", row["L"], "cpu", use["cpu"], "Ginstr", use["ginstr"], "merge", mu["ginstr"], "MB", use["footprint"] >> 20, "traces", t["bytes"], t["docs"], t["dead"], t["segments"], (row["digest"] or "")[:8], flush=True)
