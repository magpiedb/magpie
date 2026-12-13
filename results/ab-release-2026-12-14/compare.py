import json,glob,statistics as st,sys
R=sys.argv[1]
def load(side,s):
    return [json.load(open(f)) for f in sorted(glob.glob(f'{R}/{side}-r*/magpie-zstd9-b1048576-{s}.json'))]
for s in ('small','heavy','real-wildchat'):
    b,n=load('base',s),load('new',s); print(f'== {s} rounds {len(b)} {len(n)}')
    for k in ('ingest_seconds','load_seconds','seconds','disk_bytes'):
        if k in b[0]: print(f'  {k}: base {st.median(d[k] for d in b)} new {st.median(d[k] for d in n)} ratio {st.median(d[k] for d in n)/st.median(d[k] for d in b):.3f}')
    for q in sorted(b[0]['queries'],key=lambda q:(len(q),q)):
        def med(ds): return [st.median(d['queries'][q]['warm_ms']) for d in ds if d['queries'][q].get('warm_ms')]
        def cold(ds): return st.median(d['queries'][q]['cold_ms'] for d in ds)
        if not med(b) or not med(n): print('  ',q,'no time'); continue
        x,y=st.median(med(b)),st.median(med(n)); ok=all(d['queries'][q]['ok'] for d in b+n)
        print(f'  {q:4} base {x:9.4f} new {y:9.4f} ratio {y/x:.3f} {"<<<" if y/x>1.05 else "+" if y/x<0.95 else ""} ok={ok} range base {min(med(b)):.4f}-{max(med(b)):.4f} new {min(med(n)):.4f}-{max(med(n)):.4f} cold {cold(b):.2f} {cold(n):.2f}')
