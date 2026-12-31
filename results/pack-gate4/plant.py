"""The planted bugs of gate 4 of the tight pack: pages (ANU-157; crates/core/docs/agent-pack-pages.md).

    python3 results/pack-gate4/plant.py <scratch folder> [a part of a name ..]

It makes WORKERS worktrees of HEAD in the scratch folder, each with a target folder of its own (docs/agents/lessons.md:
never plant in the tree you work in, and two checkouts never share a target folder). Each worker plants one bug at a
time in the code of gate 4, runs `tests/pack_pages.rs` in a release build of the test format, and says which tests
fail. When none does, it runs `tests/pack_rule.rs` and 6 seeds of `tests/pack_docs.rs` too. A bug that no test catches is NOT CAUGHT. It writes
planted.json next to this file; with names, only the rows of those bugs change. First every worker runs the tests on
its unchanged copy: they must all pass.
"""
import json, os, re, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
from queue import Queue
O='crates/core/src/owners.rs'; P='crates/core/src/packs.rs'; Q='crates/core/src/query.rs'; E='crates/core/src/export.rs'; D='crates/core/src/diff.rs'
WORKERS=2
bugs=[
 # packs.rs: the frames that a reader keeps
 ("a kept frame is told by its number alone, not by its pack", P, "        let key = (open.named.id, frame);", "        let key = (0, frame);"),
 ("no kept frame ever goes", P, "            while self.held.saturating_add(need) > self.limit {", "            while false && self.held.saturating_add(need) > self.limit {"),
 ("room is made after the next frame is read, not before", P, "            let need = pack.frame_memory(frame);", "            let need = 0 * pack.frame_memory(frame);"),
 ("the frame used last goes first", P, "self.used.pop_first()", "self.used.pop_last()"),
 ("a use of a kept frame does not count: the one read first goes first", P, "            self.used.remove(&k.at);\n            k.at = self.tick;\n", "            self.tick = k.at;\n"),
 ("the bytes of a frame that goes are still counted", P, "                self.held -= self.kept.remove(&oldest).map_or(0, |k| k.texts.memory());", "                self.kept.remove(&oldest);"),
 ("no frame is kept", P, "        Frames { limit, held: 0,", "        Frames { limit: limit * 0, held: 0,"),
 ("the export keeps as few frames as a call", P, "pub(crate) const EXPORT_FRAMES: usize = 32 << 20;", "pub(crate) const EXPORT_FRAMES: usize = CALL_FRAMES;"),
 # packs.rs: the start of a text
 ("the start of an input leaves out the shared part", P, "            need = keep;\n        }", "            need = 0 * keep;\n        }"),
 ("the start of an input takes the rest of the wrong row", P, "        at = first + r.up as usize;", "        at = first + (r.up as usize).saturating_sub(1);"),
 ("a character is taken for one byte", P, "n.saturating_mul(4)", "n.saturating_mul(1)"),
 ("a preview that is cut inside a character is an error", P, "Err(e) if !whole && e.error_len().is_none() =>", "Err(e) if false && !whole && e.error_len().is_none() =>"),
 ("a preview has one character too many", P, "    let end = text.char_indices().nth(chars)", "    let end = text.char_indices().nth(chars + 1)"),
 # query.rs: a page, a trace, the previews of traces
 ("a page reads its packed rows in the order of the documents", Q, "            packed.sort_unstable();\n", "            packed.sort_unstable_by_key(|p| p.1);\n"),
 ("a page gives the input for the output", Q, "(spans[i].input_preview, spans[i].output_preview) = (Some(input), Some(output));", "(spans[i].output_preview, spans[i].input_preview) = (Some(input), Some(output));"),
 ("a page gives a packed row no preview", Q, "                (spans[i].input_preview, spans[i].output_preview) = (Some(input), Some(output));", "                let _ = (i, input, output);"),
 ("a page reads a packed row for each of its two previews", Q, "                let [input, output] = texts.row_texts(", "                texts.row_texts(at, Some(n), \"\", \"\")?;\n                let [input, output] = texts.row_texts("),
 ("the copy order does not hand its frames to the previews", Q, "                    *frames = texts.into_frames();", "                    let _ = texts.into_frames();\n                    *frames = Frames::new(CALL_FRAMES);"),
 ("get_trace reads its packed spans in the order of the documents", Q, "        later.sort_unstable_by_key(|(at, i, _)| (*at, *i));", "        later.sort_unstable_by_key(|(_, i, _)| *i);"),
 ("the long previews of traces are read in the order of the list", Q, "    order.sort_unstable();\n    for (i, w, at)", "    for (i, w, at)"),
 # export.rs, diff.rs: many spans
 ("a chunk of an export is read in the order of the documents", E, "|i| places[i], |r| read(self, r)", "|i| places[i].1, |r| read(self, r)"),
 ("every chunk of an export goes forwards", E, "        self.back = !self.back;", "        self.back = false;"),
 ("the export has the limit of a call", E, ".with_frames(Frames::new(EXPORT_FRAMES))", ".with_frames(Frames::new(EXPORT_FRAMES / 8))"),
 ("map_spans reads in the order of the documents", E, "        found.sort_unstable();\n        for (_, places, i) in found {", "        found.sort_unstable_by_key(|f| f.1[0]);\n        for (_, places, i) in found {"),
 ("the diff reads in the order of the documents", D, "        by_place.sort_unstable();", "        by_place.sort_unstable_by_key(|p| p.0.1);"),
 # owners.rs: a packed document next to a live one
 ("place() does not know a packed span", O, "        Ok((self.packed(seg, doc)?, at))", "        Ok((self.packed(seg, doc)?.filter(|_| false), at))"),
]
here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]
os.makedirs(scratch,exist_ok=True)
git=lambda *a: subprocess.run(['git',*a],check=True,capture_output=True,text=True).stdout.strip()
head=git('-C',here,'rev-parse','HEAD')
trees=Queue()
for w in range(WORKERS):
    tree=os.path.join(scratch,'tree%d'%w)
    if os.path.isdir(tree): git('-C',tree,'checkout','--detach',head)
    else: git('-C',here,'worktree','add','--detach',tree,head)
    trees.put(tree)
for n,f,o,_ in bugs:
    assert open(os.path.join(here,f)).read().count(o)==1,'not one place: '+n
TESTS="PACK_DOCS_SEEDS=0..6 cargo test --release --config 'profile.release.package.magpiedb.opt-level=2' --no-fail-fast -p magpiedb --features test-next-format --target-dir %s %s -- --test-threads=2 2>&1"
FIRST,THEN="--test pack_pages","--test pack_docs --test pack_rule"
def run(tree,which): return subprocess.run(TESTS%(tree+'-target',which),shell=True,capture_output=True,text=True,cwd=tree)
def clean(tree):
    p=run(tree,FIRST+" "+THEN); assert p.returncode==0 and 'FAILED' not in p.stdout,'the tests fail with no planted bug:\n'+p.stdout[-3000:]
with ThreadPoolExecutor(WORKERS) as pool: list(pool.map(clean,list(trees.queue)))
print('with no planted bug: every test passes',flush=True)
def one(bug):
    name,file,old,new=bug; tree=trees.get(); path=os.path.join(tree,file); s=open(path).read()
    try:
        open(path,'w').write(s.replace(old,new)); p=run(tree,FIRST)
        if p.returncode==0: p=run(tree,THEN)
    finally:
        open(path,'w').write(s); trees.put(tree)
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. .*?FAILED$',p.stdout,re.M)) | set(re.findall(r'^    (\w+)$',p.stdout,re.M)))
    said='CAUGHT' if failed else 'DOES NOT COMPILE' if 'could not compile' in p.stdout else 'NOT CAUGHT' if p.returncode==0 else 'CAUGHT (no test named)'
    print(said,'|',name,'|',', '.join(failed),flush=True)
    return {'bug':name,'file':file,'result':said,'tests':failed}
with ThreadPoolExecutor(WORKERS) as pool: out=list(pool.map(one,[b for b in bugs if not only or any(o in b[0] for o in only)]))
to=os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json')
old={r['bug']:r for r in json.load(open(to))['bugs']} if only and os.path.exists(to) else {}
old.update({r['bug']:dict(r,commit=head[:8]) for r in out})
rows=[old[b[0]] for b in bugs if b[0] in old]
json.dump({'what':'planted bugs of gate 4 (pages); command: python3 results/pack-gate4/plant.py <scratch folder>','bugs':rows},open(to,'w'),indent=1)
print('%d of %d caught'%(sum(r['result'].startswith('CAUGHT') for r in rows),len(rows)))
