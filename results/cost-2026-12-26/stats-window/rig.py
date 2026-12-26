"""MinIO + counting proxy (per method+kind: count, response body bytes) + magpie servers. Local only."""
import subprocess,os,time,json,threading,socket,http.client,http.server,socketserver,urllib.request,shutil,collections,random,re,signal
BIN='ms-old'; MINIO=shutil.which('minio')
ENV={'PATH':os.environ['PATH'],'HOME':os.getcwd(),'AWS_ACCESS_KEY_ID':'magpie-test-user','AWS_SECRET_ACCESS_KEY':'magpie-test-not-a-secret','AWS_REGION':'us-east-1','MINIO_ROOT_USER':'magpie-test-user','MINIO_ROOT_PASSWORD':'magpie-test-not-a-secret','NO_PROXY':'*'}
def port():
    s=socket.socket(); s.bind(('127.0.0.1',0)); p=s.getsockname()[1]; s.close(); return p
class Rig:
    def __init__(s,name):
        s.root=os.path.abspath('work-'+name); shutil.rmtree(s.root,ignore_errors=True); os.makedirs(s.root+'/minio/bkt'); s.procs=[]
        s.mp=port(); s.procs.append(subprocess.Popen([MINIO,'server',s.root+'/minio','--address',f'127.0.0.1:{s.mp}'],env=ENV,stdout=open(s.root+'/minio.log','w'),stderr=subprocess.STDOUT))
        for _ in range(100):
            try: urllib.request.build_opener(urllib.request.ProxyHandler({})).open(f'http://127.0.0.1:{s.mp}/minio/health/ready'); break
            except Exception: time.sleep(.1)
        time.sleep(1)
    def proxy(s):
        """returns (port, stats dict, ctl). ctl['deny']=status -> refuse; ctl['delay']=s"""
        st=collections.defaultdict(lambda:[0,0]); ctl={'deny':None,'delay':0,'slow':0,'rnd':random.Random(1),'log':[]}; up=s.mp
        def kind(m,p):
            k='LIST' if 'list-type' in p else m
            q=re.search(r'(manifest|seg|probe)',p); return k+' '+(q.group(1) if q else '?')
        class H(http.server.BaseHTTPRequestHandler):
            protocol_version='HTTP/1.1'
            def log_message(*a): pass
            def go(h):
                n=int(h.headers.get('Content-Length') or 0); body=h.rfile.read(n) if n else None
                k=kind(h.command,h.path)
                time.sleep(ctl['delay']+(ctl['slow'] if ctl.get('slow') and h.command=='GET' and ctl['rnd'].random()<.05 else 0))
                if ctl['deny']:
                    code,b=ctl['deny'],b'<Error><Code>AccessDenied</Code></Error>' if ctl['deny']==403 else b'<Error><Code>SlowDown</Code></Error>'; hs=[]
                else:
                    c=http.client.HTTPConnection('127.0.0.1',up); c.putrequest(h.command,h.path,skip_host=True,skip_accept_encoding=True)
                    for a,v in h.headers.items(): c.putheader(a,v)
                    c.endheaders(body); r=c.getresponse(); b=r.read(); code=r.status; hs=[(a,v) for a,v in r.getheaders() if a.lower() not in('content-length','connection','transfer-encoding')]; c.close()
                x=st[k]; x[0]+=1; x[1]+=len(b); ctl['log'].append((time.time(),k,code,len(b),h.path+' '+(h.headers.get('Range') or '')))
                h.send_response_only(code)
                for a,v in hs: h.send_header(a,v)
                h.send_header('Content-Length',str(len(b))); h.end_headers(); h.wfile.write(b)
            do_GET=do_PUT=do_POST=do_DELETE=do_HEAD=go
        class T(socketserver.ThreadingMixIn,http.server.HTTPServer): daemon_threads=True
        p=port(); t=T(('127.0.0.1',p),H); threading.Thread(target=t.serve_forever,daemon=True).start(); ctl['srv']=t; return p,st,ctl
    def server(s,name,args,via=None,prefix='p',bin=BIN):
        hp=port(); log=f'{s.root}/{name}.log'
        p=subprocess.Popen([bin,'--http-addr',f'127.0.0.1:{hp}','--grpc-addr',f'127.0.0.1:{port()}','--s3',f's3://bkt/{prefix}','--s3-endpoint',f'http://127.0.0.1:{via or s.mp}']+args,env=ENV,stdout=open(log,'w'),stderr=subprocess.STDOUT)
        s.procs.append(p)
        for _ in range(300):
            try: s.get(hp,'/v1/storage'); return hp,log,p
            except Exception:
                if p.poll() is not None: raise SystemExit(open(log).read())
                time.sleep(.1)
        raise SystemExit('no start '+open(log).read())
    def get(s,p,path):
        c=http.client.HTTPConnection('127.0.0.1',p,timeout=20); c.request('GET',path); r=c.getresponse(); return json.loads(r.read())
    def write(s,p,spans=5):
        t=time.time_ns(); h=lambda n:''.join(random.choice('0123456789abcdef') for _ in range(n)); tid=h(32); root=h(16)
        W=['refund','policy','order','agent','tool','search','answer','model','token','price']
        sp=[{'traceId':tid,'spanId':root if i==0 else h(16),**({} if i==0 else {'parentSpanId':root}),'name':'chat','kind':1,'startTimeUnixNano':str(t+i),'endTimeUnixNano':str(t+i+10**6),'attributes':[{'key':'gen_ai.operation.name','value':{'stringValue':'chat'}},{'key':'gen_ai.prompt','value':{'stringValue':' '.join(random.choices(W,k=200))+' '+h(8)}}]} for i in range(spans)]
        c=http.client.HTTPConnection('127.0.0.1',p,timeout=20); c.request('POST','/v1/traces',json.dumps({'resourceSpans':[{'resource':{'attributes':[]},'scopeSpans':[{'scope':{'name':'x'},'spans':sp}]}]}),{'Content-Type':'application/json'}); r=c.getresponse(); b=r.read()
        assert r.status==200,(r.status,b)
    def end(s):
        for p in reversed(s.procs):
            if p.poll() is None: p.send_signal(signal.SIGTERM)
        for p in reversed(s.procs):
            try: p.wait(15)
            except Exception: p.kill()
        for d in os.listdir(s.root):
            if not d.endswith('.log'): shutil.rmtree(s.root+'/'+d,ignore_errors=True)
def snap(st): return {k:tuple(v) for k,v in sorted(st.items())}
def delta(a,b): return {k:(b[k][0]-a.get(k,(0,0))[0],b[k][1]-a.get(k,(0,0))[1]) for k in b if b[k]!=a.get(k)}
