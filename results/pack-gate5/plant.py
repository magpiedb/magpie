"""The planted bugs of gate 5 of the tight pack: the job and the publish (ANU-157; crates/core/docs/agent-pack-job.md).

    python3 results/pack-gate5/plant.py <scratch folder> [a part of a name ..]

It makes a worktree of HEAD in the scratch folder, with a target folder of its own (docs/agents/lessons.md: never
plant in the tree you work in, and two checkouts never share a target folder). There it plants one bug at a time in
the code of gate 5, runs the tests of the gate in a release build of the test format, every test to its end, and says
which tests fail. A bug that no test catches is NOT CAUGHT. It writes planted.json next to this file: with no name
every bug, with names the rows of those bugs in place of their old ones. First it runs the tests on the unchanged
copy: they must all pass. `CHECK=1`: it builds nothing, and says if the code of every bug is in its file once.
"""
import subprocess, sys, re, json, os
U='crates/core/src/store/publish.rs'; J='crates/core/src/store/pack_job.rs'; S='crates/core/src/store.rs'; D='crates/core/src/store/delete.rs'; B='crates/core/src/bulk.rs'
bugs=[
 # store/publish.rs: the touched rule (5.2)
 ("a write to a candidate does not cancel the job", U, "            if hit {\n                w.cancel(|| format!(\"{what} trace {id:?}, a candidate of the job\"));", "            if hit && false {\n                w.cancel(|| format!(\"{what} trace {id:?}, a candidate of the job\"));"),
 ("a delete of a candidate trace does not cancel the job", S, "                #[cfg(feature = \"test-next-format\")]\n                self.pack_touch_id(&trace_id);\n", ""),
 ("a delete of traces that takes a candidate does not cancel the job", D, "        #[cfg(feature = \"test-next-format\")]\n        self.pack_touch_nums(&nums);\n", ""),
 ("a drop by time does not cancel the job", S, "        #[cfg(feature = \"test-next-format\")]\n        self.pack_cancel(\"a drop of old spans\");\n", ""),
 ("a purge does not cancel the job", D, "            #[cfg(feature = \"test-next-format\")]\n            self.pack_cancel(\"a purge of deleted spans\");\n", ""),
 ("a rebuild of an hour does not cancel the job", S, "            #[cfg(feature = \"test-next-format\")]\n            self.pack_touch(self.pending[&trace_id].num, &trace_id, \"a rebuild of an hour of\");\n", ""),
 ("the watch takes a candidate with a write that waits for a commit", U, "            if lately || self.pending.contains_key(&id) {", "            if lately {"),
 ("the watch takes a candidate with a write in the quiet time", U, "            if lately || self.pending.contains_key(&id) {", "            if self.pending.contains_key(&id) && (lately || !lately) {"),
 ("the writer watches the candidates of a snapshot that is not the last", U, "            return Watched::Stale;", "            let _ = shown;"),
 # store/publish.rs: the swap (5.4)
 ("the publish does not look if a candidate was touched", U, "        if let Some(why) = watch.cancelled() {\n            return Ok(Outcome::Cancelled(why));\n        }", "        let _ = watch.cancelled();"),
 ("the publish does not commit first what waits", U, "        if self.dirty {\n            self.packer.swaps[1].fetch_add(1, Relaxed);\n            self.commit().map_err(after)?;\n        }", "        if false {\n            self.commit().map_err(after)?;\n        }"),
 ("the delete of the swap takes the packed documents of the traces too", U, "Box::new(packs::Unpacked(Box::new(ByNum::new(nums.clone(), true))))", "Box::new(ByNum::new(nums.clone(), true))"),
 ("the delete of the swap takes the traces that are not in the pack", U, "ByNum::new(nums.clone(), true)", "ByNum::new(nums.clone(), false)"),
 ("the swap leaves out the ready segment", U, "        self.bulk.add_ready(&self.index, segment).map_err(after)?;", "        drop(segment);"),
 ("the swap leaves the tables of the packed traces in the cache", U, "        self.cache.forget_nums(&nums);", "        let _ = &nums;"),
 ("the commit of the swap does not name the pack", U, "            self.packs = new_set.named();\n", ""),
 ("the next pack takes the id of the pack before", U, "            self.next_pack = named.id + 1;", "            self.next_pack = named.id;"),
 ("the snapshot after the swap has the packs of before", U, "        self.pack_set = new_set;\n        self.show();", "        drop(new_set);\n        self.show();"),
 # the clean-up at the open (5.5)
 ("the open leaves the files of packs/ that no commit names", U, "        if named.iter().any(|n| name == n.file.as_str()) {", "        if !name.is_empty() {"),
 ("the open removes the pack that the commit names", U, "        if named.iter().any(|n| name == n.file.as_str()) {", "        if name.is_empty() {"),
 ("the open does not clean packs/", S, "            if fields.pk.is_some() {\n                publish::clean_packs(&path, &packs)?;\n            }", "            let _ = publish::clean_packs;"),
 # bulk.rs: the old delete (5.4, the trap)
 ("a ready segment is no group of its own: an old delete reaches it", B, "        self.born.lock().unwrap().insert(segment.id(), self.groups);\n        w.add_segment(segment)?;", "        w.add_segment(segment)?;"),
 ("a store with packs pushes plain deletes", S, ".wrap_always(fields.pk.is_some())", ".wrap_always(false)"),
 # store/pack_job.rs: the candidates (5.1)
 ("a trace with a span after the cutoff is a candidate", J, "                if let Some(n) = num.first(doc) {\n                    found.remove(&n);\n                }", "                let _ = num.first(doc);"),
 ("a packed document is read and packed again", J, "            if t < plan.cutoff && !packed.as_ref().is_some_and(|rows| rows.first(doc).is_some()) {", "            if t < plan.cutoff && packed.as_ref().is_none_or(|_| true) {"),
 ("the candidates are not the oldest first", J, "    list.sort_unstable_by_key(|(first, num, _)| (*first, *num));", "    list.sort_unstable_by_key(|(first, num, _)| (std::cmp::Reverse(*first), *num));"),
 ("a trace over a limit is read again by every job", J, "            ctx.skip.lock().unwrap().insert(c.num, c.docs.len());", "            let _ = &ctx.skip;"),
 ("a pack is never closed", J, "        full = writer.new_text() >= plan.close_at;", "        full = false;"),
 ("a pack under the least size is made", J, "    if writer.new_text() < plan.min_new {", "    if writer.new_text() < plan.min_new && false {"),
 ("a job starts with no room on the volume", J, "    if let Some((free, min)) = ctx.space.low(pending(&ctx.shared)) {", "    if let Some((free, min)) = ctx.space.low(pending(&ctx.shared)).filter(|_| false) {"),
 # store/pack_job.rs: the read (6.2, steps 1 and 2)
 ("the job reads the own pieces of a text only", J, "            let whole = match texts.whole(seg, a.doc_id, d) {", "            let whole = match Ok::<TantivyDocument, Error>(d) {"),
 ("a document that cannot be read is left out of its trace, and the trace is packed", J, "                Err(e) => {\n                    not = Some((false, e.to_string()));\n                    break;\n                }", "                Err(_) => continue,"),
 ("the row of a text is the row of the output alone", J, "            if let Some(over) = writer.row(&input, &output, *started_at).map_err(fault)? {", "            if let Some(over) = writer.row(\"\", &output, *started_at).map_err(fault)? {"),
 # store/pack_job.rs: the documents and the check (5.3)
 ("two documents of a trace get the row of each other", J, "        by_row.sort_unstable_by_key(|(row, ..)| *row);", "        by_row.sort_unstable_by_key(|(row, ..)| *row);\n        if by_row.len() > 1 {\n            let n = by_row.len();\n            let (a, b) = (by_row[0].0, by_row[n - 1].0);\n            (by_row[0].0, by_row[n - 1].0) = (b, a);\n        }"),
 ("the document of a packed span has the pack id of the pack before", J, "                _ => document.add_u64(pk_pack, id),", "                _ => document.add_u64(pk_pack, id.saturating_sub(1)),"),
 ("the check of the file is left out (5.3, steps 1 to 5)", J, "    check::check(&path, &folder, id, 0, made.rows, &mut source).map_err(fault)?;", "    let _ = &mut source;"),
 ("the check of the documents is left out (5.3, step 6)", J, "    if !(1..=9).contains(&wrong) {\n        check_segment(", "    if false {\n        check_segment("),
 ("step 6 takes two documents that name one row", J, "        if std::mem::replace(&mut named[row as usize], true) {", "        if std::mem::replace(&mut named[row as usize], true) && false {"),
 ("step 6 does not compare the facts of a document with its source", J, "        if facts.of(&seg, doc, &d, true).map_err(|e| differs(e.to_string()))? != source.facts {", "        if facts.of(&seg, doc, &d, true).map_err(|e| differs(e.to_string()))? != source.facts && false {"),
 ("step 6 takes a document of another pack", J, "            ([pack], [row]) if *pack == id => *row,", "            ([_], [row]) => *row,"),
 ("step 6 does not look for words of a text in the new segment", J, "        if words != 0 {", "        if words != 0 && false {"),
 ("step 6 does not look for pieces in the new segment", J, "        if values != 0 {", "        if values != 0 && false {"),
 ("step 6 leaves the columns out of the facts", J, "            if !text.is_empty() {\n                put(name.as_bytes());\n                put(text.as_bytes());\n            }", "            let _ = name;"),
 # store/pack_job.rs: the end of a job
 ("a job that does not publish leaves its files in packs/", J, "            let _ = fs::remove_file(path);", "            let _ = path;"),
 ("a job that has ended keeps the watch of the writer", J, "        self.watch.done.store(true, Relaxed);\n        for path in", "        for path in"),
 ("the status counts a dead row as live", J, "            let alive = live.get(&n.id).copied().unwrap_or(0).min(rows);", "            let alive = rows;"),
 ("the status does not count a job that was cancelled", J, "        Outcome::Cancelled(_) => st.jobs_cancelled += 1,", "        Outcome::Cancelled(_) => {}"),
]
TESTS_OF=['pack_job','pack_job_check','pack_job_stops','pack_job_race','pack_docs','pack_rule']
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
# The unit test of the guard of the old delete is in the library (bulk.rs): `--lib` with its name. A time limit: a
# planted bug can make a test wait for ever, and that is a failure of the test.
TESTS='PACK_RACE_SEEDS=0..4 timeout 1500 cargo test --release --no-fail-fast -p magpiedb --features test-next-format --target-dir %s --lib %s -- --test-threads=4 a_ready_segment_ every_ a_ step_ the_ only_ an_ writes_ another_ 2>&1'%(target,' '.join('--test '+t for t in TESTS_OF))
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
