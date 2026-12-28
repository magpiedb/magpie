"""The planted bugs of the REVIEW of gate 6b: 12 places that results/pack-gate6b/plant.py does not have.

    python3 review/pack-gate6b-plant.py <scratch folder> [the number of a bug ..]

One bug at a time in a worktree of HEAD, with a target folder of its own. Two answers for each: do the tests of the
builder fail (`builder`: the test files of the packs that open a store, the unit tests of the packs, and for a bug in
pack/search.rs the two files of gate 6a),
and do the tests of the reviewer fail (`review`)? It writes review/pack-gate6b-planted.json.
"""
import json, os, re, subprocess, sys
A='crates/core/src/packs/ask.rs'; P='crates/core/src/packs.rs'; D='crates/core/src/store/delete.rs'
C='crates/core/src/contracts.rs'; ST='crates/core/src/steps.rs'; S='crates/core/src/pack/search.rs'
bugs=[
 ("a condition on facts is asked of the first segment only", A, "        for seg in spans.segment_readers() {\n            let Some(rows) = row_column(self.fs, seg).map_err(|e| Fault::Io(std::io::Error::other(e.to_string())))? else { continue };\n            let ids = self", "        for seg in spans.segment_readers().iter().take(1) {\n            let Some(rows) = row_column(self.fs, seg).map_err(|e| Fault::Io(std::io::Error::other(e.to_string())))? else { continue };\n            let ids = self"),
 ("the start of a row can come from a row of another pack", A, "if ids.first(doc) != Some(id) || seg.is_deleted(doc) {", "if seg.is_deleted(doc) {"),
 ("a seek of the live part can stop on a packed document", P, "        self.inner.seek(target);\n        self.settle()", "        self.inner.seek(target)"),
 ("the live part can begin on a packed document", P, "        s.settle();\n", ""),
 ("of several packs that fail, the error is the one of the last", A, "                (Some(Err(e)), _) => return Err(through(e)),", "                (Some(Err(e)), _) => { last = Some(through(e)); None }"),
 ("a refusal inside a condition on facts comes back as a damaged pack", A, "        if let Some(e) = asking.failed.lock().unwrap_or_else(|e| e.into_inner()).take() {", "        if let Some(e) = asking.failed.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|_| false) {"),
 ("two live documents that name one row are no error of a search", A, "                if bits.has(row) {", "                if false {"),
 ("no limit on the threads of a search", A, "        .clamp(1, MAX_THREADS)", "        .clamp(1, 4096)"),
 ("the first door of a delete by a filter asks no pack", D, "                self.joined(&At::new(&spans, &packs), &spans, &ts, tf)?;", "                let _ = &packs;\n                self.joined(&At::alone(&spans), &spans, &ts, tf)?;"),
 ("the index part of the steps asks no pack", ST, "                None => self.plan_spans(at, std::slice::from_ref(&st.span), out)?,", "                None => self.plan_spans(&At::alone(&at.spans()), std::slice::from_ref(&st.span), out)?,"),
 ("the cost of a contract is of the live spans only", C, "map(|(f, _)| self.build(at, f))", "map(|(f, _)| self.build(&At::alone(spans), f))"),
 ("a kept state forgets the first position that needs the very next word", S, "e.0 + span > self.pos).map", "e.0 + span > self.pos + 1).map"),
]
EXTRA={ # what a bug needs to compile
 "of several packs that fail, the error is the one of the last": [(A,"        for (i, e) in each.into_iter().enumerate() {\n            rows.push","        let mut last = None;\n        for (i, e) in each.into_iter().enumerate() {\n            rows.push"),(A,"        for (slot, n) in SEARCHED[3..]","        if let Some(e) = last {\n            return Err(e);\n        }\n        for (slot, n) in SEARCHED[3..]")],
 "the index part of the steps asks no pack": [(A,"    pub(crate) fn has_packs(&self)","    pub(crate) fn spans(&self) -> Searcher {\n        self.0.spans.clone()\n    }\n\n    pub(crate) fn has_packs(&self)")],
}
# `pack_search` and `pack_search_review` open no store: only a bug in pack/search.rs can fail them.
STORE=('pack_store_search','pack_store_search_l1','pack_docs','pack_rule')
files_of=lambda path: [x for t in STORE+(('pack_search','pack_search_review') if path==S else ()) for x in ('--test',t)]
def main():
    here=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); scratch=os.path.abspath(sys.argv[1]); wt=os.path.join(scratch,'wt')
    git=lambda *a,**k: subprocess.run(['git',*a],check=True,capture_output=True,text=True,**k).stdout.strip()
    head=git('-C',here,'rev-parse','HEAD')
    if os.path.isdir(wt): git('-C',wt,'checkout','-q','-f','--detach',head)
    else: git('-C',here,'worktree','add','--detach',wt,head)
    env=dict(os.environ,CARGO_TARGET_DIR=os.path.join(scratch,'target'),PACK_STORE_SEARCH_SEEDS='0..4',PACK_REVIEW_SEEDS='0..6')
    def run(which,args):
        r=subprocess.run(['cargo','test','--release','--no-fail-fast','-p','magpiedb','--features','test-next-format',*which,'--',*args,'--test-threads=4'],cwd=wt,env=env,capture_output=True,text=True)
        out=r.stdout+r.stderr
        if 'could not compile' in out: sys.exit(out[-3000:])
        return sorted(set(re.findall(r'^test (\S+)(?: - should panic)? \.\.\. FAILED',out,re.M)) | set(re.findall(r'^    ([\w:]+)$',out,re.M)))
    both=lambda path: (sorted(set(run(files_of(path),SKIP))|set(run(['--lib'],['pack']))), run(['--test','pack_store_search_review'],SKIP))
    SKIP=['--skip','a_filter_that_the_control_answers_is_not_refused'] # it fails with no planted bug (finding 1)
    base=both(S); print('unchanged',base,flush=True)
    if base[0] or base[1]: sys.exit('the unchanged copy does not pass')
    rows=[]
    for n,(name,path,old,new) in enumerate(bugs,1):
        if len(sys.argv)>2 and str(n) not in sys.argv[2:]: continue
        files={}
        for p,o,w in [(path,old,new)]+EXTRA.get(name,[]):
            full=os.path.join(wt,p); src=files.get(full) or open(full).read(); now=open(full).read(); files.setdefault(full,now)
            if now.count(o)!=1: sys.exit(f'bug {n} ({name}): its place is there {now.count(o)} times in {p}')
            open(full,'w').write(now.replace(o,w))
        try: b,r=both(path)
        finally:
            for full,src in files.items(): open(full,'w').write(src)
        rows.append({'bug':n,'name':name,'file':path,'builder':b,'review':r}); print(json.dumps(rows[-1]),flush=True)
    out=os.path.join(here,'review','pack-gate6b-planted.json')
    if len(sys.argv)>2 and os.path.exists(out): rows+=[r for r in json.load(open(out))['bugs'] if r['bug'] not in {x['bug'] for x in rows}]
    json.dump({'commit':head,'bugs':sorted(rows,key=lambda r:r['bug'])},open(out,'w'),indent=1)
main()
