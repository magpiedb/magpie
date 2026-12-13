import os, pathlib, json, subprocess as sp, time, re, hashlib
w = pathlib.Path(os.environ['W'])
d = pathlib.Path(os.environ['D'])
sets = ['real-lmcache-new','small','real-wildchat','real-swe-smith']
def ready():
    while float(re.split('load averages?: ',sp.check_output(['uptime'],text=True))[1].split()[0])>20:
        time.sleep(10)
def run(side,*a):
    ready()
    p=sp.run([w/'base',*map(str,a)],env=dict(os.environ,MAGPIE_BENCH_PIECES=str(side)),capture_output=True)
    assert p.returncode==0,(a[0],p.returncode)
    return p.stdout
if __name__=='__main__':
    for s in sets:
        cases=w/(s+'.cases')
        out={}
        for i in (0,1):
            path=w/(s+str(i))
            print('load',s,i,flush=True)
            run(i,'ingest',d/s,path,'zstd9-b1048576')
            stats=json.loads(path.with_suffix('.ingest.json').read_bytes())
            merged=json.loads(run(i,'merge',path,'zstd9-b1048576'))
            segs=json.loads((path/'meta.json').read_bytes())['segments']
            assert len(segs)==merged['segments_after'] and stats['pieces']==bool(i)
            out[i]={'before':stats['segments'],'segments':[x['max_doc'] for x in segs],'deleted':[x.get('deletes',{}).get('num_deleted_docs',0) if x.get('deletes') else 0 for x in segs]}
            print(s,i,out[i],flush=True)
        run(0,'g6-cases',d/s,cases,'--seed',1,'--per-kind',8)
        (w/(s+'.meta')).write_text(json.dumps(dict(store=out,cases_sha256=hashlib.sha256(cases.read_bytes()).hexdigest())))
