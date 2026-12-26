# gen.py wide|long|twice : JSON lines of made-up spans on stdout
import sys,json,random
r=random.Random(5); W=['w%x'%i for i in range(20000)]; T=1793000000000
def text(n): return ' '.join(r.choice(W) for _ in range(n))
def w(t,i,at,n,**k): print(json.dumps(dict(traceId=t,spanId=f'{t}-{i:06d}',parentSpanId=None if i==0 else f'{t}-000000',kind='tool_call',name=f'step {i%7}',startedAt=at,endedAt=at+5,inputTokens=5,cost=.001,input=text(n),output=text(n//2),**k)))
m=sys.argv[1]
if m=='wide':   # 500 steps a run; between two steps, 24 other traces of 8 spans: every step in a block of its own
    for i in range(500):
        for t in 'ab': w(t,i,T+i*1000,60)
        for o in range(24):
            for z in range(8): w(f'o{i}-{o}',z,T+i*1000+z,600)
if m=='long':   # 12,000 spans a run, 3 KB each, mixed
    for i in range(12000):
        for t in 'ab': w(t,i,T+i*10,300)
if m=='twice':  # the exporter sent each batch of 100 two times
    for b in range(20):
        for t in 'ab':
            s=r.getstate()
            for _ in 0,1:
                r.setstate(s)
                for i in range(b*100,b*100+100): w(t,i,T+i*10,100)
