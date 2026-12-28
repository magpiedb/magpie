"""The planted bugs of gate 8 of the tight pack: packs made again, the purge, the drop of whole packs, an older
tokenizer (ANU-157; crates/core/docs/agent-pack-purge.md).

    python3 results/pack-gate8/plant.py <scratch folder> [a part of a name ..]

It makes a worktree of HEAD in the scratch folder, with a target folder of its own (docs/agents/lessons.md: never
plant in the tree you work in, and two checkouts never share a target folder). There it plants one bug at a time in
the code of gate 8, runs the four test files of the gate in a release build of the test format, every test to its end, and says
which tests fail. A bug that no test catches is NOT CAUGHT. It writes planted.json next to this file: with no name
every bug, with names the rows of those bugs in place of their old ones. First it runs the tests on the unchanged
copy: they must all pass. `CHECK=1`: it builds nothing, and says if the code of every bug is in its file once.
"""
import subprocess, sys, re, json, os
W='crates/core/src/pack/write.rs'; A='crates/core/src/store/pack_again.rs'; S='crates/core/src/store.rs'; D='crates/core/src/store/delete.rs'; J='crates/core/src/store/pack_job.rs'; F='crates/core/src/pack/format.rs'
bugs=[
 # pack/write.rs: a run that is made again (design 3.14)
 ("a dead row keeps its text in the new file", W, "            starts.push(if planted(41) { Some(0) } else { live(row) });", "            starts.push(live(row).or(Some(0)));"),
 ("a text that a dead row and two live rows shared is written twice", W, "                    if s != NONE && has.min(k) > link.1 && !planted(42) {", "                    if s != NONE && has.min(k) > link.1 && false {"),
 ("a dead row cuts one byte too many of the input before it", W, "                        vput(&mut head, before);\n", "                        vput(&mut head, before + 1);\n"),
 ("a live row above a dead row shares as many bytes as it shared with the dead one", W, "                    k = k.min(old[p as usize].1);\n                    if k <= link.1 {", "                    if k <= link.1 {"),
 ("the row before a dead row counts as empty for the cut", W, "            before = texts.input_len(row).ok_or_else(wrong)? as u64;", "            before = 0;"),
 # store/pack_again.rs: which packs (section 9)
 ("a row that an earlier round emptied counts as dead", A, "        let dead = rows.saturating_sub(alive).saturating_sub(u64::from(n.emptied));", "        let dead = rows.saturating_sub(alive);"),
 ("a pack with exactly a third of its rows dead is made again", A, "            Which::Rule => dead * 3 > rows || old_words,", "            Which::Rule => dead * 3 >= rows || old_words,"),
 ("a pack of an older tokenizer is not made again", A, "            Which::Rule => dead * 3 > rows || old_words,", "            Which::Rule => dead * 3 > rows && (old_words || !old_words),"),
 ("a pack with no live row is made again, not let go", A, "        if alive == 0 {\n            out.push((n, true));\n            continue;\n        }", "        if alive == 0 && n.id == u64::MAX {\n            out.push((n, true));\n            continue;\n        }"),
 ("the purge makes again only the packs of the rule of the background", A, "        let done = round(&front.pack, Which::EveryDead, shape())?;", "        let done = round(&front.pack, Which::Rule, shape())?;"),
 # store/pack_again.rs: the remake
 ("a deleted document counts as a live row of its pack", A, "        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {\n            if pack_of.first(doc) != Some(id) {", "        for doc in 0..seg.max_doc() {\n            if pack_of.first(doc) != Some(id) {"),
 ("the check of a pack that is made again is left out", A, "    check::check(&path, &folder, old.id, generation, rows as u32, &mut source).map_err(fault)?;", "    let _ = &mut source;"),
 ("the commit does not keep the count of the emptied rows", A, "crc: u32::from_le_bytes(tail[4..8].try_into().expect(\"4 bytes\")), emptied }))", "crc: u32::from_le_bytes(tail[4..8].try_into().expect(\"4 bytes\")), emptied: emptied * 0 }))"),
 # store/pack_again.rs: the commit
 ("the commit of a pack that is made again does not name the new generation", A, "            self.packs = new_set.named();\n            let committing", "            let committing"),
 ("the old file of a pack stays after the commit that does not name it", A, "        let not_removed = self.remove_packs(&gone).err().map(|e| e.to_string());", "        let not_removed: Option<String> = None;"),
 ("the old file of a pack goes before the commit that does not name it", A, "        step(26);\n", "        let _ = self.remove_packs(&gone);\n        step(26);\n"),
 ("the snapshot after the commit has the files of before", A, "        self.pack_set = new_set;\n        self.show();\n        step(29);", "        drop(new_set);\n        self.show();\n        step(29);"),
 ("a pack that a drop let go is put back by the round that made it again", A, "            let Some(at) = at else { continue };\n            gone.push(c.old.file.clone());", "            let Some(at) = at.or(Some(0)).filter(|_| !list.is_empty()) else { continue };\n            gone.push(c.old.file.clone());"),
 # the drop (section 9)
 ("a drop lets no pack go", S, "            self.packs.retain(|n| !gone.contains(n));\n", ""),
 ("a drop lets every pack go", A, "                if time.first(doc).is_none_or(|t| t >= cutoff) {\n                    stay.extend(pack_of.first(doc));\n                }", "                let _ = (time.first(doc), cutoff, &mut stay, &pack_of);"),
 ("a drop leaves the file of a pack that it let go", A, "        self.remove_packs(&files)?;\n        step(43);", "        let _ = &files;\n        step(43);"),
 ("a pack with a deleted document after the cutoff stays for it", A, "            for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {\n                // The drop takes", "            for doc in 0..seg.max_doc() {\n                // The drop takes"),
 # the purge and the job
 ("a purge does not wait for the job that runs", J, "            if INSIDE.get() {\n                return None;\n            }", "            if INSIDE.get() || !why.is_empty() {\n                return None;\n            }"),
 ("a purge does not make the packs again", D, "        #[cfg(feature = \"test-next-format\")]\n        self.purge_packs(&mut report)?;\n", ""),
 # an older tokenizer (3.12)
 ("the lists of a pack of an older tokenizer are used", F, "        self.tokenizer != TOKENIZER\n", "        self.tokenizer > TOKENIZER\n"),
 # the status
 ("the status counts an emptied row as dead", J, "            out.rows_dead += rows - alive - emptied;", "            out.rows_dead += rows - alive;"),
]
TESTS_OF=['pack_again','pack_purge','pack_purge_stops','pack_purge_race']
here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]
tree=os.path.join(scratch,'tree'); target=os.path.join(scratch,'target')
os.makedirs(scratch,exist_ok=True)
head=subprocess.run(['git','-C',here,'rev-parse','HEAD'],check=True,capture_output=True,text=True).stdout.strip()
if not os.path.isdir(tree):
    subprocess.run(['git','-C',here,'worktree','add','--detach',tree,head],check=True,capture_output=True)
else:
    subprocess.run(['git','-C',tree,'checkout','--detach',head],check=True,capture_output=True)   # the tree of an earlier run: the code of now
if os.environ.get('CHECK'):
    bad=[n for n,f,o,w in bugs if open(os.path.join(tree,f)).read().count(o)!=1]
    print('every bug has its one place' if not bad else 'NOT ONE PLACE: %s'%bad); sys.exit(1 if bad else 0)
# The four test files of the gate, the race with 4 seeds. (Not the model test and not the tests of gate 5: their
# binaries take long to build for each bug.) A time limit: a planted bug can make a test wait for ever, and that is
# a failure of the test.
NAMES=''
TESTS='PACK_RACE_SEEDS=0..4 timeout 1500 cargo test --release --no-fail-fast -p magpiedb --features test-next-format --target-dir %s %s -- --test-threads=4 %s 2>&1'%(target,' '.join('--test '+t for t in TESTS_OF),NAMES)
def run(): return subprocess.run(TESTS,shell=True,capture_output=True,text=True,cwd=tree)
clean=run()
assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug:\n'+clean.stdout[-3000:]
print('with no planted bug: every test passes (%d tests)'%len(re.findall(r'^test \S+ \.\.\. ok',clean.stdout,re.M)),flush=True)
out=[]
for name,file,old,new in bugs:
    if only and not any(o in name for o in only): continue
    path=os.path.join(tree,file); s=open(path).read()
    if s.count(old)!=1: out.append((name,file,'NOT PLANTED: %d places'%s.count(old),[])); print(out[-1],flush=True); continue
    open(path,'w').write(s.replace(old,new))
    try: p=run()
    finally: open(path,'w').write(s)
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
