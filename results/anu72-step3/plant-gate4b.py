#!/usr/bin/env python3
"""ANU-72 build step 3, gate 4b (the search inside a filter; docs/DESIGN-PIECES.md "Gate 4b" point 9). Plants one
bug at a time, runs the tests that the bug names, puts the files back. A bug is one or more edits: each replaces
`code` with `planted` in `file`. The unchanged code must pass every run first, and again at the end. The semantic
bugs are caught on the policy Direct (no fallback: the model test asks each text query with it, T1); the bugs of the
fuel and the budget by the tests that let it fall back. N14, N15 and N18 to N20 are of the items of point 6 that
were not built (no profile asked for them): no code. V3 to V5 must PASS.

Usage: plant-gate4b.py <repo> <out.json>   (ONLY=N1,N3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "narrow": BASE + ["--test", "narrow"],
    "model": BASE + ["--test", "model", "--", "model_cut"],
    "fast": BASE + ["--test", "fast"],
    "alloc": BASE + ["--test", "alloc"],
    "alloc_cols": BASE + ["--test", "alloc_cols"],
    "prim": BASE + ["--lib", "prim::"],
}
ALL = ["narrow", "model", "fast", "alloc", "alloc_cols", "prim"]
NARROW = "crates/core/src/narrow.rs"
FAST = "crates/core/src/fast.rs"
QUERY = "crates/core/src/query.rs"
PRIM = "crates/core/src/prim.rs"
NO_CODE = "no code: an item of point 6 that was not built (no profile asked for it)"
BUGS = [
    ("N1", "the direct path tests the input only", ALL, [(NARROW, "            for which in 0..2 {", "            for which in 0..1 {")]),
    ("N2", "a deleted candidate is tested and taken (the alive bits not read)", ALL, [(NARROW, "        let alive = |d: DocId| !seg.is_deleted(d);", "        let alive = |_d: DocId| true;")]),
    ("N3", "a level with a `not` is let into the direct path (the `not` is not asked)", ALL, [(QUERY, " && fl.or.is_none() && fl.not.is_none();", " && fl.or.is_none();")]),
    ("N4", "a stop answers with what the direct path made (nothing), not with the whole answer", ALL, [(NARROW, "            Err(s) => Outcome::Stopped(s),", "            Err(_) => Outcome::Docs(Vec::new()),")]),
    ("N5", "a field with no pointer is tested by its W list only", ALL, [(NARROW, "[(&mut self.own[0], [fs.input, fs.output][which], true), (&mut self.w[0], fs.w[which], pointer)]", "[(&mut self.own[0], [fs.input, fs.output][which], pointer), (&mut self.w[0], fs.w[which], true)]")]),
    ("N6", "a phrase of a field with a pointer is tested in its own text only", ALL, [(NARROW, "                        (Kind::Phrase, false) => match lists.phrase(", "                        (Kind::Phrase, _) => match lists.phrase(")]),
    ("N7", "holds tests the anchor word alone (no other word is looked for)", ALL, [(FAST, "                    if j == anchor {\n                        continue;\n                    }\n                    let (mut place, mut rel)", "                    if j != usize::MAX {\n                        continue;\n                    }\n                    let (mut place, mut rel)")]),
    ("N8", "k from the word list of another segment (the first of the searcher)", ALL, [(NARROW, "            match seg.inverted_index(key.field())?.get_term_info(key)? {", "            match searcher.segment_readers()[0].inverted_index(key.field())?.get_term_info(key)? {")]),
    ("N9", "a level with an `or` is let into the direct path (a term of a branch is not asked)", ALL, [(QUERY, " && fl.and.is_empty() && fl.or.is_none() && ", " && fl.and.is_empty() && ")]),
    ("N10", "a `contains` part is let into the direct path (the expansions of the original segment not checked)", ALL, [(QUERY, "                        (Some(p), None) => nparts.iter_mut().for_each(|v| v.push(p.clone())),", "                        (Some(p), _) => nparts.iter_mut().for_each(|v| v.push(p.clone())),")]),
    ("N11", "the candidates are made unique by their start (two copies of one span id collapse)", ALL, [(NARROW, "        // The trace id of a candidate: the text of a trace key,", "        cands.dedup_by_key(|d| cols.time.first(*d));\n        // The trace id of a candidate: the text of a trace key,")]),
    ("N12", "the positions of a word in an owner are not reserved (read with no room asked for them)", ALL, [(FAST, "size_of::<((u32, DocId, u8, u16), Vec<u32>)>()) || !self.work_room(w, tf * 4) {", "size_of::<((u32, DocId, u8, u16), Vec<u32>)>()) || !self.work_room(w, 0) {")]),
    ("N13", "the search budget is counted for each part (not for the call)", ALL, [(FAST, "        let cells = Cells { map: Mutex::default(), made: Condvar::new(), bytes: ask.search.clone() };", "        let cells = Cells { map: Mutex::default(), made: Condvar::new(), bytes: Arc::default() };")]),
    ("N14", "term infos kept by word only (those of another segment)", ALL, None, NO_CODE),
    ("N15", "the prune skips while a retired part is held (no mark)", ALL, None, "no code: the prune runs for each query (D195 version 2: no mark, no skip by generation); its loss is N33"),
    ("N16", "the owners of the map filtered by the keys of the level", ALL, None, "no code: the owner map takes no key (nothing carries a key of the level to it: `owner_map(w, trace, hour)`)"),
    ("N17", "the lease of the direct path is held after a stop (while the whole answer runs, and after)", ALL, [(NARROW, "            Err(s) => Outcome::Stopped(s),", "            Err(s) => {\n                std::mem::forget(std::mem::replace(&mut m.lease, fw.direct_lease()));\n                Outcome::Stopped(s)\n            }")]),
    ("N18", "one pattern for a contains and a prefix of the same word", ALL, None, NO_CODE),
    ("N19", "the kept columns of another segment (kept by kind only)", ALL, None, "planted as N32 (the pin of the call by its kind only); the parts of the reader state are kept by (segment id, kind) in the code of gate 4"),
    ("N20", "the kept columns no longer counted while a search holds them", ALL, None, "the same code as G11 of gate 4 (`ReaderState::take` drops only unheld parts, for every kind): planted there"),
    ("N21", "a gap is added between two pieces of a recipe (the walk of holds)", ALL, [(FAST, "                            rel -= (e - s) as i64;\n                            let Some(after) = next_place(runs, place)", "                            rel -= (e - s) as i64 + 64;\n                            let Some(after) = next_place(runs, place)")]),
    ("N22", "two words at one offset are joined into one requirement (MATCH of the direct path)", ALL, [(NARROW, "        let words: Vec<(u32, usize)> = self.part.words.iter().zip(&self.part.of).map(|((o, _), u)| (*o, *u)).collect();", "        let mut words: Vec<(u32, usize)> = self.part.words.iter().zip(&self.part.of).map(|((o, _), u)| (*o, *u)).collect();\n        words.dedup_by_key(|w| w.0);")]),
    ("N23", "the fuel of each segment starts full (not the call's)", ALL, [(NARROW, "        let mut m = Meter { lease: fw.direct_lease(), tank: Tank::new(self.n.ask.fuel.clone()), direct: true, done: 0, charged: 0, over: 0 };", "        let mut m = Meter { lease: fw.direct_lease(), tank: Tank::new(std::sync::Arc::new(prim::Fuel::new(match reader.fuel.load(Relaxed) { 0 => FUEL, n => n }, false))), direct: true, done: 0, charged: 0, over: 0 };")]),
    ("N24", "a SEEK is charged one step (the rule of version 2)", ALL, [(PRIM, "    if freqs {\n        3 * BLOCK\n    } else {\n        2 * BLOCK\n    }", "    let _ = freqs;\n    1")]),
    ("N25", "an OPEN is charged without its skip entries", ALL, [(PRIM, "    2 * BLOCK + (df as u64).div_ceil(BLOCK) + pos_blocks.map_or(0, |b| 1 + b)", "    let _ = df;\n    2 * BLOCK + pos_blocks.map_or(0, |b| 1 + b)")]),
    ("N26", "the range is asked with no charge (a VALUE of started_at not paid)", ALL, [(NARROW, "            for &d in &cands {\n                if !m.pay(Prim::Value, prim::VALUE) {\n                    return Ok(Err(Stop::Fuel));\n                }\n                let v = cols.time.first(d);", "            for &d in &cands {\n                let v = cols.time.first(d);")]),
    ("N27", "a recipe of gate 4's B is expanded into runs of one piece each (one value for each piece), reserved by its count of packed values", ALL, [(FAST, "                                recipe.extend(r.values_for_doc(d));\n                                if names(&recipe, lo, hi) {", "                                recipe.extend(r.values_for_doc(d).flat_map(cut::run_of).map(|n| n << 8));\n                                if names(&recipe, lo, hi) {")]),
    ("N28", "holds steps over every piece of a run while it is charged for each run", ALL, [(FAST, "            let mut e = crate::prim::partition_point(&index, &mut w.meter.done, |x| x.0 < run.start);", "            w.meter.done += run.end - run.start;\n            let mut e = crate::prim::partition_point(&index, &mut w.meter.done, |x| x.0 < run.start);")]),
    ("N29", "the positions are read before their charge (a refusal after the work)", ALL, [(PRIM, "        out.clear();\n        if !t.pay(Prim::Positions, positions(self.list.term_freq())) {\n            return None;\n        }\n        self.list.positions(out);\n        t.read(1);", "        out.clear();\n        self.list.positions(out);\n        t.read(1);\n        if !t.pay(Prim::Positions, positions(self.list.term_freq())) {\n            return None;\n        }")]),
    ("N30", "the preflight opens the column to learn its counts (the review of D196: an opener in the preflight)", ALL, [(FAST, "    Ok(Some(Look { handle: Some(h), bytes: READER_BYTES + ib + vb, work: 64 + iw + vw, codec, cardinality: card }))", "    let _ = h.open()?;\n    Ok(Some(Look { handle: Some(h), bytes: READER_BYTES + ib + vb, work: 64 + iw + vw, codec, cardinality: card }))")]),
    ("N31", "the blocks of a blockwise-linear column guessed from its compressed bytes (bytes / 4,000; the review of D196)", ALL, [(FAST, "            let blocks = rows.div_ceil(512);\n            Some((2 * blocks as usize * BLOCK_BYTES, 16 + 4 * blocks, 2))", "            let _ = rows;\n            let blocks = (end - at) as u64 / 4_000;\n            Some((2 * blocks as usize * BLOCK_BYTES, 16 + 4 * blocks, 2))")]),
    ("N32", "the pinned columns of another segment (the pin of the call looked up by nothing but its kind)", ALL, [(FAST, "    if let Some(c) = lock(&ask.cols).get(&id) {\n        return Ok(Some(c.clone()));\n    }\n    let (mut declined, mut made)", "    if let Some(c) = lock(&ask.cols).values().next() {\n        return Ok(Some(c.clone()));\n    }\n    let (mut declined, mut made)")]),
    ("N33", "no prune in the direct path (the parts of gone segments stay until pressure)", ALL, [(NARROW, "        if let Some(s) = scoring.searcher() {\n            self.state.reader.prune(s);\n        }", "        let _ = scoring.searcher();")]),
    ("N34", "a missing positions slice of an unused text field taken as damage", ALL, [(FAST, "    Ok(Some(PosPart { lease, slices: [composite.open_read(fs.input), composite.open_read(fs.output)] }))", "    let need = |f| composite.open_read(f).ok_or_else(|| internal(\"a text field with no positions\")).map(Some);\n    Ok(Some(PosPart { lease, slices: [need(fs.input)?, need(fs.output)?] }))")]),
    ("N35", "the check of a recipe builds the kept columns (a store with no pieces would make parts)", ALL, [(FAST, "    if let Some(c) = state.peek::<Cols>(seg.segment_id(), COLS) {", "    if let Some(c) = cols_of(&Ask::new(state), state, seg, &mut crate::prim::Tank::free())? {")]),
    ("V3", "MUST PASS: the fuel with no end", ALL, [(NARROW, "pub(crate) const FUEL: u64 = 1_000_000;", "pub(crate) const FUEL: u64 = u64::MAX / 4;")]),
    ("V4", "MUST PASS: the whole answer always (T = 0)", ALL, [(NARROW, "pub(crate) const NARROW: u32 = 1_024;", "pub(crate) const NARROW: u32 = 0;")]),
    ("V5", "MUST PASS: the direct path whatever the length of the shortest key (T = u32::MAX)", ALL, [(NARROW, "pub(crate) const NARROW: u32 = 1_024;", "pub(crate) const NARROW: u32 = u32::MAX;")]),
]

def run(name):
    """-> ([failed tests] or None when the run passed, why)."""
    p = subprocess.Popen(RUNS[name], cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=1500)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
        p.communicate()
        return ["(the run did not end in 25 minutes: a test hangs)"], []
    if "error: could not compile" in text or "error[E" in text:
        return None, text[-3000:]
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    assert (p.returncode == 0) == (not failed), f"exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
    # The first line of each failure: where and why (no text of a data set: the texts are made-up words).
    why = [f"{at}: {msg[:240]}" for at, msg in re.findall(r"panicked at (\S+):\n(.{0,300})", text)]
    why += [f"Error: {msg[:240]}" for msg in re.findall(r"^Error: (.{0,300})", text, re.M)]
    return (failed or None), why


only = [x for x in os.environ.get("ONLY", "").split(",") if x]
code_at = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
for name in RUNS:
    base, err = run(name)
    assert base is None and not isinstance(err, str), f"the unchanged code does not pass {name}: {base} {err}"
rows = []
for n, bug, runs, edits, *why_not in BUGS:
    if only and n not in only:
        continue
    if edits is None:
        rows.append({"step": "gate 4b", "n": n, "bug": bug, "planted": False, "why": why_not[0], "code_at": code_at})
        print(n, bug, "NOT PLANTED:", why_not[0], flush=True)
        json.dump(rows, open(out, "w"), indent=1)
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    caught_by, why = {}, []
    try:
        for file, src in after.items():
            open(os.path.join(repo, file), "w").write(src)
        for name in runs:
            failed, w = run(name)
            assert failed is not None or not isinstance(w, str), f"bug {n} does not compile:\n{w}"
            if failed:
                caught_by[name] = failed
                why += w
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    must_pass = n.startswith("V")
    rows.append({"step": "gate 4b", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
