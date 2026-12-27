"""The planted bugs of the join of the reader and the writer of the tight pack (ANU-157).

    python3 results/pack-join/plant.py [a part of a name ..]     from the repo root, with nothing else building

It plants one bug at a time in crates/core/src/pack/, runs the tests of the join in a release build
(`--test pack_join --test pack_read --test pack_write`, every test to its end), puts the file back, and says which tests fail. A bug that no test catches
is NOT CAUGHT. With no name it plants every bug and writes planted.json next to itself.
The bugs of each side alone have their own lists: results/pack-gate1/plant.py (the reader) and
`write::testing::plant` (the writer; test `the_check_finds_every_planted_bug`). The bugs here are of the JOIN: a
shared number, a rule that one side reads in another way, a wrong reader that the writer's files show."""
import subprocess, sys, re, json, os
R='crates/core/src/pack/read.rs'; W='crates/core/src/pack/write.rs'; C='crates/core/src/pack/check.rs'; F='crates/core/src/pack/format.rs'; U='crates/core/src/pack/util.rs'
bugs=[
 # shared numbers and code (format.rs, util.rs): one copy, so both sides are wrong together. The files of the
 # second writer, the texts of the source and the third count of the lists must show it.
 ("the limit of a word is 1,024 bytes", F, "pub const MAX_WORD: usize = 1023;", "pub const MAX_WORD: usize = 1024;"),
 ("a frame may have 4,097 runs", F, "pub const MAX_FRAME_RUNS: usize = 4096;", "pub const MAX_FRAME_RUNS: usize = 4097;"),
 ("the kind of the longer lists is 2", F, "pub const KEY_KIND: u64 = 1;", "pub const KEY_KIND: u64 = 2;"),
 ("the footer has the runs before the rows", F, "for x in [self.generation, self.rows, self.runs, self.frames, self.parts.len() as u32] {", "for x in [self.generation, self.runs, self.rows, self.frames, self.parts.len() as u32] {"),
 ("ENDS is written one row late", F, "c = k - m + 1;", "c = k - m + 2;"),
 ("ENDS is read one row late", F, "let k = (m as u64).saturating_add((e >> 1) - 1);", "let k = (m as u64).saturating_add(e >> 1);"),
 ("a time is read with the wrong sign", U, "(n >> 1) as i64 ^ -((n & 1) as i64)", "(n >> 1) as i64 ^ ((n & 1) as i64)"),
 # the reader alone is wrong: the files of the writer show it
 ("the reader gives an output one byte short", R, "self.row(row).map(|r| &self.plain[r.out as usize..(r.out + r.out_len) as usize])", "self.row(row).map(|r| &self.plain[r.out as usize..(r.out + r.out_len.saturating_sub(1)) as usize])"),
 ("the reader takes a common key in a run where no row can have it", R, "if !x.iter(r.start, r.end).any(|i| y.has(i)) {", "if false {"),
 ("the reader takes a key whose two parts do not follow each other", R, "if n > 2 && parts.get(x as usize).map(|p| p.1) != parts.get(y as usize).map(|p| p.0) {", "if false {"),
 ("the reader takes another pack id or generation", R, "if (foot.id, foot.generation) != (id, generation) {", "if false {"),
 # the check alone is wrong: the reader and the made files show it
 ("the check takes plain bytes of a part that is no block", C, ".find(|p| p.plain != 0) {", ".find(|_| false) {"),
 ("the check takes a frame that ends before it starts", C, "if hi < time {", "if false {"),
 ("the check tests the limit of the lists for an unknown kind", C, "let lists = vget(&mut t)?;\n            if vget(&mut t)? != KEY_KIND {", "let lists = upto(&mut t, MAX_LISTS, \"lists of longer keys\")? as u64;\n            if vget(&mut t)? != KEY_KIND {"),
 ("the check takes another pack id or generation", C, "if (foot.id, foot.generation) != (id, generation) {", "if false {"),
 # the writer alone is wrong, in a way that its own 21 planted bugs do not have
 ("the writer says kind 0 for its longer lists", W, "vput(&mut head, KEY_KIND);", "vput(&mut head, 0);"),
 ("the writer gives the latest time of a frame a ms too early", W, "zig(lo.wrapping_sub(time)), hi.wrapping_sub(lo) as u64] {", "zig(lo.wrapping_sub(time)), (hi.wrapping_sub(lo) as u64).saturating_sub(1)] {"),
]
TESTS='cargo test --release --no-fail-fast -p magpiedb --test pack_join --test pack_read --test pack_write -- --test-threads=4 2>&1'
out=[]; only=sys.argv[1:]
clean=subprocess.run(TESTS,shell=True,capture_output=True,text=True)
assert clean.returncode==0 and 'FAILED' not in clean.stdout, 'the tests fail with no planted bug'
print('with no planted bug: every test passes',flush=True)
for name,file,old,new in bugs:
    if only and not any(o in name for o in only): continue
    s=open(file).read()
    if s.count(old)!=1: out.append((name,'NOT PLANTED: %d places'%s.count(old),[])); print(out[-1],flush=True); continue
    open(file,'w').write(s.replace(old,new))
    try: p=subprocess.run(TESTS,shell=True,capture_output=True,text=True)
    finally: open(file,'w').write(s)
    t=p.stdout
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',t,re.M)))
    err='does not compile' if 'error[' in t or 'error: could not compile' in t else ''
    out.append((name, err or ('CAUGHT' if failed else 'NOT CAUGHT'), failed)); print(out[-1],flush=True)
if not only: json.dump([{'bug':o[0],'file':b[1].split('/')[-1],'verdict':o[1],'tests_that_fail':o[2]} for o,b in zip(out,bugs)],open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json'),'w'),indent=1)
print(sum(o[1]=='CAUGHT' for o in out),'of',len(out),'caught')
