"""The planted bugs of the repairs after the review of gate 9a of the tight pack (ANU-157; review/pack-fixes-9a.md).

    python3 results/pack-fixes-9a/plant.py <scratch folder> [a part of a name ..]

The way of results/pack-gate9a/plant.py: a worktree of HEAD in the scratch folder with a target folder of its own, one
bug at a time, every test of the two files to its end, and the names of the tests that fail. First the unchanged copy:
all must pass. "gap": the seven bugs of the review that no test caught. "repair": a bug in a repair. A bug with
"normal" runs the test of a normal build. planted.json: with no name every bug, with names those rows in place of the
old ones.
"""
import subprocess, sys, re, json, os
S='crates/core/src/store.rs'; B='crates/core/src/backup.rs'; U='crates/core/src/store/upgrade.rs'
bugs=[
 ("gap 2: the copy of a pack is not flushed", [(U, "            flushed(&out, &b)?;\n", "")]),
 ("gap 3: the new packs/ folder is not flushed", [(U, "    flush(&to)\n}\n\n/// State 3", "    Ok(())\n}\n\n/// State 3")]),
 ("gap 4: the room for copies of packs is not asked", [(U, "                    if free < need.saturating_add(left) {", "                    if free < need.saturating_add(left) && left == u64::MAX {")]),
 ("gap 5: the backup does not flush packs/ of the copy", [(B, "        flush_folder(&to.join(crate::packs::DIR))?;\n", "")]),
 ("gap 8: the check of the kept texts looks at the input alone", [(U, "text(fs.tr_texts[0]), text(fs.tr_texts[1]))", "text(fs.tr_texts[0]), \"\")")]),
 ("gap 10: the footer of a carried pack is not read before the upgrade", [(U, "        set.get(n.id)?.footer_facts()?;\n", "")]),
 ("gap 12: a backup passes over a pack that it cannot open for another reason than gone", [(B, "            Err(e) => return Err(refuse(format!(\"{}: {e}\", from.join(&rel).display()))),", "            Err(_) if rel.starts_with(crate::packs::DIR) => continue,\n            Err(e) => return Err(refuse(format!(\"{}: {e}\", from.join(&rel).display()))),")]),
 ("repair 1a: a source with no span must have no pack and the next id 0 (the old check)", [(U, "= (&source.carried, source.next_pack);", "= if sums.spans == 0 { (&[], 0) } else { (&source.carried, source.next_pack) };")]),
 ("repair 1b: with no carried pack the ids begin at 0 again, and the upgrade does not compare the next id", [(U, "    let store = match source.next_pack {", "    let store = match if source.carried.is_empty() { 0 } else { source.next_pack } {"), (U, "|| new.next_pack != next ||", "|| { let _ = next; false } ||")]),
 ("repair 2a: an id never has several copies", [(U, "&DocSetCollector)?.len() > 1;", "&DocSetCollector)?.len() > usize::MAX / 2;")]),
 ("repair 2b: the copies of the span id are counted over all traces", [(U, "self.spans.search(&OneSpan::new([fs.trace_id, fs.span_id], trace_id, &from), &DocSetCollector)?", "self.spans.search(&{ let _ = OneSpan::new([fs.trace_id, fs.span_id], trace_id, &from); TermQuery::new(Term::from_field_text(fs.span_id, &from), IndexRecordOption::Basic) }, &DocSetCollector)?")]),
 ("repair 2c: every carried span of a trace with a preview is read from its row", [(U, "of.iter().flatten().any(|k| k.copies && k.span_id == span.span_id)", "of.iter().flatten().any(|k| k.copies || k.span_id == span.span_id)")]),
 ("repair 4a: the room is asked for the first copy alone", [(U, "source.carried[i..].iter().map(|n| n.len).sum();", "source.carried[i..].iter().take(1).map(|n| n.len).sum();")]),
 ("repair 4b: no room for the copies says that another program filled the volume", [(U, " && !e.to_string().contains(NO_LINKS) {", " && e.to_string().len() < usize::MAX {")]),
 ("repair 5a: a payload that cannot be read gives no pack", [(S, "            Err(e) if cfg!(feature = \"test-next-format\") => return Err(e),\n", "")]),
 ("repair 5b: a payload that cannot be read is an error in a normal build", [(S, "            Err(e) if cfg!(feature = \"test-next-format\") => return Err(e),", "            Err(e) if e.to_string().len() < usize::MAX => return Err(e),")]),
]
here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]
tree=os.path.join(scratch,'tree')
os.makedirs(scratch,exist_ok=True)
head=subprocess.run(['git','-C',here,'rev-parse','HEAD'],check=True,capture_output=True,text=True).stdout.strip()
if not os.path.isdir(tree): subprocess.run(['git','-C',here,'worktree','add','--detach',tree,head],check=True,capture_output=True)
else: subprocess.run(['git','-C',tree,'checkout','--detach',head],check=True,capture_output=True)
for name,changes in bugs:
    for f,o,_ in changes:
        n=open(os.path.join(tree,f)).read().count(o)
        assert n==1, '%s: its place is there %d times'%(name,n)
if os.environ.get('CHECK'): print('every bug has its one place'); sys.exit(0)
def run(normal):
    what='--test pack_copies_normal --target-dir %s/target-normal'%scratch if normal else '--features test-next-format --test pack_copies_fixes --test pack_copies --target-dir %s/target'%scratch
    return subprocess.run('timeout 1500 cargo test --release --no-fail-fast -p magpiedb %s -- --test-threads=4 2>&1'%what,shell=True,capture_output=True,text=True,cwd=tree)
is_normal=lambda name: 'in a normal build' in name
todo=[b for b in bugs if not only or any(o in b[0] for o in only)]
for normal in sorted({is_normal(b[0]) for b in todo}):
    clean=run(normal)
    assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug:\n'+clean.stdout[-3000:]
    print('with no planted bug (%s build): %d tests pass'%('normal' if normal else 'test',len(re.findall(r'^test \S+ \.\.\. ok',clean.stdout,re.M))),flush=True)
out=[]
for name,changes in todo:
    saved={f:open(os.path.join(tree,f)).read() for f,_,_ in changes}
    now=dict(saved)
    for f,o,w in changes: now[f]=now[f].replace(o,w)
    for f in now: open(os.path.join(tree,f),'w').write(now[f])
    try: p=run(is_normal(name))
    finally:
        for f in saved: open(os.path.join(tree,f),'w').write(saved[f])
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',p.stdout,re.M)))
    err='DOES NOT COMPILE' if 'could not compile' in p.stdout else 'NO END' if p.returncode==124 else ''
    out.append({'bug':name,'commit':head[:8],'verdict':err or ('CAUGHT' if failed else 'NOT CAUGHT'),'tests_that_fail':failed}); print(out[-1],flush=True)
result=os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json')
rows={r['bug']:r for r in (json.load(open(result)) if only and os.path.exists(result) else [])}
rows.update({o['bug']:o for o in out})
json.dump([rows[b[0]] for b in bugs if b[0] in rows],open(result,'w'),indent=1)
print(sum(o['verdict']=='CAUGHT' for o in out),'of',len(out),'caught')
