"""The 12 planted bugs of the review of gate 9b (review/pack-gate9b.md), each alone.

    python3 plant12.py <tree with the review tests> <target folder> <out.json>

The tests in memory of crates/s3/src/packs_tests.rs in the test format. A test whose name has `review::` is one of the
review, every other one is a test of the gate. CHECK=1: builds nothing, says if each bug has its one place.
"""
import subprocess, sys, re, json, os
P='crates/s3/src/packs.rs'; W='crates/s3/src/writer.rs'; Y='crates/s3/src/sync.rs'; R='crates/s3/src/reader.rs'; L='crates/s3/src/lib.rs'
OURS="let ours = if sub == packs::DIR { packs::is_ours(&name) || half_written(&name) }"
bugs=[
 ("R1 a pack name may have a fourth part", P, [(" && random && parts.next().is_none()", " && random")]),
 ("R2 every *.tmp in packs/ counts as a file of a pack job, and is deleted", P, [("name.ends_with(\".source.tmp\") || (name.starts_with(\"pack-\") && name.ends_with(\".tmp\"))", "name.ends_with(\".tmp\")")]),
 ("R3 a folder that a pack job left stays (only files are swept)", Y, [(OURS, "let ours = if sub == packs::DIR { e.file_type()?.is_file() && (packs::is_ours(&name) || half_written(&name)) }")]),
 ("R4 a download of a pack that stopped (.restoring) stays in packs/", Y, [(OURS, "let ours = if sub == packs::DIR { packs::is_ours(&name) }")]),
 ("R5 the cache of a reader names the blocks of a pack without its generation", R, [("        let cached = at.key.strip_prefix(\"seg/\").unwrap_or(&at.key).replace('/', \"_\");\n", "        let cached = at.key.strip_prefix(\"seg/\").unwrap_or(&at.key).replace('/', \"_\");\n        let cached = if name.starts_with(\"packs/\") { cached.rsplitn(3, '-').last().unwrap_or(&cached).to_string() } else { cached };\n")]),
 ("R6 the end of a pack is fetched again when a block of it is in the cache", R, [("while hi < self.len.div_ceil(bs) && !there(hi) {", "while hi < self.len.div_ceil(bs) {")]),
 ("R7 a pack is opened at its upload, not at its commit", W, [
    ("let opened = new.into_iter().filter_map(", "let opened = new.into_iter().filter(|n| !n.starts_with(\"packs/\")).filter_map("),
    ("            } else {\n                return Err(format!(\"{name}: named by commit", "            } else if let Ok(f) = File::open(magpiedb::internals::live_folder(&self.dir)?.join(name)) {\n                let size = f.metadata()?.len();\n                let at = FileAt { key: format!(\"seg/{}/{name}\", self.id), size, end: packs::end_of(&f, size) };\n                files.insert(name.clone(), at.clone());\n                todo.push((f, at));\n            } else {\n                return Err(format!(\"{name}: named by commit")]),
 ("R8 every file of a manifest has the field `end` (null)", L, [("    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub end: Option<u64>,", "    #[serde(default)]\n    pub end: Option<u64>,")]),
 ("R9 a pack that is in the bucket already loses its `end` in the next manifest", W, [("            if let Some(at) = known.get(name) {\n                files.insert(name.clone(), at.clone());", "            if let Some(at) = known.get(name) {\n                files.insert(name.clone(), FileAt { end: None, ..at.clone() });")]),
 ("R10 a folder has a pack when it has any generation of its id", Y, [("        let path = self.live.join(name);\n", "        let path = self.live.join(name);\n        if packs::is_name(name) {\n            let id = format!(\"{}-\", name.split('-').next().unwrap_or(name));\n            if std::fs::read_dir(self.live.join(packs::DIR)).into_iter().flatten().flatten().any(|e| format!(\"packs/{}\", e.file_name().to_string_lossy()).starts_with(&id)) {\n                return true;\n            }\n        }\n")]),
 ("R11 a download writes a pack under its final name", Y, [("let (to, tmp) = (live.join(place(name)), live.join(format!(\"{name}{PART}\")));", "let (to, tmp) = (live.join(place(name)), if name.starts_with(\"packs/\") { live.join(place(name)) } else { live.join(format!(\"{name}{PART}\")) });")]),
 ("R12 a download does not compare the length of a pack", Y, [("                if n != at.size {", "                if n != at.size && !at.key.contains(\"/packs/\") {")]),
]
tree,target,to=[os.path.abspath(a) for a in sys.argv[1:4]]; only=sys.argv[4:]
if os.environ.get('CHECK'):
    bad=[b[0] for b in bugs for old,_ in b[2] if open(os.path.join(tree,b[1])).read().count(old)!=1]
    print('every bug has its one place (%d bugs)'%len(bugs) if not bad else 'NOT ONE PLACE: %s'%bad); sys.exit(1 if bad else 0)
def run():
    return subprocess.run('timeout 900 cargo test --release --no-fail-fast -p magpie-s3 --target-dir %s --features magpiedb/test-next-format --lib -- packs_tests 2>&1'%target,shell=True,capture_output=True,text=True,cwd=tree,env=dict(os.environ,REVIEW_SEEDS='0..4'))
out=[]
for name,file,edits in bugs:
    if only and not any(o in name for o in only): continue
    path=os.path.join(tree,file); s=open(path).read(); t=s
    for old,new in edits:
        assert t.count(old)==1,(name,t.count(old)); t=t.replace(old,new)
    open(path,'w').write(t)
    try: p=run()
    finally: open(path,'w').write(s)
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',p.stdout,re.M)))
    gate=[f.split('::')[-1] for f in failed if 'review::' not in f]; mine=[f.split('::')[-1] for f in failed if 'review::' in f]
    built='test result:' in p.stdout or p.returncode==124
    state='NOT BUILT' if not built else 'caught by the gate' if gate else 'caught by the time limit' if p.returncode==124 and not mine else 'caught by a test of the review only' if mine else 'NOT CAUGHT'
    if not built: print(p.stdout[-2500:])
    out.append(dict(bug=name,file=file,result=state,testsOfTheGate=gate,testsOfTheReview=mine)); print(state,'|',name,'|',gate,'|',mine,flush=True)
    json.dump(dict(what='planted bugs of the review of gate 9b, each alone, tests in memory (bucket in memory, no MinIO)',bugs=out),open(to,'w'),indent=1)
