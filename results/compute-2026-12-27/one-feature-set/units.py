"""Which library units do the common commands share? From cargo's own unit graph (RUSTC_BOOTSTRAP=1 -Z unstable-options --unit-graph): nothing is compiled.
Usage: units.py <repo>   (TGT=x86_64-unknown-linux-gnu for another target)"""
import json,subprocess,sys,os,hashlib,collections
NF=['--features','magpiedb/test-next-format']
C={
 'test core':['test','--no-run','-p','magpiedb'],
 'test server':['test','--no-run','-p','magpie-server'],
 'build server':['build','-p','magpie-server'],
 'test s3':['test','--no-run','-p','magpie-s3'],
 'test s3+fault':['test','--no-run','-p','magpie-s3','-p','magpie-s3-fault'],
 'run stress':['build','-p','magpie-stress'],
 'build bench':['build','-p','magpie-bench'],
 'build node':['build','-p','magpie-node'],
 'build python':['build','-p','magpie-python'],
 'build scale':['build','-p','magpie-scale'],
 'test tantivy':['test','--no-run','-p','magpiedb-tantivy'],
 'nf core':['test','--no-run','-p','magpiedb','--features','test-next-format'],
 'nf server':['test','--no-run','-p','magpie-server',*NF],
 'nf stress':['build','-p','magpie-stress',*NF],
}
def graph(repo,args,profile='release'):
    p=subprocess.run(['cargo',args[0],'--profile',profile,'--locked','--offline',*args[1:],*(['--target',os.environ['TGT']] if os.environ.get('TGT') else []),'-Z','unstable-options','--unit-graph'],cwd=repo,env=dict(os.environ,RUSTC_BOOTSTRAP='1'),capture_output=True,text=True)
    if p.returncode: sys.exit(p.stderr[-800:])
    return json.loads(p.stdout)
def units(g):
    U=g['units'];memo={}
    def h(i):
        if i in memo: return memo[i]
        u=U[i]
        k=json.dumps([u['pkg_id'],u['target']['name'],u['target']['kind'],u['profile'],u['platform'],u['mode'],sorted(u['features']),sorted((d['extern_crate_name'],h(d['index'])) for d in u['dependencies'])],sort_keys=True)
        memo[i]=hashlib.sha256(k.encode()).hexdigest()[:12]; return memo[i]
    return {h(i):(U[i]['pkg_id'].split('/')[-1],U[i]['target']['kind'][0],U[i]['mode'],tuple(U[i]['features'])) for i in range(len(U))}
if __name__=='__main__':
    repo=sys.argv[1]; T={k:units(graph(repo,a)) for k,a in C.items()}
    for want in ('tantivy','core','s3','server'):
        g=collections.defaultdict(list)
        for k,t in T.items():
            for h,(p,kind,mode,f) in t.items():
                if kind=='lib' and mode=='build' and p.startswith(want+'#'): g[h].append(k)
        print(want,len(g),'variants:',list(g.values()))
    seq=['test core','test server','build server','test s3','run stress']
    seen=set()
    for k in seq:
        new={h:v for h,v in T[k].items() if h not in seen and v[2]!='run-custom-build'}
        seen|=set(T[k]); print(f"{k}: {len(T[k])} units, {len(new)} not built by the commands before ({sum(v[1] in('lib','proc-macro','rlib') for v in new.values())} libraries)")
