#!/usr/bin/env python3
"""ANU-72 build step 3, gate 4c (D300, D301; docs/DESIGN-PIECES.md "Gate 4c", D306). Plants one bug at a time, runs
the tests that the bug names, puts the files back. A bug is one or more edits: each replaces `code` with `planted` in
`file`. The unchanged code must pass every run first, and again at the end. The semantic bugs are caught on the
policy Direct (no fallback: the model test asks each text query with it, from the choice, from the key and from the
word: T1 six ways). Rows F1 to F3 are the rules taken out (the code of gate 4 for that path): the new tests must FAIL
on them (the failing-first record). V6 to V9 must PASS the semantic runs (the model test, tests/narrow.rs,
tests/anchors.rs). N39 has no code; N44 to N52 are of D302 to D305 (as first numbered, not built). Part 2 (D302): F4,
F5 (the rules taken out), N60 to N64, N65 and N66 (no code a test can reach), V10 (the answers without the keep). The
review of cef2d4c: F6, F7 (the rules taken out), N63 again (its line changed), N67, N68, N69 and N70 (no code a test
can reach).

A bug stops at the first run that fails (the runs are in the order of their cost); a variant runs all its runs.

Usage: plant-gate4c.py <repo> <out.json>   (ONLY=N36,N40 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. It runs
under `nice -n 15` with CARGO_BUILD_JOBS=4 and two test threads (the laptop must stay fast)."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
env.pop("MODEL_SEED", None)
BASE = ["nice", "-n", "15", "cargo", "test", "--release", "-p", "magpiedb"]
T2 = ["--", "--test-threads=2"]
RUNS = {
    "prim": BASE + ["--lib", "prim::"] + T2,
    "start": BASE + ["--test", "start"] + T2,
    "narrow": BASE + ["--test", "narrow"] + T2,
    "anchors": BASE + ["--test", "anchors"] + T2,
    "fuel": BASE + ["--test", "fuel"] + T2,
    "budget": BASE + ["--test", "budget"] + T2,
    "model": BASE + ["--test", "model", "--", "model_cut", "--test-threads=2"],
    # Part 2 (D302).
    "ids": BASE + ["--test", "ids"] + T2,
    "alloc": BASE + ["--test", "alloc_cols"] + T2,
    # The review of cef2d4c (M1): an owned read.
    "owned": BASE + ["--test", "ids_owned"] + T2,
}
ALL = ["prim", "start", "narrow", "anchors", "fuel", "budget", "model"]
ALL2 = ["ids", "fuel", "alloc", "start", "budget", "model"]
ALL3 = ["ids", "owned", "fuel", "alloc", "start", "budget", "model"]
SEMANTIC = ["narrow", "anchors", "model"]
NARROW = "crates/core/src/narrow.rs"
PRIM = "crates/core/src/prim.rs"
WALK4 = "                for slot in 0..4 {\n                    let info = match term_info(&mut infos[pi], self, seg, &self.n.parts[pi], u, slot, m)? {"
CHECK = "                            match lists.words_in(self, seg, which, d, known, m)? {"
LOOKS = "        if forced == START_WORD || (forced != START_KEY && (4 * words as u64) < k) {"
FUEL = "pub(crate) const FUEL: u64 = 1_000_000;"
FUEL_BIG = "pub(crate) const FUEL: u64 = 1 << 32;"
MODEL = "crates/core/tests/model.rs"
FAST = "crates/core/src/fast.rs"
KEEP = """    let got = state.part(id, IDS, |st| {
        made = true;
        make_ids(st, seg, tank, declined)
    })?;"""
BUGS = [
    ("F1", "THE RULE OFF (gate 4's code): the start is always the key (T23, T24 must fail)", ["start"], [(NARROW, LOOKS, "        if false {")]),
    ("F2", "THE RULE OFF (gate 4's code): no word check before holds (T25 must fail)", ["start"], [(NARROW, CHECK, "                            match tantivy::Result::<Go<bool>>::Ok(Ok(true))? {")]),
    ("F3", "THE RULE OFF: UNION charged one step for each list (T21 must fail)", ["prim"], [(PRIM, "    9 * n as u64 + 64", "    let _ = n;\n    4 + 64")]),
    ("N36", "the word start walks the own lists only (no W)", ALL, [(NARROW, WALK4, WALK4.replace("0..4", "[0usize, 2]"))]),
    ("N37", "the word start walks the lists of one field only", ALL, [(NARROW, WALK4, WALK4.replace("0..4", "0..2"))]),
    ("N38", "c(v) from the own lists only (the choice wrong, the answers right)", ALL, [(NARROW, "                            Ok(info) => c += info.map_or(0, |i| i.doc_freq as u64),", "                            Ok(info) => c += if slot % 2 == 0 { info.map_or(0, |i| i.doc_freq as u64) } else { 0 },")]),
    ("N39", "the start word taken among words the phrase does not require (an escape variant, a word too long to index)", ALL, None, "no code: the start word is taken from the part's `uniq`, and every word of `uniq` is required (a word too long to index is no word of the part; both forms of an escaped word are at their offset)"),
    ("N40", "the word check refuses a word that is only in W", ALL, [(NARROW, "            let mut found = false;\n            for list in 0..2 {", "            let mut found = false;\n            for list in 0..1 {")]),
    ("N41", "the word check reads the lists of the other field", ALL, [(NARROW, "                match self.has(nw, seg, which, u, list, d, m)? {", "                match self.has(nw, seg, 1 - which, u, list, d, m)? {")]),
    ("N42", "a candidate in two lists kept twice (the UNION advances one list)", ALL, [(PRIM, "                b |= bit_of[i];\n                at[i] += 1;\n", "                b |= bit_of[i];\n                at[i] += 1;\n                break;\n")]),
    ("N43", "the shortest key not sought when the start is the word", ALL, [(NARROW, "        for (key, info) in &keys[usize::from(start.is_none())..] {", "        for (key, info) in &keys[1..] {")]),
    ("N53", "the bits of the other field skip a field", ALL, [(NARROW, "                    if known.is_some() && bits[ci] & (1 << which) == 0 {", "                    if known.is_some() && bits[ci] & (1 << (1 - which)) == 0 {")]),
    ("N54", "T compared with the key's list, not with the list of the start", ALL, [(NARROW, "        if start.map_or(k, |w| w.2) > t as u64 && reader.narrow.load(Relaxed) != DIRECT {", "        if k > t as u64 && reader.narrow.load(Relaxed) != DIRECT {")]),
    ("N55", "the deleted documents of the word's lists taken as candidates (no alive bits in the word walk)", ALL, [(NARROW, "                    if prim::walk_list(&*seg.inverted_index(list_field(&self.n.fields, slot))?, &info, alive, &mut l, &mut m.tank)?.is_none() {", "                    if prim::walk_list(&*seg.inverted_index(list_field(&self.n.fields, slot))?, &info, |_| true, &mut l, &mut m.tank)?.is_none() {")]),
    ("N56", "the word check skips the rarest word (it starts at the second)", ALL, [(NARROW, "            if known == Some(u) {\n                continue;\n            }\n            if asked == CHECK_WORDS {", "            if known == Some(u) || i == 0 {\n                continue;\n            }\n            if asked == CHECK_WORDS {")]),
    ("N58", "the lists of the word start are not reserved before their WALK", ALL, [(NARROW, "                    if !fw.room(m, &mut l, info.doc_freq as usize) {", "                    if false {")]),
    ("N59", "the candidates and the bits of the UNION are not reserved", ALL, [(NARROW, "                if !fw.room(m, &mut cands, total) || !fw.room(m, &mut bits, total) {", "                if false {")]),
    ("V6", "MUST PASS: the start always the key", SEMANTIC, [(NARROW, LOOKS, "        if forced == START_WORD {")]),
    ("V7", "MUST PASS: the start always the word (when the lists are looked up)", SEMANTIC, [(NARROW, LOOKS, "        if forced != START_KEY {"), (NARROW, "            Some(w) if forced == START_WORD || w.2 < k => Some(w),", "            Some(w) => Some(w),")]),
    ("V8", "MUST PASS: the word check off (the answers the same, slower)", SEMANTIC, [(NARROW, CHECK, "                            match tantivy::Result::<Go<bool>>::Ok(Ok(true))? {")]),
    ("V9", "MUST PASS: the word check asks every word of the part (no bound)", SEMANTIC, [(NARROW, "pub(crate) const CHECK_WORDS: usize = 4;", "pub(crate) const CHECK_WORDS: usize = usize::MAX;")]),
    # The first campaign (2026-12-04, at 6d38ef4): V7 and V9 failed model_cut ONCE, on the policy Direct of T1 (no
    # fallback, the fuel F of the code): the store gave no answer (None, a stop for no fuel), the reference 5. They do
    # more work than the rule, which is what F bounds; on the default policy the stop falls back. V7 also failed
    # tests/narrow.rs k_t_and_a_time_range, which pins the choice (the counts of each start for T = 8). V8 failed only
    # the floor of the count of candidates refused by the word check (the check is off, so the count is 0). The rows
    # below ask the ANSWERS of the same variants: F raised (V7b, V9b), the floor of that count taken out (V8b).
    ("V7b", "MUST PASS: the start always the word, with F = 2^32 (answers only: the pin of the choice not run)", ["anchors", "model"], [(NARROW, LOOKS, "        if forced != START_KEY {"), (NARROW, "            Some(w) if forced == START_WORD || w.2 < k => Some(w),", "            Some(w) => Some(w),"), (NARROW, FUEL, FUEL_BIG)]),
    ("V8b", "MUST PASS: the word check off, with no floor on the count of its refusals", SEMANTIC, [(NARROW, CHECK, "                            match tantivy::Result::<Go<bool>>::Ok(Ok(true))? {"), (MODEL, "(31, 1600)", "(31, 0)")]),
    ("V9b", "MUST PASS: the word check asks every word of the part, with F = 2^32", SEMANTIC, [(NARROW, "pub(crate) const CHECK_WORDS: usize = 4;", "pub(crate) const CHECK_WORDS: usize = usize::MAX;"), (NARROW, FUEL, FUEL_BIG)]),
    # Part 2, D302: the column of trace ids kept for the life of a segment (tests/ids.rs T29 to T31, tests/fuel.rs,
    # T22 in tests/alloc_cols.rs). F4, F5: the rules taken out (the new tests must FAIL).
    ("F4", "THE RULE OFF (c3e9281's code): the column of trace ids made again in each call, never kept (T29 must fail)", ["ids"], [(FAST, KEEP, "    made = true;\n    let got = make_ids(state, seg, tank, declined)?.map(Arc::new);")]),
    ("F5", "THE RULE OFF: no making of the column after a stop for no fuel (T30 must fail)", ["ids"], [(FAST, "    if !lock(&ask.ids_wanted).contains(&id) {", "    if true {")]),
    ("N60", "one column of trace ids for every segment of a call (the call's pin found by any segment)", ALL2, [(FAST, "    if let Some(c) = lock(&ask.ids).get(&id) {", "    if let Some(c) = lock(&ask.ids).values().next() {")]),
    ("N61", "the kept column not reserved by its estimate", ALL2, [(FAST, "    if !tank.pay(Prim::ColumnOpen, look.work) || !st.grow(&mut lease, look.bytes) {", "    if !tank.pay(Prim::ColumnOpen, look.work) {")]),
    ("N62", "the walk of the dictionary's blocks not paid when the column is made", ALL2, [(FAST, "    if !tank.pay(Prim::Blocks, blocks(tantivy::HasLen::len(&dict.sstable_slice) as u64)) {", "    if false {")]),
    ("N63", "the buffer a text decompresses into not reserved in a call that uses the kept column", ALL2, [(NARROW, "                    if !fw.grow(m, k.blocks.0 as usize + crate::fast::ZSTD_DCTX_BYTES) {", "                    if false {")]),
    ("N64", "TEXT charged with no block (the largest block of the kept column taken as 0)", ALL2, [(FAST, "    Ok(Some(TraceIds { lease, estimate: LOOK_BYTES + look.bytes, col, blocks: b }))", "    Ok(Some(TraceIds { lease, estimate: LOOK_BYTES + look.bytes, col, blocks: (0, b.1) }))")]),
    ("N65", "the preflight accepts a dictionary of another sstable version", ALL2, None, "no code a test can reach: every dictionary that Tantivy 0.27 writes is version 3, and a store of another format is refused by the door (D250) before any search"),
    ("N66", "a layout the preflight declines taken as a stop (no open for the call)", ALL2, None, "no code a test can reach: no store that this build writes has a layout the preflight declines (T22 checks every kept column and the column of trace ids of each segment shape)"),
    # The review of cef2d4c (2026-12-05): M2 (nothing made after a stop; the walk charged by the blocks of the index)
    # and M1 (an owned read reserved). F6, F7: the new rules taken out (T30 and T33 must FAIL).
    ("F6", "THE RULE OFF (cef2d4c's charge): the walk of the dictionary charged by its bytes (T30 must fail: the fuel of the code does not pay it)", ["ids"], [(FAST, "    if !tank.pay(Prim::Blocks, blocks_counted(look.dict_blocks)) {", "    if !tank.pay(Prim::Blocks, crate::prim::blocks(tantivy::HasLen::len(&dict.sstable_slice) as u64)) {")]),
    ("F7", "THE RULE OFF (cef2d4c's code): the copy of an owned read not reserved (T33 must fail)", ["owned"], [(FAST, "    let owned = if st.owned_reads.load(Relaxed) { handle.num_bytes().get_bytes() as usize } else { 0 };", "    let owned = 0usize;")]),
    ("N67", "the blocks of a record of the index counted without the one its field leaves out (the walk finds more: declined)", ALL3, [(FAST, "                blocks += u64::from(u16::from_le_bytes([r[BLOCK_RECORD - 2], r[BLOCK_RECORD - 1]])) + 1;", "                blocks += u64::from(u16::from_le_bytes([r[BLOCK_RECORD - 2], r[BLOCK_RECORD - 1]]));")]),
    ("N68", "the copy of an owned read in the lease but not in the estimate", ALL3, [(FAST, "    Ok(Some(TraceIds { lease, estimate: LOOK_BYTES + look.bytes + owned, col, blocks: b }))", "    Ok(Some(TraceIds { lease, estimate: LOOK_BYTES + look.bytes, col, blocks: b }))")]),
    ("N69", "the column opened for one call on a store whose reads allocate, its copy not reserved", ALL3, None, "no code a test can reach: the column is opened for one call only when the preflight declines its layout, and no store this build writes has such a layout"),
    ("N70", "the walk of the blocks not stopped at the index's count", ALL3, None, "no store this build writes can show it: the index counts every block (T22 checks it for 1 to 100,000 ids); only a file made by hand has more blocks than its index"),
    # The re-check of 33de925 (F1): the first T30 passed with a column made after a stop (its fuel was above the
    # making of both columns). F8 puts that making back: T30 (a fuel in the making of the first column) and T34 (the
    # sweep of every stop point) must FAIL.
    ("F8", "THE RULE OFF (the re-check of 33de925): a column of trace ids made after a stop with a free tank (T30 and T34 must fail)", ["ids"], [(NARROW, "                        self.n.ask.out.store(true, Relaxed);\n                        (crate::fast::N_NO_FUEL, \"no fuel\")\n", "                        self.n.ask.out.store(true, Relaxed);\n                        if policy != DIRECT {\n                            let mut d = false;\n                            let _ = self.fast(0, searcher).ids_metered(seg, &mut Tank::free(), &mut d)?;\n                        }\n                        (crate::fast::N_NO_FUEL, \"no fuel\")\n")]),
    ("V10", "MUST PASS: the column of trace ids made again in each call (the answers the same; no floor on the count of columns found)", ["ids", "model"][1:], [(FAST, KEEP, "    made = true;\n    let got = make_ids(state, seg, tank, declined)?.map(Arc::new);"), (MODEL, "(35, 20), (36, 700)", "(35, 20), (36, 0)")]),
]


def run(name):
    """-> ([failed tests] or None when the run passed, why)."""
    p = subprocess.Popen(RUNS[name], cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=1800)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
        p.communicate()
        return ["(the run did not end in 30 minutes: a test hangs)"], []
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
    print("unchanged code passes", name, flush=True)
rows = []
for n, bug, runs, edits, *why_not in BUGS:
    if only and n not in only:
        continue
    if edits is None:
        rows.append({"step": "gate 4c", "n": n, "bug": bug, "planted": False, "why": why_not[0], "code_at": code_at})
        print(n, bug, "NOT PLANTED:", why_not[0], flush=True)
        json.dump(rows, open(out, "w"), indent=1)
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    must_pass = n.startswith("V")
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
                if not must_pass:
                    break
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    rows.append({"step": "gate 4c", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
