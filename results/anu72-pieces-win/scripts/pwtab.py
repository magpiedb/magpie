import json,sys
rows=[json.loads(l) for f in sys.argv[2:] for l in open(f)]
names=sys.argv[1].split('/')
order=['small','real-wildchat','heavy','real-swe-smith','real-lmcache-new','real-lmcache','real-swe-smith-full-history']
by={}
for r in rows: by.setdefault(r['set'],{}).setdefault(r['side'],[]).append(r)
med=lambda v: sorted(v)[len(v)//2]
for s in order+[x for x in by if x not in order]:
    if s not in by or any(n not in by[s] for n in names): continue
    a,b=(by[s][n] for n in names)
    g=lambda v,k: med([x[k] for x in v])
    print(f"{s:28} L {g(a,'L'):>13,} {g(b,'L'):>13,} {g(b,'L')/g(a,'L'):.4f}  cpu {g(a,'cpu'):7.2f} {g(b,'cpu'):7.2f} {g(b,'cpu')/g(a,'cpu'):.3f}  rss {g(a,'rss')>>20:5} {g(b,'rss')>>20:5} {g(b,'rss')/g(a,'rss'):.2f}  groups {a[0]['groups']['groups']} {b[0]['groups']['groups']} seg {a[0]['seg'][2]} {b[0]['seg'][2]} {'same answers' if len({x['digest'] for x in a+b})==1 else 'DIGESTS DIFFER'} n={len(a)},{len(b)}")
