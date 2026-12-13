import os,sys,subprocess as sp,json,shutil,re
S,D,W=sys.argv[1:4]
for s in ("real-lmcache","small"):
    for p in (False,True):
        for mb in (None,1024):
            d=W+"/s"; shutil.rmtree(d,ignore_errors=True)
            c=["/usr/bin/time","-l","nice","-n","15",S,"import","--dir",d,"--format","magpie"]+(["--pieces"] if p else [])+(["--memory-mb",str(mb)] if mb else [])+[f"{D}/{s}/spans.ndjson"]
            q=sp.run(c,capture_output=True,text=True)
            if q.returncode: print(s,p,mb,"FAILED",q.stderr[-600:]); sys.exit(1)
            j=json.loads(q.stdout); m=int(re.search(r"(\d+)\s+peak memory footprint",q.stderr)[1])
            size=sum(os.path.getsize(os.path.join(r,f)) for r,_,fs in os.walk(d) for f in fs)
            print(json.dumps(dict(set=s,pieces=p,memory_mb=mb or "default",spans=j["spans"],in_store=j["spansInStore"],peak_footprint_mib=m>>20,bytes=size)),flush=True)
shutil.rmtree(W+"/s",ignore_errors=True)
