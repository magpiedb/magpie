"""Review of pack gate 4: plants one bug at a time in the scratch worktree and runs the tests of the gate."""
import json, os, subprocess, sys
S = os.path.dirname(os.path.abspath(__file__)); WT = S + '/wt'
O='crates/core/src/owners.rs'; P='crates/core/src/packs.rs'; Q='crates/core/src/query.rs'; E='crates/core/src/export.rs'; D='crates/core/src/diff.rs'
bugs = [
 ("R1 a use of a kept frame leaves its old place in the list of uses", P, "            self.used.remove(&k.at);\n            k.at = self.tick;", "            k.at = self.tick;"),
 ("R2 a call keeps 64 MiB of frames, not 4 MiB", P, "pub(crate) const CALL_FRAMES: usize = 4 << 20;", "pub(crate) const CALL_FRAMES: usize = 64 << 20;"),
 ("R3 a reader with no frames of its own (get_trace, map_spans, diff, trace previews, why) has no limit", O, "pk: HashMap::new(), frames: Frames::new(CALL_FRAMES) }", "pk: HashMap::new(), frames: Frames::new(usize::MAX) }"),
 ("R4 the start of an output is always taken for the whole output", P, "text_start(&output[..output.len().min(most)], output.len() <= most, n)", "text_start(&output[..output.len().min(most)], true, n)"),
 ("R5 a backward chunk of an export turns the rows and not the packs", E, "(Some((!pack, !row)), at)", "(Some((pack, !row)), at)"),
 ("R6 the diff orders its steps by the place of the last copy", D, "by_place.push((spans.place(places[i][0])?, i));", "by_place.push((spans.place(*places[i].last().unwrap())?, i));"),
 ("R7 a preview of 0 characters of a packed span (trace lists, the writer) has 1 character", O, "let [input, output] = self.packed_texts(d, at, Some(n))?;", "let [input, output] = self.packed_texts(d, at, Some(n.max(1)))?;"),
 ("R8 get_trace orders its packed spans by row and not by pack", Q, "later.sort_unstable_by_key(|(at, i, _)| (*at, *i));", "later.sort_unstable_by_key(|(at, i, _)| (at.map(|a| a.1), *i));"),
 ("R9 a preview of a packed span of a page has at most 1,000 characters", Q, "texts.row_texts(at, Some(n), &spans[i].trace_id", "texts.row_texts(at, Some(n.min(1000)), &spans[i].trace_id"),
 ("R10 the start of an input is always taken for the whole input", P, "text_start(&input, input.len() == input_len, n)", "text_start(&input, true, n)"),
]
def run(tests, extra=()):
    cmd = ['cargo','test','--release','-p','magpiedb','--features','test-next-format'] + sum((['--test',t] for t in tests), []) + ['--','--test-threads=4'] + list(extra)
    p = subprocess.run(cmd, cwd=WT, env={**os.environ,'CARGO_TARGET_DIR':S+'/target'}, capture_output=True, text=True)
    out = p.stdout + p.stderr
    failed = sorted({l.split()[1] for l in out.splitlines() if l.startswith('test ') and l.rstrip().endswith('FAILED')})
    if p.returncode != 0 and not failed:
        failed = ['BUILD OR RUN ERROR: ' + out[-600:]]
    return failed
res = json.load(open(S+'/planted.json')) if os.path.exists(S+'/planted.json') else {}
only = sys.argv[1:]
for name, f, old, new in bugs:
    if (only and not any(o in name for o in only)) or (not only and name in res): continue
    path = WT + '/' + f; src = open(path).read()
    assert src.count(old) == 1, (name, src.count(old))
    open(path, 'w').write(src.replace(old, new))
    try:
        r = {'file': f, 'pack_pages': run(['pack_pages'])}
        if not r['pack_pages']:
            r['pack_docs, pack_rule, review_gate4'] = run(['pack_docs','pack_rule','review_gate4'])
    finally:
        open(path, 'w').write(src)
    res[name] = r
    json.dump(res, open(S+'/planted.json','w'), indent=1)
    print(name, '->', r, flush=True)
