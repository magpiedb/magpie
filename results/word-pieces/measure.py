# Run in a private directory with load.py. Keep only the output JSON lines.
from load import w, sets, run, ready
import os, subprocess as sp, json, hashlib, re, sys, time
kinds=['word','word_common','word_miss','and_kind','not_kind']
allk=kinds+['word_trace','word_hour','word_user','or_words']
pairs={(k,'newest50' if k=='word_miss' else 'count') for k in kinds}
variant='zstd9-b1048576'
def digest(b):
    return hashlib.sha256(b).hexdigest()
def at_rest(s):
    info=json.loads((w/(s+'.meta')).read_text())
    for i in (0,1):
        p=w/(s+str(i))
        def ids():
            return [(p/f/'meta.json').read_bytes() for f in ['.','traces']]
        for _ in range(12):
            before=ids()
            run(i,'merge',p,variant)
            if before==ids():break
        else:raise RuntimeError(s)
        segs=json.loads(ids()[0])['segments']
        info['store'][str(i)].update(segments=[x['max_doc'] for x in segs],deleted=[(x.get('deletes') or {}).get('num_deleted_docs',0) for x in segs])
    (w/(s+'.rest')).write_text(json.dumps(info))
def measure(binary,s,k,m,i):
    cases=json.loads((w/(s+'.cases')).read_bytes())
    c=[dict(x,modes=[m]) for x in cases['cases'] if x['kind']==k]
    assert len(c)==8 and all(m in x['modes'] for x in c)
    f=w/(binary+'.one')
    f.write_text(json.dumps(dict(cases,cases=c)))
    out=w/(binary+'.ans')
    ref=w/(s+k+m+'.hash')
    def ask(n):
        ready()
        path=w/(s+str(i))
        p=sp.run(['/usr/bin/time','-l',w/binary,'g6-kinds',path,variant,f,out,'--repeats',str(n)],capture_output=True,env=dict(os.environ,MAGPIE_BENCH_PIECES=str(i)))
        assert p.returncode==0,(p.returncode,binary,s,k,m,i)
        j=json.loads(out.read_bytes())
        assert j['cases_sha256']==digest(f.read_bytes()) and j['repeats']==n and j['status']=='ok' and j['pieces']==bool(i)
        rs=j['results']
        assert len(rs)==len(c) and all(t['key']==x['id']+'/'+m and t['ok'] and t['code']=='OK' and len(t['warm_ms'])==n for t,x in zip(rs,c))
        values=[t['answer'] for t in rs]
        assert all(('count' if m!='newest50' else 'rows_sha256') in a for a in values)
        answer=digest(json.dumps(values,sort_keys=True).encode())
        if not ref.exists():
            assert binary=='base' and i==0
            ref.write_text(answer)
        assert ref.read_text()==answer,(binary,s,k,m,i,'wrong answer')
        instr=int(re.search(rb'(\d+)\s+instructions retired',p.stderr)[1])
        return instr,answer,p.stderr,rs
    row=dict(binary=binary,set=s,kind=k,mode=m,pieces=i,cases=len(c),input=digest(f.read_bytes()))
    if binary=='count':
        n=15
        _,ans,err,rs=ask(n)
        readings={name.decode():[int(a),int(b)] for name,a,b in re.findall(rb'WP (\w+) (\d+) (\d+)',err)}
        assert len(readings)==15
        row.update(repeats=n,answer=ans,probes=readings,fast={key:sum(x['fast_delta_all_runs'].get(key,0) for x in rs) for key in sorted(set().union(*(t['fast_delta_all_runs'] for t in rs)))})
    elif binary=='shape':
        _,ans,err,rs=ask(0)
        a=[list(map(int,b.split())) for b in re.findall(rb'SHAPE ([\d ]+)\n',err)]
        assert len(a)==8*len(json.loads((w/(s+'.rest')).read_text())['store'][str(i)]['segments'])
        row.update(answer=ans,shape=a)
    else:
        first,ans,_,_=ask(1)
        n=refs[(s,k,m)]['repeats'][('off','on')[i]]
        while True:
            last=ask(n+1)[0]
            delta=last-first
            if delta>=10**9:break
            assert n<100000
            n=min(100000,n*min(50,int(1.25e9/max(1,delta))+1))
        row.update(answer=ans,one=first,many=last,n=n,warm=delta//n)
    return row
refs={(r['set'],r['kind'],r['mode']):r for r in map(json.loads,(w/'ref.jsonl').read_text().splitlines())}
if __name__=='__main__':
    assert __debug__ and not sys.flags.optimize
    for s in sets:
        while not (w/(s+'.meta')).exists():
            if 'Traceback' in (w/'load.log').read_text():raise RuntimeError(s)
            time.sleep(5)
        if not (w/(s+'.rest')).exists(): at_rest(s)
        for k in allk:
            for m in ('count','newest50','threaded_count'):
                if (k,m) not in pairs and 'more' not in sys.argv: continue
                for b in sys.argv[1:]:
                    if b=='more' or (b=='serial' and (k,m)!=('word_miss','newest50')): continue
                    if b in ('count','shape','probe','join') and (k,m) not in pairs: continue
                    f=w/(b+'.jsonl')
                    for i in [0,1]:
                        if f.exists() and any((t['set'],t['kind'],t['mode'],t['pieces'])==(s,k,m,i) for t in map(json.loads,f.read_text().splitlines())):continue
                        row=measure(b,s,k,m,i)
                        with f.open('a') as o:print(json.dumps(row),file=o)
                        print(b,s,k,m,i,row.get('warm','ok'),flush=True)
