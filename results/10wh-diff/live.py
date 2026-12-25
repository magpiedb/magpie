# live.py <server> <new store>: 300 steps a run over OTLP/JSON, 24 other traces of 8 spans between two steps, in arrival order
import sys,json,random,http.client,subprocess,re,time,signal,hashlib
r=random.Random(5); V=['w%x'%i for i in range(20000)]; T=1793000000000
text=lambda n:' '.join(r.choice(V) for _ in range(n))
h=lambda s,n:hashlib.sha256(s.encode()).hexdigest()[:n]
def sp(t,i,at,n):
    a=[{'key':k,'value':{'stringValue':v}} for k,v in(('input.value',text(n)),('output.value',text(n//2)),('openinference.span.kind','TOOL'))]
    d=dict(traceId=h(t,32),spanId=h(f'{t}{i}',16),name=f'step {i%7}',startTimeUnixNano=str(at*10**6),endTimeUnixNano=str((at+5)*10**6),attributes=a)
    if i: d['parentSpanId']=h(f'{t}0',16)
    return d
p=subprocess.Popen([sys.argv[1],'--dir',sys.argv[2],'--http-addr','127.0.0.1:0','--grpc-addr','127.0.0.1:0','--durability','none'],stdout=open(sys.argv[2]+'.log','w'),stderr=subprocess.STDOUT)
while not (m:=re.findall(r'http://127\.0\.0\.1:(\d+)',open(sys.argv[2]+'.log').read())): time.sleep(.1)
c=http.client.HTTPConnection('127.0.0.1',int(m[-1]),timeout=300)
for i in range(300):
    v=[sp(t,i,T+i*1000,60) for t in 'ab']+[sp(f'o{i}-{o}',z,T+i*1000+z,600) for o in range(24) for z in range(8)]
    c.request('POST','/v1/traces',json.dumps({'resourceSpans':[{'scopeSpans':[{'spans':v}]}]}),{'content-type':'application/json'}); x=c.getresponse(); b=x.read(); assert x.status==200,b
time.sleep(3); p.send_signal(signal.SIGTERM); p.wait(); print(h('a',32),h('b',32))
