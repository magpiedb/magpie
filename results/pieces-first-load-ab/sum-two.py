import json,glob,os,sys,statistics as st
run=sys.argv[1]; rows={}
for f in glob.glob(f'{run}/r*-p*/*.json'):
    d=json.load(open(f)); side="on" if os.path.basename(os.path.dirname(f)).endswith("p1") else "off"; ds=d['profile']
    r=rows.setdefault(ds,{}).setdefault(side,{})
    r.setdefault('load_s',[]).append(d['ingest_seconds']); r.setdefault('disk_mb',[]).append(d['disk_bytes']/1e6)
    r.setdefault('rss_mb',[]).append(d['peak_rss_bytes']/1e6); r.setdefault('segments',[]).append(d['segments']); r.setdefault('open_ms',[]).append(d['open_ms'])
    if d.get('extra'): r.setdefault('extra_s',[]).append(d['extra']['extra_seconds']); r.setdefault('extra_disk_mb',[]).append(d['extra']['disk_bytes']/1e6)
    for q,v in d['queries'].items():
        if isinstance(v,dict):
            assert v['ok'], (f,q)
            r.setdefault(q,[]).append(st.median(v['warm_ms'])); r.setdefault(q+'cold',[]).append(v['cold_ms'])
def key(q): 
    import re; m=re.match(r'Q(\d+)(.*)',q); return (0,q) if not m else (1,int(m.group(1)),m.group(2))
for ds,s in rows.items():
    print(f'\n== {ds}   (rounds off/on: {len(s.get("off",{}).get("load_s",[]))}/{len(s.get("on",{}).get("load_s",[]))})')
    if '_keys' in s.get('off',{}): print('query keys:',s['off']['_keys'])
    for m in sorted(set(s.get('off',{}))&set(s.get('on',{}))-{'_keys'},key=key):
        a,b=s['off'][m],s['on'][m]; ma,mb=st.median(a),st.median(b)
        flag=' <-- LOSS' if (mb/ma>1.10 and m not in('disk_mb','extra_disk_mb')) or (m in('disk_mb','extra_disk_mb') and mb>ma) else (' win' if mb/ma<0.9 else '')
        print(f'{m:10} off {ma:10.4f}  on {mb:10.4f}  on/off {mb/ma:5.2f}  [{min(a):.3f}-{max(a):.3f} | {min(b):.3f}-{max(b):.3f}]{flag}')
