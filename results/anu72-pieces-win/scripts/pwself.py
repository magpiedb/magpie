import re,sys
sys.argv=[sys.argv[0],'x']+sys.argv[1:]
src=open('pwcalls.py').read().split("for s in sys.argv[2:]:")[0]
exec(src)
import collections
def norm(f): return re.sub(r"'2$",'',f)
def short(f):
    f=re.sub(r'<impl [^>]*>','',f); return f[:130]
for s in sys.argv[2:]:
    a=load(f'/tmp/cg/{s}-0/cg.out'); b=load(f'/tmp/cg/{s}-1/cg.out')
    A=collections.Counter(); B=collections.Counter()
    for f,v in a[1].items(): A[norm(f)]+=v
    for f,v in b[1].items(): B[norm(f)]+=v
    d={f:B[f]-A[f] for f in set(A)|set(B)}
    print('===',s,'off %.0fM on %.0fM diff %.0fM'%(a[0]/1e6,b[0]/1e6,(b[0]-a[0])/1e6))
    for f,v in sorted(d.items(),key=lambda x:-abs(x[1]))[:32]: print(f'{v/1e6:9.1f}M  (off {A[f]/1e6:8.1f} on {B[f]/1e6:8.1f}) {short(f)}')
