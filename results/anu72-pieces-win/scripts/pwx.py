"""Variants of one binary: name=VAR:x,VAR:y per argument; SETS. Bytes, pieces; no times."""
import json,os,sys,tempfile,threading,queue,subprocess as sp
from pathlib import Path
D=Path(os.environ["DATA"]); OUT=os.getenv("ROWS","/tmp/pwx.jsonl"); V="zstd9-b1048576"; B=os.getenv("BIN","/tmp/bin/X")
Path("/tmp/pwm").mkdir(exist_ok=True)
lock=threading.Lock(); q=queue.Queue()
for s in os.getenv("SETS","small real-wildchat real-swe-smith real-lmcache-new").split():
    for v in sys.argv[1:]:
        name,_,e=v.partition("="); q.put((s,name,dict(x.split(":",1) for x in e.split(",") if x)))
def run(cpus,env,*c):
    p=sp.run(["taskset","-c",cpus,*map(str,c)],env={**os.environ,**env},capture_output=True,text=True)
    if p.returncode: raise RuntimeError(p.stderr[-1500:])
    return p.stdout
def lane(k):
    while True:
        try: s,name,env=q.get_nowait()
        except queue.Empty: return
        env={"MAGPIE_BENCH_PIECES":"1",**env}
        try:
            with tempfile.TemporaryDirectory(dir="/tmp/pwm") as w:
                d=Path(w)/"store"; cpus=f"{4*k}-{4*k+3}"
                run(cpus,env,B,"ingest",D/s,d,V); i=json.loads(d.with_suffix(".ingest.json").read_text())
                m=json.loads(run(cpus,env,B,"merge",d,V))
                by={}
                for p in d.rglob("*"):
                    if p.is_file() and p.suffix in(".idx",".term",".pos",".fast",".store"): by[p.suffix]=by.get(p.suffix,0)+p.stat().st_size
                pc={a.split(" (")[0][:24]:b for a,b in i["writer_counts"].get("pieces",{}).items()}
                row=dict(set=s,side=name,env=env,L=m["published_file_bytes"],files=by,seg=[i["segments"],m["segments_after"]],counts=pc)
            with lock:
                open(OUT,"a").write(json.dumps(row)+"\n")
                if not os.getenv("QUIET"): print(f"{s:20} {name:22} L {row['L']:>13,} seg {row['seg']}  "+" ".join(f"{a} {b/1e6:.1f}" for a,b in sorted(by.items()))+"  "+" ".join(f"{a}={b}" for a,b in list(pc.items())[:6]),flush=True)
        except Exception as e:
            print("FAILED",s,name,e,flush=True)
ts=[threading.Thread(target=lane,args=(k,)) for k in range(int(os.getenv("LANES","8")))]
[t.start() for t in ts];[t.join() for t in ts]
