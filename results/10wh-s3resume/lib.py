import json,subprocess,time,urllib.request,os,re,sys,signal
W=os.path.dirname(os.path.abspath(__file__)); BIN=None
ENV=dict(os.environ,AWS_ACCESS_KEY_ID='a',AWS_SECRET_ACCESS_KEY='b',AWS_REGION='us-east-1',AWS_ALLOW_HTTP='true',NO_PROXY='*',no_proxy='*')
for k in ('HTTP_PROXY','HTTPS_PROXY','http_proxy','https_proxy'): ENV.pop(k,None)
op=urllib.request.build_opener(urllib.request.ProxyHandler({}))
class Stub:
    def __init__(s):
        pf=W+'/stub.port.%d'%os.getpid()
        s.p=subprocess.Popen([W+'/s3stub',pf])
        while not os.path.exists(pf) or not open(pf).read(): time.sleep(.02)
        s.port=int(open(pf).read()); os.remove(pf); s.url='http://127.0.0.1:%d'%s.port
    def ctl(s,**k):
        b=op.open(s.url+'/_ctl?'+'&'.join(f'{a}={v}' for a,v in k.items())).read()
        return json.loads(b) if 'log' in k else None
    def take(s):
        r=s.ctl(log=1,reset=1) or []
        return [x for x in r]
class Srv:
    def __init__(s,args,name='srv',pre=(),wait=True,env={}):
        s.log=W+'/logs/'+name+'.log'; f=open(s.log,'w')
        s.p=subprocess.Popen([*pre,BIN,*args,'--http-addr','127.0.0.1:0','--grpc-addr','127.0.0.1:0'],stdout=f,stderr=f,env={**ENV,**env},cwd=W)
        t=time.time()
        while wait:
            m=re.search(r'(?:http|HTTP)[^\n]*?127\.0\.0\.1:(\d+)',open(s.log).read())
            if m and m.group(1)!='0':
                s.port=int(m.group(1))
                try:
                    op.open(f'http://127.0.0.1:{s.port}/healthz',timeout=120).read(); break
                except Exception as e: pass
            if s.p.poll() is not None: raise Exception(open(s.log).read())
            if time.time()-t>300: raise Exception('no start '+open(s.log).read())
            time.sleep(.02)
        s.start_s=time.time()-t
    def q(s,path,body=None,raw=False):
        d=None if body is None else (body if isinstance(body,bytes) else json.dumps(body).encode())
        r=urllib.request.Request(f'http://127.0.0.1:{s.port}{path}',data=d,headers={'content-type':'application/json'})
        try: b=op.open(r,timeout=600).read()
        except urllib.error.HTTPError as e: return {'HTTPERR':e.code,'b':e.read()[:300].decode()}
        return b if raw else json.loads(b)
    def cpu(s):
        a=open(f'/proc/{s.p.pid}/stat').read().rsplit(')',1)[1].split(); return (int(a[11])+int(a[12]))/100
    def mem(s):
        t=open(f'/proc/{s.p.pid}/status').read()
        g=lambda k:int(re.search(k+r':\s+(\d+)',t).group(1))//1024
        return dict(rss=g('VmRSS'),hwm=g('VmHWM'),anon=g('RssAnon'))
    def io(s):
        return {l.split(':')[0]:int(l.split(':')[1]) for l in open(f'/proc/{s.p.pid}/io')}
    def reset_hwm(s): open(f'/proc/{s.p.pid}/clear_refs','w').write('5')
    def stop(s):
        s.p.send_signal(signal.SIGTERM); s.p.wait()
def chain(r):
    """longest chain of requests that start after the end of the one before"""
    n=0;end=-1
    for x in sorted(r,key=lambda x:x['T1']):
        if x['T0']>=end-1e-4: n+=1; end=x['T1']
    return n
def show(r):
    c={}
    for x in r:
        k=x['M']+' '+('LIST' if 'list-type' in x['K'] else 'manifest' if 'manifest/' in x['K'] else 'seg' if 'seg/' in x['K'] else x['K'][:20])
        c[k]=c.get(k,0)+1
    keys={}
    for x in r: keys[(x['M'],x['K'],x['R'])]=keys.get((x['M'],x['K'],x['R']),0)+1
