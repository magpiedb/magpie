"""The planted bugs of gate 9b of the tight pack: the packs of a store in a bucket (ANU-157;
crates/s3/docs/agent-pack-bucket.md).

    python3 results/pack-gate9b/plant.py <scratch folder> [a part of a name ..]

As results/pack-gate8/plant.py: a worktree of HEAD in the scratch folder with a target folder of its own; one bug at a
time in crates/s3; the tests of crates/s3/src/packs_tests.rs in the test format (a bucket in memory, no MinIO). A bug of
the mode `normal` runs the test of the names in a normal build. A bug that no test catches is NOT CAUGHT. It writes
planted.json next to this file. First the tests run on the unchanged copy: they must pass. `CHECK=1`: it builds nothing,
and says if the code of every bug is in its file once.
"""
import subprocess, sys, re, json, os
P='crates/s3/src/packs.rs'; W='crates/s3/src/writer.rs'; Y='crates/s3/src/sync.rs'; R='crates/s3/src/reader.rs'; L='crates/s3/src/lib.rs'
bugs=[
 # part 1: names
 ("a name in packs/ may hold a folder", P, "name.strip_prefix(DIR).is_some_and(is_file)", "name.starts_with(DIR) && name.ends_with(\".pack\")"),
 ("a number of a pack name may be written in another way", P, "filter(|v| *v <= most && v.to_string() == n)", "filter(|v| *v <= most)"),
 ("the 16 digits of a pack name may be capitals", P, "matches!(b, b'0'..=b'9' | b'a'..=b'f')", "b.is_ascii_hexdigit()"),
 ("a generation over 32 bits is a pack name", P, "number(generation, u32::MAX.into())", "number(generation, u64::MAX)"),
 ("a normal build takes the name of a pack", P, "magpiedb::testing::NEXT_FORMAT && name", "name", "normal"),
 # part 2: upload
 ("the packs of a commit do not go up", W, "    let packs = cp.pack_files()?;", "    let packs = Vec::new();"),
 ("every file of packs/ goes up", W, "        // What the store does not need any more is forgotten:", "        for e in std::fs::read_dir(self.dir.join(\"packs\")).into_iter().flatten().flatten().filter(|e| e.path().is_file()) {\n            let name = format!(\"packs/{}\", e.file_name().to_string_lossy());\n            if !files.contains_key(&name) {\n                todo.push((File::open(e.path())?, FileAt { key: format!(\"seg/{}/{name}\", self.id), size: e.metadata()?.len(), end: None }));\n            }\n        }\n        // What the store does not need any more is forgotten:"),
 ("the manifest does not say where the end of a pack begins", W, "if packs::is_name(name) { packs::end_of(f, size) } else { None }", "None"),
 ("a pack counts as uploaded when an older generation of its id is", W, "            if let Some(at) = known.get(name) {", "            let same_id = |k: &&String| name.starts_with(\"packs/\") && k.split('-').next() == name.split('-').next();\n            if let Some(at) = known.get(name).or_else(|| known.keys().find(same_id).and_then(|k| known.get(k))) {"),
 # part 2: download
 ("a pack in a folder is asked for its end as a segment file", Y, "if packs::is_name(name) { packs::file_ok(&path, self.read_all) } else { internals::file_ok(&path, self.read_all) }", "internals::file_ok(&path, self.read_all)"),
 ("a pack in a folder is taken by its size alone", Y, "if packs::is_name(name) { packs::file_ok(&path, self.read_all) }", "if packs::is_name(name) { true }"),
 ("`check_bytes` does not read a pack", P, "        Ok(foot) if read_all =>", "        Ok(foot) if read_all && foot.rows == u32::MAX =>"),
 ("the packs of the old state go before the switch", Y, "    let mut deleted = folder.sweep(|n| old.contains(n) || m.files.contains_key(n))?;", "    let mut deleted = folder.sweep(|n| (old.contains(n) && !n.starts_with(\"packs/\")) || m.files.contains_key(n))?;"),
 ("the old packs stay in a folder that caught up", Y, "    for sub in [\"\", \"traces/\", packs::DIR] {", "    for sub in [\"\", \"traces/\"] {"),
 ("what a stopped pack job left stays in the folder", P, "    is_file(name) || in_work(name)", "    is_file(name)"),
 ("a download does not make the folder of the packs", Y, "            std::fs::create_dir_all(self.live.join(packs::DIR))?;", ""),
 ("Tantivy's list of files names the packs", Y, "if sub.is_empty() { (!n.contains('/')).then_some(n.as_str()) }", "if sub.is_empty() { (!n.starts_with(\"traces/\")).then_some(n.as_str()) }"),
 # part 3: the reader
 ("the reader does not know the end of a pack", R, "at.size.saturating_sub(at.end.unwrap_or(0))", "at.size"),
 ("the open of a pack reads all of it", R, "at.size.saturating_sub(at.end.unwrap_or(0))", "at.size.saturating_sub(at.end.map_or(0, |_| at.size))"),
 ("a block of the end is kept under the number of another block", R, "                let b = lo + k as u64;", "                let b = first + (i + k) as u64;"),
 ("the end of a pack is one part too short", P, "format::KEY_PAGES, format::BLOCKS]", "format::BLOCKS]"),
 # part 4: the cleanup
 ("the cleanup never takes a pack", W, "filter(|o| o.modified_ms < cutoff && !needed.contains(o.key.as_str()))", "filter(|o| o.modified_ms < cutoff && !needed.contains(o.key.as_str()) && !o.key.contains(\"/packs/\"))"),
 ("the cleanup keeps only the packs of the newest manifest", W, "        let old_manifests: Vec<String>", "        let now: HashSet<&str> = self.last.iter().flat_map(|m| m.files.values()).map(|at| at.key.as_str()).collect();\n        needed.retain(|k| !k.contains(\"/packs/\") || now.contains(k));\n        let old_manifests: Vec<String>"),
 # part 5: the order
 ("the packs go up after the manifest that names them", W, "        let mut todo = Some(todo);\n", "        let (late, todo): (Vec<_>, Vec<_>) = todo.into_iter().partition(|(_, at)| at.key.contains(\"/packs/\"));\n        let mut todo = Some(todo);\n", "", ("        let (stored, point) = self.put(m, *point)?;\n", "        let (stored, point) = self.put(m, *point)?;\n        self.put_files(late)?;\n")),
]
here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]
tree=os.path.join(scratch,'tree'); target=os.path.join(scratch,'target')
os.makedirs(scratch,exist_ok=True)
head=subprocess.run(['git','-C',here,'rev-parse','HEAD'],check=True,capture_output=True,text=True).stdout.strip()
if not os.path.isdir(tree):
    subprocess.run(['git','-C',here,'worktree','add','--detach',tree,head],check=True,capture_output=True)
else:
    subprocess.run(['git','-C',tree,'checkout','--force','--detach',head],check=True,capture_output=True)   # a run that was stopped leaves its bug
def edits(b): return [(b[2],b[3])]+([b[5]] if len(b)>5 else [])
if os.environ.get('CHECK'):
    bad=[b[0] for b in bugs for old,_ in edits(b) if open(os.path.join(tree,b[1])).read().count(old)!=1]
    print('every bug has its one place (%d bugs)'%len(bugs) if not bad else 'NOT ONE PLACE: %s'%bad); sys.exit(1 if bad else 0)
def run(mode):
    test='--features magpiedb/test-next-format --lib -- packs_tests' if mode!='normal' else '--lib -- packs_tests::a_manifest_names'
    folder=target if mode!='normal' else target+'-normal'
    # A time limit: a bug can make a test wait for ever, and that is a failure of the test.
    return subprocess.run('timeout 600 cargo test --release --no-fail-fast -p magpie-s3 --target-dir %s %s 2>&1'%(folder,test),shell=True,capture_output=True,text=True,cwd=tree)
for mode in sorted({(b[4:5] or ('',))[0] for b in bugs if not only or any(o in b[0] for o in only)}):
    clean=run(mode)
    assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug:\n'+clean.stdout[-3000:]
    print('no planted bug, %s build: %d tests pass'%(mode or 'test format',len(re.findall(r'^test \S+ \.\.\. ok',clean.stdout,re.M))),flush=True)
out=[]
for b in bugs:
    name,file=b[0],b[1]
    if only and not any(o in name for o in only): continue
    path=os.path.join(tree,file); s=open(path).read(); t=s
    for old,new in edits(b):
        assert t.count(old)==1,(name,t.count(old)); t=t.replace(old,new)
    open(path,'w').write(t)
    try: p=run((b[4:5] or ('',))[0])
    finally: open(path,'w').write(s)
    failed=sorted(set(re.findall(r'^test (?:\S+::)?(\S+) \.\.\. FAILED',p.stdout,re.M)))
    built='test result:' in p.stdout or p.returncode==124
    state=('NOT BUILT' if not built else 'caught' if failed else 'caught by the time limit' if p.returncode==124 else 'NOT CAUGHT')
    if not built: print(p.stdout[-2500:])
    out.append(dict(bug=name,file=file,result=state,tests=failed)); print(state,'|',name,'|',failed,flush=True)
to=os.path.join(here,'results/pack-gate9b/planted.json')
if only and os.path.exists(to):
    new={o['bug']:o for o in out}; old=json.load(open(to))['bugs']
    out=[new.pop(o['bug'],o) for o in old]+list(new.values())
json.dump(dict(what='planted bugs of gate 9b, each alone (results/pack-gate9b/plant.py)',commit=head,caught=sum(o['result'].startswith('caught') for o in out),of=len(out),bugs=out),open(to,'w'),indent=1)
print('%d of %d caught'%(sum(o['result'].startswith('caught') for o in out),len(out)))
