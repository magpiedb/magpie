"""variants with CPU: name=VAR:x,.. ; SETS ROUNDS LANES LANE0 (8 CPUs each)"""
import json,os,sys,tempfile,threading,queue,subprocess as sp
from pathlib import Path
D=Path(os.environ["DATA"]); OUT=os.environ["ROWS"]; V="zstd9-b1048576"; B=os.environ["BIN"]
Path("/tmp/pwm").mkdir(exist_ok=True); lock=threading.Lock(); q=queue.Queue()
for r in range(int(os.getenv("ROUNDS","1"))):
    for s in os.environ["SETS"].split():
        for v in sys.argv[1:]:
            name,_,e=v.partition("="); q.put((s,name,dict(x.split(":",1) for x in e.split(",") if x)))
def run(cpus,env,*c):
    with tempfile.TemporaryFile("w+") as o:
        p=sp.Popen(["taskset","-c",cpus,*map(str,c)],env={**os.environ,**env},stdout=o,stderr=sp.DEVNULL); _,st,ru=os.wait4(p.pid,0); p.returncode=os.waitstatus_to_exitcode(st)
        if p.returncode: raise RuntimeError(c[1])
        o.seek(0); return o.read(),ru.ru_utime+ru.ru_stime
def lane(k):
    while True:
        try: s,name,env=q.get_nowait()
        except queue.Empty: return
        env={"MAGPIE_BENCH_PIECES":"1",**env}
        try:
            with tempfile.TemporaryDirectory(dir="/tmp/pwm") as w:
                d=Path(w)/"store"; cpus=f"{8*k}-{8*k+7}"
                _,cpu=run(cpus,env,B,"ingest",D/s,d,V); i=json.loads(d.with_suffix(".ingest.json").read_text())
                m=json.loads(run(cpus,env,B,"merge",d,V)[0]); pc=i["writer_counts"].get("pieces",{})
                row=dict(set=s,side=name,L=m["published_file_bytes"],cpu=round(cpu,2),rss=i["peak_rss_bytes"],seg=[i["segments"],m["segments_after"]],cut=next((v for k,v in pc.items() if k.startswith("texts cut")),0),ptr=pc.get("texts with a pointer",0))
            with lock: open(OUT,"a").write(json.dumps(row)+"\n")
        except Exception as e: print("FAILED",s,name,repr(e),flush=True)
L0=int(os.getenv("LANE0","0"))
ts=[threading.Thread(target=lane,args=(k+L0,)) for k in range(int(os.getenv("LANES","4")))]
[t.start() for t in ts];[t.join() for t in ts]
R={}
for l in open(OUT):
    r=json.loads(l); R.setdefault(r["set"],{}).setdefault(r["side"],[]).append(r)
med=lambda v: sorted(v)[len(v)//2]
for s,by in R.items():
    o=by["off"]
    for n,v in by.items(): print(f"{s:28}{n:10} L/off {med([x['L'] for x in v])/med([x['L'] for x in o]):.4f} cpu/off {med([x['cpu'] for x in v])/med([x['cpu'] for x in o]):.3f} cpu {med([x['cpu'] for x in v]):7.2f} rss/off {med([x['rss'] for x in v])/med([x['rss'] for x in o]):.2f} cut {v[0]['cut']} ptr {v[0]['ptr']} seg {v[0]['seg']} n={len(v)}")
