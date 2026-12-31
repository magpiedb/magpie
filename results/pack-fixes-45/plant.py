"""The planted bugs of the repairs after the reviews of gates 4 and 5 (ANU-157; review/pack-fixes-45.md).

    python3 results/pack-fixes-45/plant.py <scratch folder> [a part of a name ..]

As results/pack-gate5/plant.py: a worktree of HEAD in the scratch folder with a target folder of its own, one bug at a
time, a release build of the test format. Each bug names the test files that must see it: `fixes` pack_job_fixes,
`memory` pack_job_memory, `check` pack_job_check, `pages` pack_pages (two of its tests). B1 to B10 and R3, R9 are the
bugs of the two reviews that no test caught. The others break a repair. It writes planted.json next to this file.
`CHECK=1`: it builds nothing, and says if the code of every bug is in its file once.
"""
import json, os, re, subprocess, sys
U='crates/core/src/store/publish.rs'; J='crates/core/src/store/pack_job.rs'; O='crates/core/src/owners.rs'; Q='crates/core/src/query.rs'
RUN={'fixes':['--test','pack_job_fixes'],'memory':['--test','pack_job_memory'],'check':['--test','pack_job_check'],'pages':['--test','pack_pages']}
ONLY={'pages':['the_reads_of_a_call','pages_over_packed']}
bugs=[
 # the reviews
 ("B1 the folder packs/ is not flushed after the pack file", J, "    flush_folder(&folder)?;\n    if first {", "    if first {", 'fixes'),
 ("B4 a trace after the close of the pack stays watched", J, "            watch.let_go(c.num, &c.id); // the pack is closed: this trace stays live, and a touch of it cancels nothing\n", "", 'fixes'),
 ("B5 a trace with a span exactly at the cutoff is a candidate", J, "            if time.first(doc).unwrap_or(0) >= plan.cutoff {", "            if time.first(doc).unwrap_or(0) > plan.cutoff {", 'fixes'),
 ("B6 a trace that was over a limit is never a candidate again", J, "            skip.retain(|n, count| now[n] == *count);", "            skip.retain(|n, count| now[n] == *count || *count > 0);", 'fixes'),
 ("B7 the publish does not settle the groups of a load", U, "        self.bulk.settle(&self.index).map_err(after)?;\n        let mut list", "        let mut list", 'fixes'),
 ("B8 the watch does not ask the reader of the writer for a later snapshot", U, "if shown != ask.generation || self.reader.searcher().generation().generation_id() != ask.generation {", "if shown != ask.generation {", 'fixes'),
 ("B10 the thread packs every trace, whatever pack_after says", J, "let cutoff = now_ms().saturating_sub(i64::try_from(after.as_millis()).unwrap_or(i64::MAX));", "let cutoff = { let _ = after; i64::MAX };", 'fixes'),
 ("R3 a reader with no frames of its own has no limit", O, "frames: Frames::new(CALL_FRAMES) }", "frames: Frames::new(usize::MAX) }", 'pages'),
 ("R9 a preview of a packed span of a page has at most 1,000 characters", Q, "texts.row_texts(at, Some(n),", "texts.row_texts(at, Some(n.min(1000)),", 'pages'),
 # F1, F7: what the store knows of its candidates
 ("the size of a trace is known by its number alone, not by its documents", J, "                Some((print, text)) if *print == c.print => out.text += text,", "                Some((_, text)) => out.text += text,", 'fixes'),
 ("a job with too little text keeps no size", J, "        ctx.keep_known(&all, read);\n        let why", "        let _ = &read;\n        let why", 'fixes'),
 ("a pack that is full of rows waits for the least size", J, "    if writer.new_text() < plan.min_new && !full && !list_full {", "    if writer.new_text() < plan.min_new && !list_full {", 'fixes'),
 ("a full list of small traces waits for the least size", J, "    if writer.new_text() < plan.min_new && !full && !list_full {", "    if writer.new_text() < plan.min_new && !full {", 'fixes'),
 # F2
 ("the segment of a job that does not publish stays", J, "        let Some((dir, id)) = self.segment.take().filter(|_| !self.keep) else { return };", "        let Some((dir, id)) = self.segment.take().filter(|_| false) else { return };", 'fixes check'),
 # F3
 ("a store with no pack_after keeps the times of writes", U, "        Packer { keep, ..Packer::default() }", "        Packer { keep: keep.or(Some(QUIET)), ..Packer::default() }", 'fixes'),
 ("the times of writes go only when a job asks", U, "            if self.packer.recent.len() >= self.packer.forget_at {", "            if false {", 'fixes'),
 # F4
 ("the numbers of the oldest traces have no bound", J, "            if first.len() >= max_traces.saturating_mul(2) {", "            if false {", 'memory'),
 ("the documents of the candidates have no bound", J, "            if held > max_rows.saturating_mul(2) {", "            if false {", 'memory'),
 ("a short list has the traces that are no candidates too", J, "        } else if !not.contains(n) && bar", "        } else if bar", 'fixes'),
 ("the later half stays when the list is full", J, "        first.retain(|n, t| (*t, *n) <= last);", "        first.retain(|n, t| (*t, *n) >= last);", 'fixes'),
 ("a pack is not closed by the memory of its facts", J, " || docs_out.mem_usage() >= plan.heap;", ";", 'fixes'),
 # F5
 ("the job does not ask for room when it begins to read", J, "    if let Some(out) = no_room(0, 0, 0) {", "    if let Some(out) = no_room(0, 0, 0).filter(|_| false) {", 'fixes'),
 ("the job does not ask for room while it reads", J, "            if spill.len >= asked + ROOM_EVERY {", "            if false && spill.len >= asked + ROOM_EVERY {", 'fixes'),
 ("the job does not ask for room after its file", J, "    if let Some(out) = no_room(spill.len + made.bytes, 0, docs_out.mem_usage()) {", "    if let Some(out) = no_room(spill.len + made.bytes, 0, docs_out.mem_usage()).filter(|_| false) {", 'fixes'),
 ("the next job does not know what the last one needed", J, "    if let Some(out) = ctx.no_room(ctx.wanted.load(Relaxed)) {", "    if let Some(out) = ctx.no_room(0) {", 'fixes'),
]
here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
if os.environ.get('CHECK'):
    bad=[b[0] for b in bugs if open(os.path.join(here,b[1])).read().count(b[2])!=1]
    print('not once in its file:',bad); sys.exit(bool(bad))
scratch=os.path.abspath(sys.argv[1]); only=sys.argv[2:]; tree=os.path.join(scratch,'tree')
os.makedirs(scratch,exist_ok=True)
git=lambda *a: subprocess.run(['git',*a],check=True,capture_output=True,text=True).stdout.strip()
head=git('-C',here,'rev-parse','HEAD')
if os.path.isdir(tree): git('-C',tree,'checkout','--detach',head)
else: git('-C',here,'worktree','add','--detach',tree,head)
def run(what):
    out=''
    for w in what.split():
        c=subprocess.run(['timeout','900','cargo','test','--release','--no-fail-fast','-p','magpiedb','--features','test-next-format','--target-dir',os.path.join(scratch,'target'),*RUN[w],'--','--test-threads=4',*ONLY.get(w,[])],cwd=tree,capture_output=True,text=True)
        out+=c.stdout+c.stderr
        if c.returncode==124: return ['TIMEOUT'],0
    if 'could not compile' in out: return ['DOES NOT BUILD'],0
    return sorted(set(re.findall(r'^test (\S+)(?: - should panic)? \.\.\. FAILED',out,re.M))),len(re.findall(r'^test \S+ \.\.\. ok',out,re.M))
path=os.path.join(here,'results/pack-fixes-45/planted.json')
rows={r['bug']:r for r in (json.load(open(path))['bugs'] if only and os.path.exists(path) else [])}
if not only:
    failed,ok=run('fixes memory check pages'); print('no bug:',ok,'pass',failed,flush=True)
    if failed: sys.exit('the tests fail with no bug')
for name,file,old,new,what in bugs:
    if only and not any(o in name for o in only): continue
    p=os.path.join(tree,file); text=open(p).read()
    assert text.count(old)==1,(name,text.count(old))
    open(p,'w').write(text.replace(old,new))
    try: failed,ok=run(what)
    finally: open(p,'w').write(text)
    rows[name]={'bug':name,'file':file,'caught':bool(failed) and failed[0] not in ('TIMEOUT','DOES NOT BUILD'),'failed':failed,'passed':ok}
    print(rows[name],flush=True)
    json.dump({'commit':head,'bugs':[rows[b[0]] for b in bugs if b[0] in rows]},open(path,'w'),indent=1)
