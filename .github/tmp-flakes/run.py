#!/usr/bin/env python3
"""run.py <label> <n> [suite,...]: the test binaries of a build as CI runs them, one after another, per-test times."""
import json,subprocess,sys,time,os,pathlib,re
root=pathlib.Path(os.environ.get('ROOT','.')).resolve(); label,n=sys.argv[1],int(sys.argv[2]); only=sys.argv[3].split(',') if len(sys.argv)>3 else None; skip=os.environ.get('SKIP','').split(',')
def bins(f):
    out=[]
    if not os.path.exists(f): return out
    for l in open(f):
        if not l.startswith('{'): continue
        d=json.loads(l)
        if d.get('reason')=='compiler-artifact' and d.get('executable') and d['profile']['test']:
            out.append((pathlib.Path(d['manifest_path']).parent.name,d['target']['name'],d['target']['kind'],d['executable'],str(pathlib.Path(d['manifest_path']).parent)))
    return sorted(out)
B=bins(os.environ.get('B1','build1.json'))
env=dict(os.environ,RUSTC_BOOTSTRAP='1',S3_TESTS='require',MINIO_BIN=os.environ.get('MINIO_BIN',''))
for k in list(env):
    if 'PROXY' in k.upper() or 'CERT' in k.upper() or 'CA_BUNDLE' in k.upper() or k.startswith(('AWS','S3_TEST_','CLAUDE','GIT_')): env.pop(k)
def job(name,cmd,cwd,extra={},libtest=True):
    if only and not any(name==o or (o.endswith('/') and name.startswith(o)) for o in only): return
    if name in skip: return
    t=time.time(); p=subprocess.run(cmd,cwd=cwd,env=dict(env,CARGO_MANIFEST_DIR=cwd,**extra),capture_output=True,text=True,errors='replace'); dt=time.time()-t
    tests=[]
    if libtest:
        for l in p.stdout.splitlines():
            i=l.find('{ "type": "test"')
            if i<0: i=l.find('{"type":"test"')
            if i<0: continue
            try: d=json.loads(l[i:])
            except ValueError: continue
            if d.get('event') in('ok','failed','ignored'): tests.append((d['name'],d['event'],d.get('exec_time'),(d.get('stdout') or '')[-1500:] if d['event']=='failed' else None))
    rec=dict(run=i_run,bin=name,rc=p.returncode,secs=round(dt,2),tests=tests)
    if p.returncode or not libtest: rec['tail']=(p.stdout[-6000:]+p.stderr[-3000:])
    o.write(json.dumps(rec)+'\n'); o.flush()
    print(i_run,name,p.returncode,round(dt,1),[t[0] for t in tests if t[1]=='failed'],flush=True)
L=['-Z','unstable-options','--report-time','--format','json']
with open(f'out/{label}.jsonl','a') as o:
  for i_run in range(1,n+1):
    for pkg,name,kind,exe,cwd in B:
        if pkg=='tantivy':
            if name=='magpie_changes': job(f'tantivy/{name}',[exe]+L,cwd)
            elif 'lib' in kind: job(f'tantivy/lib',[exe,'postings::','positions::']+L,cwd)
            continue
        if name=="s3" and pkg=="server":
            job('minio/normal',[exe],cwd,{'S3_TEST_RESULT':str(root/f'out/{label}-s3-{i_run}.json')},False); continue
        n4=['--test-threads=4'] if pkg=='core' else []
        job(f'{pkg}/{name}{"" if "test" in kind else "-unit"}',[exe]+L+n4,cwd)
    for pkg,name,kind,exe,cwd in bins(os.environ.get('B2','build2.json')):
        job('minio/upgrade',[exe,'upgrade'],cwd,{'MAGPIE_OLD_BIN':str(root/'target/release/magpie-server'),'S3_TEST_RESULT':str(root/f'out/{label}-s3up-{i_run}.json')},False)
