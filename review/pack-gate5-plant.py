import subprocess, sys, re, json, os
tree=sys.argv[1]; outp=sys.argv[2]
U='crates/core/src/store/publish.rs'; J='crates/core/src/store/pack_job.rs'; S='crates/core/src/store.rs'
bugs=[
 ("B1 the folder packs/ is not flushed after the pack file", J, "    crate::dir::to_disk(&fs::File::open(&folder)?)?;\n    if first {", "    if first {"),
 ("B2 the swap commit has the next write-log number", U, "let payload = self.span_payload(seq);", "let payload = self.span_payload(seq + 1);"),
 ("B3 a delete of traces cancels only when it takes every candidate", U, "if w.set.lock().unwrap().0.iter().any(|n| nums.contains(*n)) {", "if w.set.lock().unwrap().0.iter().all(|n| nums.contains(*n)) {"),
 ("B4 a trace after the close of the pack stays watched", J, "            watch.let_go(c.num, &c.id); // the pack is closed: this trace stays live, and a touch of it cancels nothing\n", ""),
 ("B5 a trace with a span exactly at the cutoff is a candidate", J, "            if time.first(doc).unwrap_or(0) >= plan.cutoff {\n                if let Some(n) = num.first(doc) {\n                    found.remove(&n);", "            if time.first(doc).unwrap_or(0) > plan.cutoff {\n                if let Some(n) = num.first(doc) {\n                    found.remove(&n);"),
 ("B6 a trace that was over a limit is never a candidate again", J, "skip.retain(|num, n| found.get(num).is_some_and(|docs| docs.len() == *n));", "skip.retain(|num, n| found.get(num).is_some_and(|docs| docs.len() == *n || *n > 0));"),
 ("B7 the publish does not settle the groups of a load", U, "        self.bulk.settle(&self.index).map_err(after)?;\n        let mut list", "        let mut list"),
 ("B8 the watch does not ask the reader of the writer for a later snapshot", U, "if shown != ask.generation || self.reader.searcher().generation().generation_id() != ask.generation {", "if shown != ask.generation {"),
 ("B9 the open leaves a folder in packs/", U, "            true => fs::remove_dir_all(e.path()),", "            true => Ok(()),"),
 ("B10 the thread packs every trace, whatever pack_after says", J, "let cutoff = now_ms().saturating_sub(i64::try_from(after.as_millis()).unwrap_or(i64::MAX));", "let cutoff = { let _ = after; i64::MAX };"),
 ("B11 only the first span of a batch touches its trace", S, "                for x in &items {\n                    let num = self.pending[&x.trace_id].num;\n                    self.pack_touch(", "                for x in items.iter().take(1) {\n                    let num = self.pending[&x.trace_id].num;\n                    self.pack_touch("),
]
only=sys.argv[3:]
T='timeout 2400 cargo test --release --no-fail-fast -p magpiedb --features test-next-format --lib --test pack_job --test pack_job_check --test pack_job_stops --test pack_job_race --test model -- --test-threads=4 a_ready_segment_ every_ a_ step_ the_ only_ an_ writes_ another_ model_packs 2>&1'
def run(): return subprocess.run(T,shell=True,capture_output=True,text=True,cwd=tree)
res=[]
if not only:
    c=run()
    n=len(re.findall(r'^test \S+ \.\.\. ok',c.stdout,re.M))
    bad=re.findall(r'^test (\S+) \.\.\. FAILED',c.stdout,re.M)
    res.append(("CLEAN",'',"%d ok, exit %d"%(n,c.returncode),bad)); print(res[-1],flush=True)
    open(os.path.join(os.path.dirname(outp),'clean.out'),'w').write(c.stdout[-20000:])
for name,file,old,new in bugs:
    if only and not any(o in name for o in only): continue
    p=os.path.join(tree,file); s=open(p).read()
    if s.count(old)!=1: res.append((name,file,'NOT PLANTED: %d places'%s.count(old),[])); print(res[-1],flush=True); continue
    open(p,'w').write(s.replace(old,new))
    try:
        r=run()
    finally:
        open(p,'w').write(s)
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',r.stdout,re.M)))
    err=''
    if 'error[' in r.stdout or 'could not compile' in r.stdout: err='DOES NOT BUILD'
    elif r.returncode==124: err='TIMEOUT'
    ok=len(re.findall(r'^test \S+ \.\.\. ok',r.stdout,re.M))
    res.append((name,file,err or ('CAUGHT' if failed else 'NOT CAUGHT'),failed,ok)); print(res[-1],flush=True)
    open(os.path.join(os.path.dirname(outp),name.split()[0]+'.out'),'w').write(r.stdout[-30000:])
    json.dump(res,open(outp,'w'),indent=1)
json.dump(res,open(outp,'w'),indent=1)
