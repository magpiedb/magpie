"""The planted bugs of gate 9a of the tight pack: the copies of a store with packs in crates/core (the files of a
commit, the backup, disk_bytes, the upgrade in place; ANU-157; crates/core/docs/agent-pack-copies.md).

    python3 results/pack-gate9a/plant.py <scratch folder> [a part of a name ..]

It makes a worktree of HEAD in the scratch folder, with a target folder of its own (docs/agents/lessons.md: never
plant in the tree you work in, and two checkouts never share a target folder). There it plants one bug at a time in
the code of gate 9a, runs the three test files of the gate in a release build of the test format, every test to its
end, and says which tests fail. A bug that no test catches is NOT CAUGHT. It writes planted.json next to this file:
with no name every bug, with names the rows of those bugs in place of their old ones. First it runs the tests on the
unchanged copy: they must all pass. `CHECK=1`: it builds nothing, and says if the code of every bug is in its file once.
"""
import subprocess, sys, re, json, os
S='crates/core/src/store.rs'; B='crates/core/src/backup.rs'; U='crates/core/src/store/upgrade.rs'; E='crates/core/src/export.rs'; P='crates/core/src/span.rs'
bugs=[
 # CommitPoint::files (section 10, row 1)
 ("the files of a commit name no pack", S, "        out.extend(self.packs()?.into_iter().map(|(_, _, file)| Path::new(crate::packs::DIR).join(file)));", "        let _ = self.packs()?;"),
 ("the files of a commit name a pack without its folder", S, "        out.extend(self.packs()?.into_iter().map(|(_, _, file)| Path::new(crate::packs::DIR).join(file)));", "        out.extend(self.packs()?.into_iter().map(|(_, _, file)| PathBuf::from(file)));"),
 ("the name of a pack file in a commit is not checked", S, "        named.iter().try_for_each(|n| n.check())?;\n        Ok(named.into_iter().map(|n| (n.id, n.generation, n.file)).collect())", "        Ok(named.into_iter().map(|n| (n.id, n.generation, n.file)).collect())"),
 # the backup (row 2)
 ("a backup passes over a pack file that is gone at its open", B, "            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Err(rel)),", "            Err(e) if e.kind() == io::ErrorKind::NotFound && rel.starts_with(crate::packs::DIR) => continue,\n            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Err(rel)),"),
 ("a backup makes no folder for the packs", B, "    if packs {\n        fs::create_dir(to.join(crate::packs::DIR)).map_err(|e| full(e, to))?;\n    }\n", ""),
 ("a backup puts the packs into Tantivy's list of managed files", B, "filter(|r| r.components().count() == 1)", "filter(|r| r.components().count() >= 1)"),
 # disk_bytes (row 3)
 ("disk_bytes does not count the packs", S, "        n += self.pack_bytes();\n", ""),
 ("disk_bytes counts every file of packs/, also the files in work", S, "        n += self.pack_bytes();\n", "        n += fs::read_dir(path.join(crate::packs::DIR)).map_or(0, |d| d.filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum());\n"),
 ("disk_bytes of a store on folders does not count the packs", S, "            return Ok(self.follow.as_ref().map_or(0, |f| f.bytes()) + self.pack_bytes());", "            return Ok(self.follow.as_ref().map_or(0, |f| f.bytes()));"),
 # the upgrade in place: the files
 ("the upgrade copies a pack where a hard link works", U, "        if !no_links && fs::hard_link(&a, &b).is_ok() {", "        if !no_links && false {"),
 ("the copy of a pack lacks its last byte, and its length is not asked", U, "            std::io::copy(&mut File::open(&a)?, &mut out)?;\n            flushed(&out, &b)?;\n            testing::UPGRADE_PACKS[1].fetch_add(1, Relaxed);\n        }\n        let len = fs::metadata(&b)?.len();", "            std::io::copy(&mut std::io::Read::take(File::open(&a)?, n.len - 1), &mut out)?;\n            flushed(&out, &b)?;\n            testing::UPGRADE_PACKS[1].fetch_add(1, Relaxed);\n        }\n        let len = n.len;"),
 ("a pack with no live row is carried", U, "    for n in named.into_iter().filter(|n| live.contains(&n.id) && kept(n.id)) {", "    for n in named.into_iter().filter(|n| kept(n.id)) {"),
 ("the upgrade carries no pack: every row becomes a live span", U, "    let not = if new { 0 } else { testing::UPGRADE_UNPACK.load(Relaxed) };", "    let not = if new { 0 } else { u64::MAX };"),
 ("the old copy of a store does not include its packs", U, "const OLD_PACKS: bool = cfg!(feature = \"test-next-format\");", "const OLD_PACKS: bool = false;"),
 # the upgrade in place: the commit of the new store
 ("the emptied rows of a pack do not go over", U, "(source.carried.clone(), next))?,", "(source.carried.iter().cloned().map(|mut n| { n.emptied = 0; n }).collect(), next))?,"),
 ("the emptied rows do not go over, and the upgrade does not compare the packs", U, "    if new.packs.named() != want || new.next_pack != next || new.unpack {", "    if { let _ = (want, next); new.unpack } {"),
 ("the id of the next pack does not go over, and the upgrade does not compare it", S, "            Some(carry) if packs.is_empty() && next_pack == 0 && fields.pk.is_some() => carry,", "            Some(carry) if packs.is_empty() && next_pack == 0 && fields.pk.is_some() => (carry.0, 0),"),
 # the upgrade in place: the documents
 ("a carried span says that it has no input", P, "                (true, _) => out.add_bool(field, has[0]),", "                (true, _) => out.add_bool(field, false),"),
 ("a carried span names the row after its own", P, "        out.add_u64(pk[1], at[1]);", "        out.add_u64(pk[1], at[1] + 1);"),
 ("the upgrade does not compare the row of a carried span", E, "    format!(\"{line}\\t{} {} {} {}\", c.pack, c.row, c.has[0], c.has[1])", "    format!(\"{line}\\t{} {} {}\", c.pack, c.has[0], c.has[1])"),
 ("a document of a pack that is not carried is carried", E, "        if !carry.contains(&pack) {\n            return Ok(None);\n        }", "        let _ = carry;"),
 ("the build store of an upgrade writes an hour of carried spans again from their records", S, "        if self.carrying && !todo.is_empty() {", "        if self.carrying && todo.len() > usize::MAX / 2 {"),
 # the upgrade in place: the previews of the summaries
 ("a carried span keeps no text for the summary of its trace", U, "                                kept.iter().any(|t| !t.is_empty()).then_some(kept)", "                                kept.iter().any(|t| t.len() > usize::MAX / 2).then_some(kept)"),
 ("the summary of a trace gets the output of the source as its input", U, "                    Some((id, text)) if carried.has[i] && *id == span.span_id => text.clone(),", "                    Some((id, _)) if carried.has[i] && *id == span.span_id => of[1 - i].as_ref().map_or(\"\".into(), |x| x.1.clone()),"),
 ("the summary of a trace gets the output of the source as its input, and the upgrade does not compare the kept texts", U, "                    Some((id, text)) if carried.has[i] && *id == span.span_id => text.clone(),", "                    Some((id, _)) if carried.has[i] && *id == span.span_id => of[1 - i].as_ref().map_or(\"\".into(), |x| x.1.clone()),"),
 ("a source between its two commits is asked for its summaries", U, "        if self.apart.is_some() {\n            return Ok(None);\n        }\n        let fs = &self.fields;", "        let fs = &self.fields;"),
 ("the first characters of a row: the output in the place of the input", U, "&mut frames)?.map(String::into_boxed_str))", "&mut frames).map(|[a, b]| [b.into_boxed_str(), a.into_boxed_str()])?)"),
]
# Two rows plant TWO changes: the bug, and the check of the upgrade that would refuse it. The second change of each:
ALSO={
 "the summary of a trace gets the output of the source as its input, and the upgrade does not compare the kept texts": [(U, "    if !source.carried.is_empty() && source.apart.is_none() {\n        let (old, now)", "    if !source.carried.is_empty() && source.apart.is_none() && source.carried.len() > usize::MAX / 2 {\n        let (old, now)")],
 "the emptied rows do not go over, and the upgrade does not compare the packs": [(U, "(source.carried.clone(), next))?,", "(source.carried.iter().cloned().map(|mut n| { n.emptied = 0; n }).collect(), next))?,")],
 "the id of the next pack does not go over, and the upgrade does not compare it": [(U, "    if new.packs.named() != want || new.next_pack != next || new.unpack {", "    if new.packs.named() != want || { let _ = next; false } || new.unpack {")],
}
TESTS_OF=['pack_copies','pack_copies_stops','pack_copies_race']
here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]
tree=os.path.join(scratch,'tree'); target=os.path.join(scratch,'target')
os.makedirs(scratch,exist_ok=True)
head=subprocess.run(['git','-C',here,'rev-parse','HEAD'],check=True,capture_output=True,text=True).stdout.strip()
if not os.path.isdir(tree):
    subprocess.run(['git','-C',here,'worktree','add','--detach',tree,head],check=True,capture_output=True)
else:
    subprocess.run(['git','-C',tree,'checkout','--detach',head],check=True,capture_output=True)   # the tree of an earlier run: the code of now
def places(name,file,old):
    return [(file,old)]+[(f,o) for f,o,_ in ALSO.get(name,[])]
if os.environ.get('CHECK'):
    bad=[n for n,f,o,w in bugs if any(open(os.path.join(tree,pf)).read().count(po)!=1 for pf,po in places(n,f,o))]
    print('every bug has its one place' if not bad else 'NOT ONE PLACE: %s'%bad); sys.exit(1 if bad else 0)
# A time limit: a planted bug can make a test wait for ever, and that is a failure of the test.
TESTS='timeout 1500 cargo test --release --no-fail-fast -p magpiedb --features test-next-format --target-dir %s %s -- --test-threads=4 2>&1'%(target,' '.join('--test '+t for t in TESTS_OF))
def run(): return subprocess.run(TESTS,shell=True,capture_output=True,text=True,cwd=tree)
clean=run()
assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug:\n'+clean.stdout[-3000:]
print('with no planted bug: every test passes (%d tests)'%len(re.findall(r'^test \S+ \.\.\. ok',clean.stdout,re.M)),flush=True)
out=[]
for name,file,old,new in bugs:
    if only and not any(o in name for o in only): continue
    changes=[(file,old,new)]+ALSO.get(name,[])
    saved={f:open(os.path.join(tree,f)).read() for f,_,_ in changes}
    if any(saved[f].count(o)!=1 for f,o,_ in changes): out.append((name,file,'NOT PLANTED',[])); print(out[-1],flush=True); continue
    now=dict(saved)
    for f,o,w in changes: now[f]=now[f].replace(o,w)
    for f in now: open(os.path.join(tree,f),'w').write(now[f])
    try: p=run()
    finally:
        for f in saved: open(os.path.join(tree,f),'w').write(saved[f])
    t=p.stdout
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',t,re.M)))
    err='does not compile' if 'error[' in t or 'error: could not compile' in t else ''
    if not err and not failed and p.returncode==124: failed=['(the run did not end in its time: a test waits for ever)']
    out.append((name, file, err or ('CAUGHT' if failed else 'NOT CAUGHT'), failed)); print(out[-1],flush=True)
# planted.json has a row for each bug of the list. A run of some bugs puts their rows in place of the old ones.
result=os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json')
rows={r['bug']:r for r in (json.load(open(result)) if only and os.path.exists(result) else [])}
rows.update({o[0]:{'bug':o[0],'file':o[1].split('/')[-1],'verdict':o[2],'tests_that_fail':o[3]} for o in out})
json.dump([rows[b[0]] for b in bugs if b[0] in rows],open(result,'w'),indent=1)
print(sum(o[2]=='CAUGHT' for o in out),'of',len(out),'caught')
