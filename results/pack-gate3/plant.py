"""The planted bugs of gate 3 of the tight pack: reading documents (ANU-157; crates/core/docs/agent-pack-docs.md).

    python3 results/pack-gate3/plant.py <scratch folder> [a part of a name ..]

It makes a worktree of HEAD in the scratch folder, with a target folder of its own (docs/agents/lessons.md: never
plant in the tree you work in, and two checkouts never share a target folder). There it plants one bug at a time in
the code of gate 3, runs the tests of the gate in a release build of the test format, every test to its end, and says
which tests fail (`--test pack_docs --test pack_rule`). A bug that no test catches is NOT CAUGHT. It writes
planted.json next to this file: with no name every bug, with names the rows of those bugs in place of their old ones.
First it runs the tests on the unchanged copy: they must all pass.
"""
import subprocess, sys, re, json, os
O='crates/core/src/owners.rs'; P='crates/core/src/packs.rs'; S='crates/core/src/store.rs'; U='crates/core/src/store/publish.rs'; Q='crates/core/src/query.rs'
bugs=[
 # owners.rs: a reader of a packed span
 ("whole() does not look for a pack: a packed span has no text", O, "        if let Some(at) = self.packed(seg, doc)? {\n            let texts = self.packed_texts(&d, at)?;\n            return Ok(with_texts(", "        if let Some(at) = self.packed(seg, doc)?.filter(|_| false) {\n            let texts = self.packed_texts(&d, at)?;\n            return Ok(with_texts("),
 ("a preview of a packed span is its output for its input", O, "            let mut text = if which == 0 { input } else { output };", "            let mut text = if which == 1 { input } else { output };"),
 ("a preview of a packed span is not cut to its length", O, "            if let Some((cut, _)) = text.char_indices().nth(n) {\n                text.truncate(cut);\n            }\n            return Ok(text);", "            return Ok(text);"),
 ("get_trace does not read a packed span in its second step", O, "            return Ok(true); // read with `whole`: it needs no piece of another document", "            return Ok(false);"),
 ("apart() does not know a packed span", O, "        Ok(self.packed(seg, doc)?.is_some() || self.pointed(seg, doc)?.contains(&true))", "        Ok(self.pointed(seg, doc)?.contains(&true))"),
 ("the row of a document is read one too high", O, "            (Some(pack), Some(row)) => Ok(Some((pack, row))),", "            (Some(pack), Some(row)) => Ok(Some((pack, row + 1))),"),
 ("a packed document with a text of its own is read", O, "        if d.get_first(fs.input).is_some() || d.get_first(fs.output).is_some() {", "        if false {"),
 # packs.rs: the packs of a snapshot
 ("the kept frame is told by its number alone, not by its pack", P, "        if !kept.as_ref().is_some_and(|k| (k.id, k.frame) == (id, frame)) {", "        if !kept.as_ref().is_some_and(|k| k.frame == frame) {"),
 ("the kept frame is told by its pack alone, not by its number", P, "        if !kept.as_ref().is_some_and(|k| (k.id, k.frame) == (id, frame)) {", "        if !kept.as_ref().is_some_and(|k| k.id == id) {"),
 ("the output of a row is the output of the row before", P, "        let output = match (texts.input(row, &mut input), texts.output(row)) {", "        let output = match (texts.input(row, &mut input), texts.output(row.max(texts.rows().start + 1) - 1)) {"),
 ("a pack file of another length opens", P, "            if open.file.len() as u64 != n.len || n.len < TAIL as u64 {", "            if n.len < TAIL as u64 {"),
 ("the footer of a pack is not compared with the commit", P, "        if crc != self.named.crc {", "        if false {"),
 ("a lost pack file is left out of the snapshot", P, "                OpenReadError::FileDoesNotExist(_) => Error::Io(std_io_not_found", "x"),
 ("the delete of unpacked documents takes packed ones too", P, "        if rows.values.num_vals() == 0 {\n            return Ok(inner);\n        }", "        if rows.values.num_vals() < u32::MAX {\n            return Ok(inner);\n        }"),
 ("a fault of a pack that is not UTF-8 gives the bytes as they are", P, "String::from_utf8(input).map_err(|_| utf8(\"input\"))?", "String::from_utf8_lossy(&input).into_owned()"),
 # store.rs: the payload, the snapshot, the rebuild
 ("a normal commit does not carry the pack list on", S, "            prepared.set_payload(&span_payload);", "            prepared.set_payload(&payload);"),
 ("a writer that opens does not read the pack list", S, "            Some(p) => payload_packs(&p, &path.display().to_string())?,\n            None => (Vec::new(), 0),", "            Some(p) => { let _ = payload_packs(&p, &path.display().to_string())?; (Vec::new(), 0) }\n            None => (Vec::new(), 0),"),
 ("a reader that follows keeps the packs of its first commit", S, "        let packs = crate::packs::Set::open(&self.dirs[0], &named_packs(&metas[0], &self.what)?, &before)?;", "        let packs = before.clone();"),
 ("the rebuild of an hour copies its packed spans too", S, "                        if !seg.is_deleted(doc) && !packed.as_ref().is_some_and(|rows| rows.first(doc).is_some()) {", "                        if !seg.is_deleted(doc) {"),
 ("the rebuild of an hour deletes its packed spans", S, "            self.bulk.delete_now(&self.index, if fs.pk.is_some() { Box::new(crate::packs::Unpacked(gone)) } else { gone })?;", "            self.bulk.delete_now(&self.index, gone)?;"),
 ("an old preview that a commit needs is read with no packs", S, "stored_texts(&self.reader.searcher(), &self.pack_set, &self.fields,", "stored_texts(&self.reader.searcher(), &crate::packs::Set::none(), &self.fields,"),
 ("the document of a packed span keeps its input", S, "    let text = [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]];", "    let text = [fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]];"),
 ("the document of a packed span keeps its stored preview", S, "    let text = [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]];", "    let text = [fs.input, fs.output, fs.r_end[0], fs.r_end[1]];"),
 # store/publish.rs: the test-only publish
 ("the publish reads the own pieces of a text only", U, "    let d = texts.whole(s.segment_reader(a.segment_ord), a.doc_id, s.doc(a)?)?;", "    let d: TantivyDocument = s.doc(a)?;\n    let _ = &texts;"),
 ("the publish gives two documents the row of each other", U, "        rows_of.sort_unstable_by_key(|(_, row, _)| *row);", "        rows_of.sort_unstable_by_key(|(_, row, _)| *row);\n        if rows_of.len() > 1 {\n            let n = rows_of.len();\n            (rows_of[0].0, rows_of[n - 1].0) = (rows_of[n - 1].0, rows_of[0].0);\n        }"),
 ("the publish leaves the tables of the packed traces in the cache", U, "        self.cache.forget_nums(&nums);", "        let _ = &nums;"),
 ("the publish deletes the packed documents of older packs too", U, "Box::new(packs::Unpacked(Box::new(gone)))", "Box::new(gone)"),
 ("the publish writes the pack id of the pack before into its documents", U, "            new.add_u64(pk_pack, id);", "            new.add_u64(pk_pack, id.saturating_sub(1));"),
 # packs.rs: rule I4 itself (tests/pack_rule.rs writes documents against the rule)
 ("rule I4 does not look for a stored text of a packed document", P, "                if d.get_first(*field).is_some() {", "                if false && d.get_first(*field).is_some() {"),
 ("rule I4 takes two documents that name one row", P, "            if !named.insert((pack, row)) {", "            named.insert((pack, row));\n            if false {"),
 ("rule I4 takes a row after the last one of its pack", P, "            if row >= rows {", "            if false && row >= rows {"),
 ("rule I4 takes a document with one of its two numbers", P, "                ([], []) => continue,", "                ([], []) | ([], [_]) => continue,"),
 ("rule I4 does not read the word lists", P, "                    if packed_here.contains(&doc) {", "                    if false && packed_here.contains(&doc) {"),
 ("rule I4 does not read the columns of pieces", P, "                if ff.u64(name)?.values_for_doc(doc).next().is_some() {", "                if false && ff.u64(name)?.values_for_doc(doc).next().is_some() {"),
 # query.rs: a reader that got no packs
 ("the previews of a page of spans are read with no packs", Q, "CALL_CACHE, self.owner_counts.clone(), packs);\n            for (addr, i) in by_addr {", "CALL_CACHE, self.owner_counts.clone(), Set::none());\n            let _ = &packs;\n            for (addr, i) in by_addr {"),
 ("the copy order of a list of spans is read with no packs", Q, "CALL_CACHE, counts.clone(), packs.clone());\n                    let docs = run", "CALL_CACHE, counts.clone(), Set::none());\n                    let _ = &packs;\n                    let docs = run"),
]
# (The bug "a lost pack file is left out" needs more than one replacement of a line: made below.)
LOST_OLD = """            let file = dir.get_file_handle(&n.path()).map_err(|e| match e {"""
LOST_NEW = """            if matches!(dir.get_file_handle(&n.path()), Err(OpenReadError::FileDoesNotExist(_))) {
                continue;
            }
            let file = dir.get_file_handle(&n.path()).map_err(|e| match e {"""
bugs=[(n,f,LOST_OLD,LOST_NEW) if n=="a lost pack file is left out of the snapshot" else (n,f,o,w) for n,f,o,w in bugs]

here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]
tree=os.path.join(scratch,'tree'); target=os.path.join(scratch,'target')
os.makedirs(scratch,exist_ok=True)
head=subprocess.run(['git','-C',here,'rev-parse','HEAD'],check=True,capture_output=True,text=True).stdout.strip()
if not os.path.isdir(tree):
    subprocess.run(['git','-C',here,'worktree','add','--detach',tree,head],check=True,capture_output=True)
else:
    subprocess.run(['git','-C',tree,'checkout','--detach',head],check=True,capture_output=True)   # the tree of an earlier run: the code of now
TESTS='cargo test --release --no-fail-fast -p magpiedb --features test-next-format --target-dir %s --test pack_docs --test pack_rule -- --test-threads=4 2>&1'%target
def run(): return subprocess.run(TESTS,shell=True,capture_output=True,text=True,cwd=tree)
if os.environ.get('CHECK'):
    bad=[n for n,f,o,w in bugs if open(os.path.join(tree,f)).read().count(o)!=1]
    print('every bug has its one place' if not bad else 'NOT ONE PLACE: %s'%bad); sys.exit(1 if bad else 0)
clean=run()
assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug:\n'+clean.stdout[-3000:]
print('with no planted bug: every test passes',flush=True)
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
    out.append((name, file, err or ('CAUGHT' if failed else 'NOT CAUGHT'), failed)); print(out[-1],flush=True)
# planted.json has a row for each bug of the list. A run of some bugs puts their rows in place of the old ones.
result=os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json')
rows={r['bug']:r for r in (json.load(open(result)) if only and os.path.exists(result) else [])}
rows.update({o[0]:{'bug':o[0],'file':o[1].split('/')[-1],'verdict':o[2],'tests_that_fail':o[3]} for o in out})
json.dump([rows[b[0]] for b in bugs if b[0] in rows],open(result,'w'),indent=1)
print(sum(o[2]=='CAUGHT' for o in out),'of',len(out),'caught')
