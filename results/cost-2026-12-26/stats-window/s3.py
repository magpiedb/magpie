"""s3.py <store> <old server> <new server>: what a reader with an EMPTY cache fetches from a bucket (MinIO on this machine,
behind a counting proxy of rig.py that waits 30 ms per request) for one POST /v1/traces/stats. Needs `minio` in PATH."""
import sys; from rig import *; import pathlib
store,*bins=[os.path.abspath(a) for a in sys.argv[1:]]
R=Rig('s3'); shutil.copytree(store,R.root+'/w',ignore=shutil.ignore_patterns('*.lock'))
R.server('w',['--dir',R.root+'/w','--s3-upload-interval','1s'],bin=bins[0]); prev=-1
for _ in range(90):
    n=sum(f.stat().st_size for f in pathlib.Path(R.root+'/minio').rglob('*') if f.is_file()); time.sleep(1.5)
    if n==prev and n>5e8: break
    prev=n
print(os.path.basename(store),'bucket MB',round(n/1e6),flush=True)
def call(p,b):
    c=http.client.HTTPConnection('127.0.0.1',p,timeout=200); c.request('POST','/v1/traces/stats',json.dumps({'query':{'filter':b},'bars':49}),{'content-type':'application/json'}); r=c.getresponse(); d=r.read(); assert r.status==200,d[:200]; return json.loads(d)
now=1798284000000; H=3600_000; A=lambda **t:{'anySpan':[t]}
C={'word':A(text={'words':'refund'}),'no such word':A(text={'words':'zzqqx'}),'user of a span':A(userId='u7'),'model':A(model='gpt-4o'),'score':{'anyScore':[{'name':'quality','max':.2}]},'no condition':{}}
for rn,r in (('any time',{}),('24 h',{'from':now-24*H,'to':now+H})):
  for n,c in C.items():
    ans=[]
    for name,b in zip(('old','new'),bins):
        rp,rs,rc=R.proxy(); rh,rl,p=R.server('r',['--read-only','--cache-dir',f'{R.root}/c{time.time_ns()}','--s3-refresh','60s'],via=rp,bin=b); time.sleep(.8)
        rc['delay']=.03; k=len(rc['log']); t=time.time(); a=call(rh,{**c,**r}); dt=(time.time()-t)*1e3; L=rc['log'][k:]
        ans.append(a); print(f'{n+", "+rn:26} {name}  requests {len(L):4}  bytes {sum(x[3] for x in L):12,}  {dt:6.0f} ms',flush=True); p.kill(); p.wait()
    assert ans[0]==ans[1], 'the answers differ'
R.end()
