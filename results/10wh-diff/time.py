import sys,subprocess,re,time,json,http.client,signal,shutil,tempfile
old,new,W=sys.argv[1:]
class Srv:
    def __init__(s,bin,d):
        s.t=tempfile.mkdtemp(prefix='magpie-time-diff-'); shutil.copytree(d,s.t+'/st'); s.log=open(s.t+'/log','w+')
        s.p=subprocess.Popen([bin,'--dir',s.t+'/st','--http-addr','127.0.0.1:0','--grpc-addr','127.0.0.1:0','--no-mcp','--no-ui'],stdout=s.log,stderr=s.log)
        while not (m:=re.findall(r'http://127\.0\.0\.1:(\d+)',open(s.t+'/log').read())): time.sleep(.05); assert s.p.poll() is None,open(s.t+'/log').read()
        s.c=http.client.HTTPConnection('127.0.0.1',int(m[-1]),timeout=300)
    def ask(s,q):
        t=time.perf_counter(); s.c.request('POST','/v1/traces/diff',json.dumps(q),{'content-type':'application/json'}); r=s.c.getresponse(); b=r.read(); assert r.status==200,b[:200]
        return (time.perf_counter()-t)*1e3,b
    def stop(s): s.p.send_signal(signal.SIGTERM); s.p.wait(); shutil.rmtree(s.t)
bad=0
print(f"{'old ms':>9} {'new ms':>9} {'ratio':>6}  answers  case (median of 3 warm calls each, in turns)")
for d,a,b,sizes in(('st-big','big10000','big1000',(20,500,2000)),('st-long','a','b',(500,2000)),('st-live','ca978112ca1bbdcafac231b39a23dc4d','3e23e8160039594a33894f6564e1b134',(500,))):
    s=[Srv(x,f'{W}/{d}') for x in(old,new)]
    for n in sizes:
        q={'a':a,'b':b,'maxSteps':n}; w=[[],[]]; got=[x.ask(q)[1] for x in s]
        for _ in range(3):
            for i in 0,1: w[i].append(s[i].ask(q)[0])
        o,k=(sorted(x)[1] for x in w); same=got[0]==got[1]; bad|=not same
        print(f"{o:9.1f} {k:9.1f} {o/k:6.1f}  {'same' if same else 'DIFFER'}     {d} maxSteps {n}",flush=True)
    for x in s: x.stop()
sys.exit(bad)
