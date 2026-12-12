import subprocess,sys,tempfile,os,json,time,threading,urllib.request,re,signal,random
b=sys.argv[1];secs=float(sys.argv[2]);size=int(sys.argv[3]);dur=sys.argv[4]
d=tempfile.mkdtemp(prefix="apart-");s=d+"/s"
p=subprocess.Popen([b,"--dir",s,"--durability",dur,"--no-ui","--http-addr","127.0.0.1:0","--grpc-addr","127.0.0.1:0"],stderr=subprocess.PIPE,stdout=subprocess.DEVNULL)
for l in p.stderr:
    m=re.search(rb"query API on http://127.0.0.1:(\d+)",l)
    if m: port=int(m[1]);break
threading.Thread(target=lambda:p.stderr.read(),daemon=True).start()
stop=False;sent=[0];words=[''.join(random.choice('abcdefghij') for _ in range(7)) for _ in range(20000)]
def write():
    while not stop:
        n=sent[0];sent[0]+=1;now=time.time_ns()
        body=json.dumps({"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":os.urandom(16).hex(),"spanId":os.urandom(8).hex(),"name":"chat","startTimeUnixNano":str(now),"endTimeUnixNano":str(now+10**6),"attributes":[{"key":"gen_ai.prompt","value":{"stringValue":' '.join(random.choices(words,k=size))}}]}]}]}]}).encode()
        r=urllib.request.Request(f"http://127.0.0.1:{port}/v1/traces",body,{"content-type":"application/json"})
        try: urllib.request.urlopen(r,timeout=60).read()
        except Exception as e:
            if not stop: print(e)
ts=[threading.Thread(target=write) for _ in range(4)];[t.start() for t in ts]
def live():
    r=json.load(open(s+"/store.json")) if os.path.exists(s+"/store.json") else {}
    return s
def seq(f):
    try: return json.loads(open(f).read()).get("payload")
    except Exception: return None
def num(x):
    m=re.search(r'"?(?:seq|wal_seq|walSeq)"?\D*(\d+)',x or '') or re.search(r'(\d+)',x or ''); return m and m[1]
t0=time.time();state=None;since=t0;hist={True:[],False:[]}
backups=[]
def back():
    i=0
    while time.time()-t0<secs-2:
        c=f"{d}/copy-{i}";i+=1;b0=time.time()
        r=subprocess.run([b,"backup","--dir",s,"--to",c,"--min-free-mb","0"],capture_output=True,text=True)
        backups.append((r.returncode,time.time()-b0,len(r.stderr.splitlines()),r.stderr.strip().splitlines()[-1][-160:] if r.returncode else ""))
        subprocess.run(["rm","-rf",c]);time.sleep(1)
bt=threading.Thread(target=back);bt.start()
while time.time()-t0<secs:
    a=num(seq(s+"/meta.json"));c=num(seq(s+"/traces/meta.json"))
    if a and c:
        st=a==c
        if st!=state:
            if state is not None: hist[state].append(time.time()-since)
            state=st;since=time.time()
    time.sleep(.001)
bt.join();stop=True;[t.join() for t in ts];p.send_signal(signal.SIGTERM);p.wait()
for k,n in ((True,"same commit"),(False,"apart")):
    h=sorted(hist[k]);print(f"{n}: {len(h)} times, median {h[len(h)//2]*1000:.0f} ms, max {h[-1]*1000:.0f} ms, total {sum(h):.1f} s" if h else f"{n}: none")
ok=sorted(x[1] for x in backups if x[0]==0)
print(f"backups: {len(backups)}, refused {sum(1 for x in backups if x[0])}, seconds of a whole one: median {ok[len(ok)//2]:.1f}, max {ok[-1]:.1f}" if ok else f"backups: {len(backups)}, all refused")
for x in backups:
    if x[0]: print("  refused after %.1f s: %s"%(x[1],x[3]))
print("writes",sent[0]);subprocess.run(["rm","-r",d])
