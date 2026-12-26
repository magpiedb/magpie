# gen.py <kind> <out>: made-up traces in time order, scores last. kinds: uniq (300k x4 spans, 6 unique hex words a span), idle (5 h thin after 65 h dense)
import json,random,sys,itertools
k,out=sys.argv[1:3]; P,Q=(int(x) for x in (sys.argv[3:5] or (0,1))); now=1798284000000; H=3600_000; random.seed(P)
R=random.Random(1); V=[''.join(R.choice('bcdfghklmnprstvw')+R.choice('aeiou') for _ in range(R.randint(2,4))) for _ in range(20000)]
W=list(itertools.accumulate(1/(i+3) for i in range(20000))); words=lambda n:' '.join(random.choices(V,cum_weights=W,k=n))
if k=='uniq': N=300000; S=4; st=lambda t: now-720*H+int(720*H*t/N); nw=30; u=6
if k=='idle': N=800030; S=2; st=lambda t: now-5*H-65*H+int(65*H*t/800000) if t<800000 else now-5*H+(t-799999)*600_000; nw=8; u=0
f=open(f'{out}.{P}.spans','w'); g=open(f'{out}.{P}.scores','w'); h=lambda b:'%0*x'%(b//4,random.getrandbits(b))
for t in range(P,N,Q):
    s0=st(t); tid=h(128); root=h(64)
    for i in range(S):
        gen=i%2==1
        s=dict(traceId=tid,spanId=root if i==0 else h(64),kind='agent_run' if i==0 else ('model_generation' if gen else 'tool_call'),name=['bot','chat gpt','lookup_order','chat gpt'][i],startedAt=s0+i*400,endedAt=s0+i*400+random.randint(50,390),status='ok',userId='u%d'%random.randrange(3000),sessionId='s%d'%(t//4),service=['bot','web','mail'][t%3],environment='prod')
        if i: s['parentSpanId']=root
        else: s['attributes']={'tenant':{'plan':['free','pro','max'][t%3]}}
        s['input']=words(nw)+(' refund order' if t%10==0 else ''); s['output']=words(nw)+''.join(' '+h(48) for _ in range(u))
        if gen: s.update(model='gpt-4o' if t%2 else 'claude',inputTokens=random.randint(300,3000),outputTokens=random.randint(20,400))
        if i==S-1 and random.random()<.05: s.update(status='error',error='timeout')
        f.write(json.dumps(s)+'\n')
    g.write(json.dumps(dict(traceId=tid,name='quality',value=round(random.random(),3),at=s0+9000,source='eval'))+'\n')
