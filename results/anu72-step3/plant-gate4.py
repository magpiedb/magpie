#!/usr/bin/env python3
"""ANU-72 build step 3, gate 4 (the fast search). Plants one bug at a time, runs the tests that the bug names, puts
the files back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The unchanged code must
pass every run first, and again at the end.

The bugs: G1 to G13 are the list of the design for gate 4 (docs/DESIGN-PIECES.md, "Gate 4", planted bugs); E1 to
E24 are the bugs of bench step 1e (results/pieces-planted-bugs-step1e.jsonl) whose rule is in the store's code
(fast.rs for the search, plan.rs for the stitches and the ends that the search reads); V1 is a variant that must
PASS (D tests every span with a pointer, with no filter by words: slower, the same answers). A bug of either list
whose rule has no code in the store is a row with `"planted": false` and the reason. F1 and F2 are of the filter of
D by the stitches (D186), which came after the design; V2 must pass too.

P1 to P10 (2026-12-27, D714 to D716): the answer of a phrase as a sorted list, the owners of B asked once for a call,
the places of a word read when asked. V5 must pass.

Usage: plant-gate4.py <repo> <out.json>   (ONLY=G1,E3 for some of the bugs; NO_SLOT=1: no slot wrapper, the caller
holds a slot; NO_BASE=1: no run of the unchanged code, for the second part of a list; FIRST=1: no more runs of a
bug after the first run that catches it, so `caught_by` names that run only)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. Three to
six minutes for each bug."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
SLOT = os.path.expanduser("~/magpie-work-notes/slot.sh")
BASE = ([SLOT] if os.path.exists(SLOT) and not os.environ.get("NO_SLOT") else []) + ["nice", "-n", "15", "cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "fast": BASE + ["--test", "fast"],
    "model": BASE + ["--test", "model", "--", "model_cut"],
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=2"],
    "pieces": BASE + ["--test", "pieces"],
    "phrases": BASE + ["--test", "phrases"],
    "limit-empty": BASE + ["--test", "limit", "--", "an_empty_phrase_answer"],
    "lib-merge": BASE + ["--lib", "--", "a_merged_list_takes_fewer_bytes"],
}
env["CARGO_BUILD_JOBS"] = env.get("CARGO_BUILD_JOBS", "4")
NEW = ["phrases", "fast"]
ALL = ["fast", "model", "pointers", "pieces"]
FAST = "crates/core/src/fast.rs"
SCAN = "crates/core/src/scan.rs"
PLAN = "crates/core/src/plan.rs"

C_LONG = (FAST, "            Kind::Phrase if part.len <= STITCH_PHRASE => {", "            Kind::Phrase if part.len <= STITCH_PHRASE + 20 => {")
OWN_RANGE = "            own = Some(own.map_or((r.start, r.end), |(a, b)| (a.min(r.start), b.max(r.end))));"
D_ON = "        if self.part.len > STITCH_PHRASE {"

BUGS = [
    ("G1", "a dead document is given as an answer", ALL, None,
     "no code: every reader of an answer skips a deleted document itself (Tantivy's collectors and the count of a union by the alive bit set of the segment, `export::open_segment`, `store::each_live`), and A, B, C and D take live spans only; the count by the lengths of two lists (`Word`) was never reached (a text is a union of its input and output search, whose count Tantivy makes) and is gone"),
    ("G2", "the state of a merged segment says in order when it is not", ALL, None,
     "no code: the store has no state 'in order' (D182): D finds the owner of a piece in the map of its trace and hour, never by a binary search in a segment"),
    ("G3", "the largest end of a run is taken from the column header: the largest start of the header is taken as the end of the numbers a segment owns", ALL, [
        (FAST, OWN_RANGE, "            own = Some(own.map_or((r.start, cut::run_of(p.max_value()).start), |(a, b)| (a.min(r.start), b.max(cut::run_of(p.max_value()).start))));")]),
    ("G4", "the bits of a new segment are not made: the bits of the numbers that the first segment points to are taken for every segment", ALL, [
        (FAST, "self.reader().part(seg.segment_id(), BITS,", "self.reader().part(self.searcher.segment_readers()[0].segment_id(), BITS,")]),
    ("G5", "C is asked for a phrase of 10 positions (and more)", ALL, [C_LONG]),
    ("G6", "`Within` has letters before a prefix", ALL, [
        (FAST, "crate::contains::pattern(&part.words[0].1, contains, true)", "crate::contains::pattern(&part.words[0].1, true, true)")]),
    ("G7", "two words at one position are joined into one requirement: one word for each offset of the phrase", ALL, [
        (FAST, "        let words: Vec<(u32, String)> = words.iter().map(|(p, w)| ((p - first) as u32, w.clone())).collect();",
         "        let mut words: Vec<(u32, String)> = words.iter().map(|(p, w)| ((p - first) as u32, w.clone())).collect();\n        words.dedup_by_key(|w| w.0);")]),
    ("G8", "a piece number is cut to 32 bits: the list of r_piece of a number that B looks up", ALL, [
        (FAST, "Term::from_field_u64(self.fs.r_piece, lo)", "Term::from_field_u64(self.fs.r_piece, lo as u32 as u64)")]),
    ("G9", "a part that does not fit is dropped with no scan: a phrase whose part or cell does not fit answers nothing in its segment", ALL, [
        (FAST, "            Kind::Phrase => self.phrase(seg).map(|d| d.map(|d| d.scorer(boost))),",
         "            Kind::Phrase => self.phrase(seg).map(|d| Some(d.map_or_else(|| docs(BitSet::with_max_value(seg.max_doc()), boost), |d| d.scorer(boost)))),")]),
    ("G10", "Y is scanned in place of X: a segment that falls back is answered by the scan of another segment of the searcher", ALL, [
        (SCAN, "                    if let Some(s) = fast.answer(seg, boost)? {\n                        return Ok(Some(s));\n                    }\n",
         "                    if let Some(s) = fast.answer(seg, boost)? {\n                        return Ok(Some(s));\n                    }\n"
         "                    if let Some(y) = self.searcher.as_ref().and_then(|s| s.segment_readers().iter().find(|y| y.segment_id() != seg.segment_id())) {\n"
         "                        let c = self.candidates(y)?;\n                        return Ok(Some(self.scan(y, c, boost)?));\n                    }\n")]),
    ("G11", "a part that the cache dropped is no longer counted while a query holds it: the cache drops held parts too, and takes their bytes off the count", ALL, [
        (FAST, "                Slot::Ready(p, t, b) if Arc::strong_count(p) == 1 => Some((*t, *k, *b)),",
         "                Slot::Ready(p, t, b) => Some((*t, *k, if Arc::strong_count(p) == 1 { 0 } else { *b })),"),
        (FAST, "            c.map.remove(&key);\n            self.count(DROPPED, 1);", "            c.map.remove(&key);\n            self.used.fetch_sub(bytes, Relaxed);\n            self.count(DROPPED, 1);")]),
    ("G12", "the words list reserves the bytes of the word list on disk: once, 4 bytes a word of the words field, and nothing as the list grows", ALL, [
        (FAST, "    let Some(lease) = state.reserve(std::mem::size_of::<Words>()) else { return Ok(None) };",
         "    let Some(lease) = state.reserve(std::mem::size_of::<Words>() + seg.inverted_index(fs.w[which])?.terms().num_terms() as usize * 4) else { return Ok(None) };"),
        (FAST, "        if !room(state, &mut w.lease, &mut w.bytes, key.len()) || !room(state, &mut w.lease, &mut w.ends, 1) {", "        if false {")]),
    ("G13", "a query waits while it holds cells: with no room in its search it waits (90 s) for room", ALL, [
        (FAST, "            let Some((_, y)) = victim.min_by_key(|v| v.0) else { return false };",
         "            let Some((_, y)) = victim.min_by_key(|v| v.0) else {\n                drop(m);\n                std::thread::sleep(std::time::Duration::from_secs(90));\n                return false;\n            };")]),
    ("G14", "the rule of every span of `Word` takes the lengths of the two lists as every span when they are one short", ALL, [
        (FAST, "let out: Box<dyn Scorer> = match n == seg.max_doc() {", "let out: Box<dyn Scorer> = match n + 1 >= seg.max_doc() {")]),
    ("E1", "1e-no-search-in-the-stitches", ALL, [(FAST, ".filter(|_| info.has_x[self.which])", ".filter(|_| false)")]),
    ("E2", "1e-stitches-of-the-input-only", ALL, [(FAST, ".filter(|_| info.has_x[self.which])", ".filter(|_| info.has_x[self.which] && self.which == 0)")]),
    ("E3", "1e-pieces-of-a-match-in-the-input-only: B reads the cells of the input of each segment Y only", ALL, [(FAST, "                for ywhich in 0..2 {", "                for ywhich in 0..1 {")]),
    ("E4", "1e-match-in-its-first-piece: a match of a cell is the first piece it lies in", ALL, [(FAST, "cell.ranges.push((nth(&own, j0), nth(&own, j1)));", "cell.ranges.push((nth(&own, j0), nth(&own, j0)));")]),
    ("E5", "1e-pieces-of-the-span-s-segment: B looks for the matches of the target segment only", ALL, [
        (FAST, "                if owner.own.0 > pointed.1 || owner.own.1 <= pointed.0 {", "                if self.searcher.segment_reader(owner.ord).segment_id() != seg.segment_id() || owner.own.0 > pointed.1 || owner.own.1 <= pointed.0 {")]),
    ("E6", "1e-a-match-by-its-first-piece: B takes a span whose recipe names the first piece of the match", ALL, [(FAST, "if names(&recipe, lo, hi) {", "if names(&recipe, lo, lo) {")]),
    ("E7", "1e-owner-bit-by-the-first-piece: the numbers a segment owns are taken from the first piece of each run", ALL, [
        (FAST, OWN_RANGE, "            own = Some(own.map_or((r.start, r.start + 1), |(a, b)| (a.min(r.start), b.max(r.start + 1))));")]),
    ("E8", "1e-short-search-for-long-phrases: a phrase of 10 positions or more is searched as a short one (C, no D)", ALL, [C_LONG, (FAST, D_ON, "        if false {")]),
    ("E9", "1e-phrase-first-place-only: a match in an owner is looked for at the first place of its word only", ALL, [
        (FAST, "            starts.extend(places[u0].iter().filter_map(|q| q.checked_sub(o0)));", "            starts.extend(places[u0].iter().take(1).filter_map(|q| q.checked_sub(o0)));")]),
    ("E10", "1e-candidates-input-only: D tests the input only", ALL, [(FAST, D_ON, "        if self.part.len > STITCH_PHRASE && self.which == 0 {")]),
    ("E11", "1e-candidates-own-only (and 1e-lead-own-only): a candidate of D needs every word in its own text (W is not looked at)", ALL, [
        (FAST, "if info.has_w[which] { winv.get_term_info(&Term::from_field_text(wfield, word))? } else { None }", "None")]),
    ("E12", "1e-candidate-needs-a-word-in-w: a segment with no words field has no candidate of D", ALL, [
        (FAST, "        let work = Arc::new(Mutex::new(DWork::new(", "        if !info.has_w[which] {\n            cands.clear();\n        }\n        let work = Arc::new(Mutex::new(DWork::new(")]),
    ("E13", "1e-owners-in-the-span-s-segment (as: the map of owners of D reads one segment, the first)", ALL, [
        (FAST, "        for (i, seg) in self.searcher.segment_readers().iter().enumerate() {\n            let Some(cols) = cols_of(",
         "        for (i, seg) in self.searcher.segment_readers().iter().enumerate().take(1) {\n            let Some(cols) = cols_of(")]),
    ("E14", "1e-owners-of-the-first-run: the map of owners of D has the first run of each text", ALL, [
        (FAST, "                        for v in column.values_for_doc(doc) {", "                        for v in column.values_for_doc(doc).take(1) {")]),
    ("E15", "1e-no-test-before-the-anchor: D does not test the words before the anchor", ALL, [
        (FAST, "                    if j == anchor {\n                        continue;\n                    }\n                    let (mut place, mut rel)",
         "                    if j == anchor || self.part.words[j].0 < self.part.words[anchor].0 {\n                        continue;\n                    }\n                    let (mut place, mut rel)")]),
    ("E16", "anchor-border-early: the index of D takes a place of the anchor at the last position of a piece as a place in the next piece", ALL, [
        (FAST, "let j = crate::prim::partition_point(pieces, &mut w.meter.done, |p| p.1 <= q);", "let j = crate::prim::partition_point(pieces, &mut w.meter.done, |p| p.1 <= q + 1);")]),
    ("E17", "anchor-no-own-words: D does not test the words in the piece of the anchor", ALL, [
        (FAST, "                    let Some((seg, doc, which, x)) = at else {\n                        all = false;\n                        break;\n                    };",
         "                    let Some((seg, doc, which, x)) = at else {\n                        all = false;\n                        break;\n                    };\n                    if place == at0 {\n                        continue;\n                    }")]),
    ("E18", "no-run-border: D reads the first run of a recipe only", ALL, [
        (FAST, "            recipe.extend(r.values_for_doc(d));\n            self.reader().count(TESTED, 1);",
         "            recipe.extend(r.values_for_doc(d).take(1));\n            self.reader().count(TESTED, 1);")]),
    ("E19", "no-middle: the walk of D does not go over a whole piece (forward)", ALL, [
        (FAST, "                            let Some(after) = next_place(runs, place) else { break None };", "                            let Some(after) = next_place(runs, place).filter(|_| place == at0) else { break None };")]),
    ("E20", "1e-stitch-of-seven: a stitch holds 7 positions on each side", ALL, [(PLAN, "const STITCH: u32 = 8;", "const STITCH: u32 = 7;")]),
    ("E21", "1e-no-stitch-after-a-pointer: a seam after a pointer piece gets no stitch", ALL, [(PLAN, "\n        seam[i] = !glued;", "\n        seam[i] = !glued && own(is[i - 1]);")]),
    ("E22", "1e-stitches-with-no-gap: the slots of the stitches are 16 positions apart (two stitches touch)", ALL, [
        (PLAN, "\n        let slot = (n - 1 - i) as u32 * SLOT_POSITIONS + SLOT_POSITIONS / 2;", "\n        let slot = (n - 1 - i) as u32 * 16 + 8;")]),
    ("E23", "stay-table-without-gaps: the ends of the own pieces (o_in, o_out) leave out the gap", ALL, [(PLAN, "\n            base += tokenizer::GAP as u64;", "\n            base += 0;")]),
    ("E24", "1e-seam-by-the-numbers-only: two pointers whose numbers follow each other are glued, with no look at GLUED", ALL, [
        (PLAN, "\n            !own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued)", "\n            !own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1")]),
    ("E25", "1e-stitch-from-its-first-word", ALL, None, "no code: the store's stitch takes words by their positions (plan.rs), never from the first word of a piece"),
    ("E26", "stay-output-numbers-from-first", ALL, None, "no code: the store has one counter of numbers for both texts of a span (plan.rs `next`), no number of the output from the first of the input"),
    ("E27", "1e-variant-owner-lists, 1e-anchor-in-the-first-trace-only, 1e-anchor-of-a-trace-in-one-segment", ALL, None,
     "no code: the store's D reads the anchor in the owners of each candidate's own recipe (no list of a trace, no walk of the anchor by trace); E13 and E14 plant the owners of D"),
    ("F1", "the filter of D by the stitches takes a window of 9 positions after the seam (a stitch holds 8)", ALL, [
        (FAST, "let b = part.words.partition_point(|w| (w.0 as i64) < d + 8);", "let b = part.words.partition_point(|w| (w.0 as i64) < d + 9);")]),
    ("F2", "the filter of D by the stitches puts the middle of a slot one position off", ALL, [
        (FAST, "let base = *y as i64 - half - rel;", "let base = *y as i64 - half - rel + 1;")]),
    # --- the answer as a list, the owners asked once, the places read late (D714 to D716)
    ("P1", "an owner field whose cell was asked once is never asked again (B of the later segments finds nothing in it)", NEW, [
        (FAST, "                    owner.ranges[ywhich].store(if cell.ranges.is_empty() { NONE } else { SOME }, Relaxed);", "                    owner.ranges[ywhich].store(NONE, Relaxed);")]),
    ("P2", "the list of the owners ends at the first segment that owns no piece", NEW, [
        (FAST, "            let Some(own) = yinfo.own else { continue };\n            if !room_search(self, &mut lease, &mut list, 1) {", "            let Some(own) = yinfo.own else { break };\n            if !room_search(self, &mut lease, &mut list, 1) {")]),
    ("P3", "a list that becomes bits loses the spans it had", NEW, [
        (FAST, "            v.iter().for_each(|d| {\n                b.insert(*d);\n            });\n            *self = Found::Bits(b);", "            *self = Found::Bits(b);")]),
    ("P4", "the spans of C are added to the list with no sort", NEW, [
        (FAST, "                v.extend_from_slice(more);\n                v.sort_unstable();", "                v.extend_from_slice(more);")]),
    ("P5", "a span of B goes to the end of the list, not to its place", NEW, [
        (FAST, "                    v.insert(at, d);\n                    return;", "                    v.push(d);\n                    return;")]),
    ("P6", "the scorer of a list seeks one span too far", NEW, [
        (FAST, "        self.at += self.docs[self.at..].partition_point(|d| *d < target);", "        self.at += self.docs[self.at..].partition_point(|d| *d <= target);")]),
    ("P7", "the places of a word stay from the span before (they are not read again)", NEW, [
        (FAST, "            places.iter_mut().for_each(Vec::clear);\n", "")]),
    ("P8", "the last word of a phrase is not asked for its place", NEW, [
        (FAST, "            for ((o, _), u) in part.words.iter().zip(&part.of) {\n                if starts.is_empty() {", "            for ((o, _), u) in part.words.iter().zip(&part.of).take(part.words.len() - 1) {\n                if starts.is_empty() {")]),
    ("P9", "the span that makes the list of a cell bits is not in them", NEW, [
        (FAST, "                    cell.docs.bits(max_doc, self.reader()).insert(d);", "                    cell.docs.bits(max_doc, self.reader());")]),
    ("P10", "the list of the owners reserves its bytes but is not in the list of what is alive", NEW, [
        (FAST, "        self.reader().register(Arc::downgrade(owners) as Weak<dyn Measure>);\n", "")]),
    ("P11", "an empty answer of a phrase in a text field is Tantivy's EmptyScorer (the OR of the two fields drops it, and an AND reaches a later condition over the word limit: a refusal that pieces off does not give, D718)", ["limit-empty"], [
        (FAST, "            Found::Few(docs) => Box::new(tantivy::query::ConstScorer::new(FewDocs { docs, at: 0 }, boost)),", "            Found::Few(v) if v.is_empty() => Box::new(tantivy::query::EmptyScorer),\n            Found::Few(docs) => Box::new(tantivy::query::ConstScorer::new(FewDocs { docs, at: 0 }, boost)),")]),
    ("P12", "a merge of C lets the list double its room: more bytes than the bit set that its length was tested against (D715)", ["lib-merge"], [
        (FAST, "                // The room is the length that was tested: a list that doubles can take more bytes than the bits.\n                v.reserve_exact(more.len());\n", "")]),
    ("V5", "MUST PASS: a list takes a span at any place up to 4,096 spans, not 64 (fewer bit sets, the same answers)", NEW, [
        (FAST, "const FEW_ANYWHERE: usize = 64;", "const FEW_ANYWHERE: usize = 4096;")]),
    ("V2", "MUST PASS: D tests its candidates with no filter by the stitches (slower, the same answers)", ALL, [
        (FAST, "                over_a_stitch(&self.part, &places)\n", "                over_a_stitch(&self.part, &places) || true\n")]),
    ("V1", "MUST PASS: D tests every span with a pointer that has the rarest word of the phrase, with no filter by the other words (1e-long-phrase-tests-every-candidate)", ALL, [
        (FAST, "            cands.retain(|d| lists.iter_mut().any(|l| (if l.doc() < *d { l.seek(*d) } else { l.doc() }) == *d));", "            let _ = &mut lists;")]),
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
for name in ([] if os.environ.get("NO_BASE") else RUNS):
    base, err = run(name)
    assert base is None and not isinstance(err, str), f"the unchanged code does not pass {name}: {base} {err}"
rows = []
for n, bug, runs, edits, *why_not in BUGS:
    if only and n not in only:
        continue
    if edits is None:
        rows.append({"step": "gate 4", "n": n, "bug": bug, "planted": False, "why": why_not[0], "code_at": code_at})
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
                if os.environ.get("FIRST"):
                    break
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    must_pass = n.startswith("V")
    rows.append({"step": "gate 4", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in ([] if os.environ.get("NO_BASE") else RUNS):
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
