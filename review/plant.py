"""The reviewer's planted bugs (gate 3 of the tight pack): python3 review/plant.py <scratch folder> [a part of a name ..]
One bug at a time in a worktree of its own; it says which tests catch it: those of the builder (pack_docs, pack_rule)
and those of the reviewer (review_pack_docs). The result goes to review/planted.json."""
import json, os, re, shutil, subprocess, sys
O='crates/core/src/owners.rs'; P='crates/core/src/packs.rs'; S='crates/core/src/store.rs'; Q='crates/core/src/query.rs'; E='crates/core/src/export.rs'; W='crates/core/src/why.rs'
bugs=[
 ("a document with one of its two numbers is read as a live one", O, "            _ => Err(damaged(format!(\"document {doc} of segment {} has one of the two numbers", "            _ if true => Ok(None),\n            _ => Err(damaged(format!(\"document {doc} of segment {} has one of the two numbers"),
 ("a frame that cannot be read gives the frame before it, or no text", P, "pack.frame(frame).map_err(|e| open.fault(e))? });", "match pack.frame(frame) { Ok(t) => t, Err(_) => return Ok([String::new(), String::new()]) } });"),
 ("a pack that is open is taken over by its id alone (another generation or file too)", P, ".find(|p| p.named == *n)", ".find(|p| p.named.id == n.id)"),
 ("a read-only open shows its first snapshot with no packs", S, "crate::packs::Set::open(&dirs[0], &named_packs(&metas[0], &what)?, &crate::packs::Set::none())?))", "crate::packs::Set::open(&dirs[0], &named_packs(&metas[0], &what)?, &crate::packs::Set::none()).map(|_| crate::packs::Set::none())?))"),
 ("an open that ends a drop or a delete writes its payload with no packs", S, "        let payload = self.span_payload(seq);\n        let mut prepared = self.index.prepare_commit()?;", "        let payload = self.payload(seq);\n        let mut prepared = self.index.prepare_commit()?;"),
 ("the delete of unpacked documents: a seek can stop at a packed one", P, "        self.inner.seek(target);\n        self.settle()", "        self.inner.seek(target)"),
 ("the reader of chosen spans (MCP) gets no packs", E, "        let mut spans = SpanReader::new(self, &s, packs);", "        let _ = &packs;\n        let mut spans = SpanReader::new(self, &s, Set::none());"),
 ("`why` gets no packs", W, "Reader::new(self.fields, &spans, packs, self.owner_counts.clone())", "Reader::new(self.fields, &spans, { let _ = &packs; crate::packs::Set::none() }, self.owner_counts.clone())"),
 ("get_trace puts copies in order by the document, not by its texts", Q, "                            true => with_texts(&self.fields, &d, [&span.input, &span.output]), // put together above", "                            true => { let _ = with_texts(&self.fields, &d, [&span.input, &span.output]); d }"),
 ("an open does not read the id of the next pack", S, "    Ok((info.packs, info.next_pack))", "    Ok((info.packs, 0))"),
 ("the snapshot of the writer keeps the packs of the snapshot before", S, "        *self.snap.lock().unwrap() = (self.reader.searcher(), self.treader.searcher(), self.pack_set.clone());", "        let mut snap = self.snap.lock().unwrap();\n        let old = snap.2.clone();\n        *snap = (self.reader.searcher(), self.treader.searcher(), if old.is_empty() { self.pack_set.clone() } else { old });"),
 ("long previews of traces get no packs", Q, "self.trace_texts(&p.spans, &p.packs, &p.s, &rows, n)?", "self.trace_texts(&p.spans, &Set::none(), &p.s, &rows, n)?"),
]
here=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); w=os.path.abspath(sys.argv[1]); tree=w+'/tree'; os.makedirs(w,exist_ok=True)
if not os.path.isdir(tree): subprocess.run(['git','-C',here,'worktree','add','--detach',tree,'origin/claude/pack-gate3'],check=True,capture_output=True)
shutil.copy(here+'/review/tests/review_pack_docs.rs',tree+'/crates/core/tests/')
def run():
    p=subprocess.run(['cargo','test','--release','--no-fail-fast','-p','magpiedb','--features','test-next-format','--target-dir',w+'/target','--test','pack_docs','--test','pack_rule','--test','review_pack_docs','--','--test-threads=4'],cwd=tree,capture_output=True,text=True,env={**os.environ,'REVIEW_SEEDS':'0..12','REVIEW_SHORT':'1'})
    t=p.stdout; files=re.split(r'Running tests/',p.stderr)
    fails=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',t,re.M)))
    return fails,('could not compile' in p.stderr),p
MINE=set(re.findall(r'#\[test\]\nfn (\w+)',open(here+'/review/tests/review_pack_docs.rs').read()))
for n,f,o,_ in bugs: assert open(tree+'/'+f).read().count(o)==1,('NOT ONE PLACE',n,open(tree+'/'+f).read().count(o))
f0,c0,p0=run(); assert not f0 and not c0 and p0.returncode==0,(f0,p0.stderr[-3000:],p0.stdout[-2000:]); print('no bug: all pass',flush=True)
only=sys.argv[2:]; out=[]
for n,f,o,new in bugs:
    if only and not any(x in n for x in only): continue
    path=tree+'/'+f; s=open(path).read(); open(path,'w').write(s.replace(o,new))
    try: fails,nc,p=run()
    finally: open(path,'w').write(s)
    r={'bug':n,'file':f,'builder':[x for x in fails if x not in MINE],'reviewer':[x for x in fails if x in MINE]}
    if nc: r['error']='does not compile: '+p.stderr[-600:]
    out.append(r); print(json.dumps(r),flush=True)
old={r['bug']:r for r in json.load(open(here+'/review/planted.json'))} if only else {}
old.update({r['bug']:r for r in out}); json.dump([old[b[0]] for b in bugs if b[0] in old],open(here+'/review/planted.json','w'),indent=1)
