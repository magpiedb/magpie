#!/usr/bin/env python3
"""ANU-72 gate 5, step 2, part 1 (D320 revised, D323 one walk, D324 the bound: `expand.rs` and its call in
`ScanWeight::answer`). Plants one bug at a time, runs the tests that the bug names, puts the files back. A bug is
one or more edits: each replaces `code` with `planted` in `file`. The unchanged code must pass every run first, and
again at the end.

M1 to M4 (2026-12-05): the fixes of the review of 7c048d4. P0 to P10: bugs of the fast search of a `prefix` (pfast.rs, D325); P0 is the scan of step 1 and part 1 (the
failing-first evidence of D325). W1 to W14: bugs of the one walk, the matcher, the bound and the refusal policy. W1 is the step 1 path (the kept
words not used: today's query walks the own list again): the failing-first evidence of D323. S1 to S19: the bugs of
step 1 (`plant-gate5-step1.py`) ported to `expand::walk` and the new `answer` (the code they edited moved). V1, V2:
variants that must PASS.

Usage: plant-gate5-step2.py <repo> <out.json>   (ONLY=W1,S3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. About
two minutes for each bug (a release build of the crate and its tests `limit`, `walks` and `pfast`)."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
# Every step through the shared slot wrapper of the Mac (at most 4 heavy jobs, and only under a load of 24).
SLOT = os.path.expanduser("~/magpie-work-notes/slot.sh")
BASE = ([SLOT] if os.path.exists(SLOT) else []) + ["nice", "-n", "15", "cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "limit": BASE + ["--test", "limit", "--", "--test-threads=2"],
    "walks": BASE + ["--test", "walks", "--", "--test-threads=2"],
    "pfast": BASE + ["--test", "pfast", "--", "--test-threads=2"],
    "alloc": BASE + ["--test", "alloc_gate5", "--", "--test-threads=2"],
    "unit": BASE + ["--lib", "expand::tests", "--", "--test-threads=2"],
    "pieces": BASE + ["--test", "pieces", "--", "--test-threads=2"],
}
TWO = ["limit", "walks"]
ALL = ["limit", "walks", "pfast"]
P = "crates/core/src/pfast.rs"
E = "crates/core/src/expand.rs"
S = "crates/core/src/scan.rs"

CALL = "            match crate::expand::walk(p, &inv, &w, Some(budget), keys, &self.state.walks)? {"
SUM = "        sum += n;\n        if sum > u64::from(MAX_WORDS) {"
GUARD = "        if let Some(p) = &self.pattern {\n            // `testing::IN_GATE5`"
MERGE_LOOP = "                while (more_a || more_b) && n <= room {\n                    n += 1;"
STREAMS = """                    own.terms().search(Counted { re: regex, steps: &sa, cap: ca }).into_stream()?,
                    w.terms().search(Counted { re: regex, steps: &sb, cap: cb }).into_stream()?,"""

BUGS = [
    # --- the fast search of a prefix (pfast.rs)
    ("P0", "the step 1 path: a prefix of several pieces is scanned (no fast search)", ALL, [
        (S, "            let keys = p.prefix && p.len <= crate::pfast::MOST && !self.every;", "            let keys = false;")]),
    ("P1", "B: the recipe must have the first piece only, not the pieces lo ..= hi one after the other", ALL, [
        (P, "                            if crate::fast::names(&recipe, lo, hi) {", "                            if crate::fast::names(&recipe, lo, lo) {")]),
    ("P2", "a prefix of 10 positions is answered fast (a stitch holds 8 on each side)", ALL, [
        (P, "pub(crate) const MOST: u32 = 9;", "pub(crate) const MOST: u32 = 10;")]),
    ("P3", "the words only W has are not kept: B and C look up the own words only", ALL, [
        (E, "                        if let Some(words) = words {", "                        if let Some(words) = words.as_mut().filter(|_| take_own) {")]),
    ("P4", "C looks in the stitches of the other text field", ALL, [
        (P, "        let xinv = c.seg.inverted_index(c.fs.x[c.which])?;", "        let xinv = c.seg.inverted_index(c.fs.x[1 - c.which])?;")]),
    ("P5", "B tests the recipe of the other text field", ALL, [
        (P, "        let r = &cols.r[c.which];", "        let r = &cols.r[1 - c.which];")]),
    ("P6", "B asks the owners' same text field only", ALL, [
        (P, "            for ywhich in 0..2 {", "            for ywhich in [c.which] {")]),
    ("P7", "A is left out: the own text of the field is not in the fast answer", ALL, [
        (P, "    let mut found = own.clone();", "    let mut found = BitSet::with_max_value(c.seg.max_doc());")]),
    ("P8", "C takes the matches that span two slots, and only those", ALL, [
        (P, "            if starts.iter().any(|s| s / slot == (s + last) / slot) && !found.contains(d) {", "            if starts.iter().any(|s| s / slot != (s + last) / slot) && !found.contains(d) {")]),
    ("P9", "every requirement looks up the kept words of the first pattern", ALL, [
        (P, "    for (bytes, ends) in keys {", "    for (bytes, ends) in std::iter::repeat_n(&keys[0], keys.len()) {")]),
    ("P10", "B's ranges: the last piece of a match is the piece of its first word", ALL, [
        (P, "            let (j0, j1) = (piece(s), piece(s + last));", "            let (j0, j1) = (piece(s), piece(s));")]),
    # --- the one walk, the matcher, the bound, the policy
    ("W1", "the step 1 path: the kept words are not used, today's query walks the own list again", ALL, [
        (S, CALL, CALL.replace("Some(budget)", "None"))]),
    ("W2", "a field with a recipe and no live candidate: today's query answers (a second walk)", ALL, [
        (S, "            (c, Some((own, lease))) if c.is_empty() => Ok(Some(self.kept(own, lease, boost))),",
         "            (c, Some(_)) if c.is_empty() => Ok(None),")]),
    ("W3", "the own answer drops deleted documents (an AND stops where pieces off goes on)", ALL, [
        (E, "&infos, true, |_| true, budget, &mut lease, walks, |d, _| {", "&infos, true, |d| !seg.is_deleted(d), budget, &mut lease, walks, |d, _| {")]),
    ("W4", "a pattern that comes again is walked again", ALL, [
        (E, "        let n = match counted[g] {", "        let n = match None::<u64> {")]),
    ("W5", "the positions of a group of several words are not sorted and made unique", ALL, [
        (E, "                out.sort_unstable();\n                out.dedup();\n", "")]),
    ("W6", "the list of words read whole is not sorted by document", ALL, [
        (E, "    u.sparse.sort_unstable();\n", "")]),
    ("W7", "two requirements at one offset: only the first is asked", ALL, [
        (E, "            if offsets.iter().zip(group).all(|(o, g)| s.checked_add(*o).is_some_and(|x| places[*g].binary_search(&x).is_ok())) {",
         "            if offsets.iter().zip(group).enumerate().filter(|(i, (o, _))| *i == 0 || offsets[*i - 1] != **o).all(|(_, (o, g))| s.checked_add(*o).is_some_and(|x| places[*g].binary_search(&x).is_ok())) {")]),
    ("W8", "the words in 100 documents or more (cursors) give no positions", ALL, [
        (E, "            for l in u.dense.iter_mut() {", "            for l in u.dense.iter_mut().take(0) {")]),
    ("W10", "the steps of a walk are not counted", ALL, [
        (E, "        self.steps.set(self.steps.get() + 1);\n", "")]),
    ("W11", "the cap of a walk is not an error (the walk ends early, its count is short)", ALL, [
        (E, "                if sa.get() > ca || sb.get() > cb {", "                if false {")]),
    ("W12", "the cap of a walk is one letter a word (below the letters of real lists)", ALL, [
        (E, "        0 => WORD_CAP,", "        0 => 1,")]),
    ("W13", "no room in the middle of a list: the words kept so far are used (a part of them)", ALL, [
        (E, "                                true => lists[g].push(a.value().clone()),\n                                false => full = true,", "                                true => lists[g].push(a.value().clone()),\n                                false => {}")]),
    ("W14", "the walks of today's query are not counted", ALL, [
        (S, "            self.state.walks.add(crate::expand::TODAY, p.regexes.len() as u64);\n", "")]),
    # --- step 1's bugs, ported to expand::walk and the new answer
    ("S1", "the limit for each requirement alone, not for their sum", ALL, [
        (E, "                let room = u64::from(MAX_WORDS) - sum;", "                let room = u64::from(MAX_WORDS);"),
        (E, SUM, "        sum += n;\n        if n > u64::from(MAX_WORDS) {")]),
    ("S3", "a word of an earlier requirement is not counted again (one set of words for all requirements)", ALL, [
        (E, "    let mut counted: Vec<Option<u64>> = vec![None; p.groups];", "    let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();\n    let mut counted: Vec<Option<u64>> = vec![None; p.groups];"),
        (E, MERGE_LOOP, "                while (more_a || more_b) && n <= room {\n                    let key = if more_a && (!more_b || a.key() <= b.key()) { a.key().to_vec() } else { b.key().to_vec() };\n                    n += u64::from(seen.insert(key));")]),
    ("S4", "a word in the own list and in W is counted twice", ALL, [
        (E, "                            std::cmp::Ordering::Equal => {\n                                more_b = b.advance();\n                                true\n                            }",
         "                            std::cmp::Ordering::Equal => true,")]),
    ("S5", "the sums of the two text fields of a segment are added", ALL, [
        (S, CALL, "            let other = (seg.inverted_index([self.fields.input, self.fields.output][1 - self.which])?, seg.inverted_index(self.fields.w[1 - self.which])?);\n"
         "            let (wa, wb) = (crate::expand::walk(p, &inv, &w, None, false, &self.state.walks)?, crate::expand::walk(p, &other.0, &other.1, None, false, &self.state.walks)?);\n"
         "            if let (crate::expand::Walk::Legal(_), crate::expand::Walk::Legal(_)) = (&wa, &wb) {\n"
         "                if crate::expand::sum_of(p, &inv, &w)? + crate::expand::sum_of(p, &other.0, &other.1)? > u64::from(crate::contains::MAX_WORDS) {\n"
         "                    return Err(tantivy::TantivyError::InvalidArgument(\"Phrase query exceeded max expansions 0\".into()));\n                }\n            }\n" + CALL),
        (E, "/// The union of the lists of the words of one group",
         "pub(crate) fn sum_of(p: &Pattern, own: &InvertedIndexReader, w: &InvertedIndexReader) -> tantivy::Result<u64> {\n"
         "    let mut sum = 0;\n    for r in &p.regexes {\n        let mut seen = std::collections::BTreeSet::new();\n"
         "        for d in [own, w] {\n            let mut s = d.terms().search(r.as_ref()).into_stream()?;\n            while s.advance() {\n                seen.insert(s.key().to_vec());\n            }\n        }\n        sum += seen.len() as u64;\n    }\n    Ok(sum)\n}\n\n"
         "/// The union of the lists of the words of one group")]),
    ("S6", "the own word list only (the gate 4 rule)", ALL, [
        (E, STREAMS, STREAMS.replace("w.terms().search(Counted { re: regex, steps: &sb, cap: cb })", "own.terms().search(Counted { re: regex, steps: &sb, cap: cb })"))]),
    ("S7", "W only, not the own word list", ALL, [
        (E, STREAMS, STREAMS.replace("own.terms().search(Counted { re: regex, steps: &sa, cap: ca })", "w.terms().search(Counted { re: regex, steps: &sa, cap: ca })"))]),
    ("S8", "asked only for a segment with live candidates (spans with a pointer alive)", ALL, [
        (S, GUARD, "        if let Some(p) = self.pattern.as_ref().filter(|_| !self.candidates(seg).unwrap_or_default().is_empty()) {\n            // `testing::IN_GATE5`")]),
    ("S9", "asked for every segment of the searcher when the weight is made, not where the query reaches the text", ALL, [
        (S, "        Ok(Box::new(ScanWeight {\n            // The fast search, but",
         "        if let (Some(p), Some(s)) = (&self.pattern, scoring.searcher()) {\n"
         "            for seg in s.segment_readers() {\n"
         "                crate::expand::walk(p, &*seg.inverted_index([self.fields.input, self.fields.output][self.which])?, &*seg.inverted_index(self.fields.w[self.which])?, None, false, &self.state.walks)?;\n"
         "            }\n        }\n        Ok(Box::new(ScanWeight {\n            // The fast search, but")]),
    ("S10", "the input only: the output is not asked", ALL, [
        (S, GUARD, "        if let Some(p) = self.pattern.as_ref().filter(|_| self.which == 0) {\n            // `testing::IN_GATE5`")]),
    ("S11", "empty requirements first: a requirement with no word is looked for before any sum (rarest first)", ALL, [
        (E, "    for (i, regex) in p.regexes.iter().enumerate() {\n        let g = p.group[i];",
         "    for regex in &p.regexes {\n        if !own.terms().search(regex.as_ref()).into_stream()?.advance() && !w.terms().search(regex.as_ref()).into_stream()?.advance() {\n            return Ok(Walk::Empty);\n        }\n    }\n"
         "    for (i, regex) in p.regexes.iter().enumerate() {\n        let g = p.group[i];")]),
    ("S12", "a requirement with no word is passed over: the later ones are still counted", ALL, [
        (E, "        if n == 0 {\n            return Ok(Walk::Empty);\n        }", "        if n == 0 {\n            continue;\n        }")]),
    ("S13", "W of the input for both text fields", ALL, [
        (S, "            let (inv, w) = (seg.inverted_index(field)?, seg.inverted_index(self.fields.w[self.which])?);", "            let (inv, w) = (seg.inverted_index(field)?, seg.inverted_index(self.fields.w[0])?);")]),
    ("S14", "a sum of exactly 16,384 is refused (`>=`)", ALL, [
        (E, SUM, "        sum += n;\n        if sum >= u64::from(MAX_WORDS) {")]),
    ("S15", "the count of a requirement stops one word early", ALL, [
        (E, "                while (more_a || more_b) && n <= room {", "                while (more_a || more_b) && n < room {")]),
    ("S16", "the error with another text: not the public message of the limit", ALL, [
        (E, 'return Err(tantivy::TantivyError::InvalidArgument(format!("{TANTIVY_LIMIT} {sum}")));', 'return Err(tantivy::TantivyError::InvalidArgument(format!("too many words {sum}")));')]),
    ("S17", "no word for a requirement goes on to the fast search, the own answer and the scan (they read the texts)", ALL, [
        (S, "                crate::expand::Walk::Empty => return Ok(Some(Box::new(EmptyScorer))),\n", "                crate::expand::Walk::Empty => {}\n")]),
    ("S18", "the requirements in the reverse order", ALL, [
        (E, "    for (i, regex) in p.regexes.iter().enumerate() {\n        let g = p.group[i];", "    for (i, regex) in p.regexes.iter().enumerate().rev() {\n        let g = p.group[i];")]),
    ("S19", "not asked with the test switch of the scan (the forced scan)", ALL, [
        (S, GUARD, "        if let Some(p) = self.pattern.as_ref().filter(|_| !self.every) {\n            // `testing::IN_GATE5`")]),
    # --- the review of 7c048d4 (2026-12-05): the leases of the answers, the reservations, the cap after lowercasing
    ("M1", "the own answer gives its lease back when it is returned (its scorer holds no reservation)", ["limit", "walks"], [
        (E, "    Ok(Some((out, lease)))", "    drop(lease);\n    Ok(Some((out, budget.lease())))")]),
    ("M2", "the answer of the fast prefix gives its lease back when it is returned", ["pfast"], [
        (P, "    Ok(Some((found, lease)))", "    drop(lease);\n    Ok(Some((found, budget.lease())))")]),
    ("M3", "the (document, position) pairs of the words read whole are not reserved", ["alloc", "walks"], [
        (E, " || !budget.room(lease, &mut u.sparse, l.term_freq() as usize)", "")]),
    ("M4", "the cap of a walk is 256 letters a word (the bytes of a word before it is lowercased)", ["limit", "unit"], [
        (E, "pub(crate) const WORD_CAP: u64 = (crate::tokenizer::MAX_WORD_BYTES as u64 - 1) * 3 / 2 + 1;", "pub(crate) const WORD_CAP: u64 = crate::tokenizer::MAX_WORD_BYTES as u64;")]),
    # --- variants that must pass
    ("V1", "MUST PASS: the own answer collects every start of a document (more work, the same documents)", ALL + ["pieces"], [
        (E, "&infos, true, |_| true, budget, &mut lease, walks, |d, _| {", "&infos, false, |_| true, budget, &mut lease, walks, |d, _| {")]),
    ("V2", "MUST PASS: words in fewer than 50 documents are read whole (more cursors, the same answers)", ALL + ["pieces"], [
        (E, "const SPARSE: u32 = 100;", "const SPARSE: u32 = 50;")]),
    ("V3", "MUST PASS: B does not skip a range whose first piece no span of X points to (its list of r_piece is empty)", ALL + ["pieces"], [
        (P, "                    if lo < pointed.0 || lo > pointed.1 || !bits.has(lo) {", "                    if false {")]),
]


def run(name):
    """-> ([failed tests] or None when the run passed, why)."""
    p = subprocess.Popen(RUNS[name], cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=10800)  # the wait for a slot counts too
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
        p.communicate()
        return ["(the run did not end in 3 hours: a test hangs)"], []
    if "error: could not compile" in text or "error[E" in text:
        return None, text[-3000:]
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    assert (p.returncode == 0) == (not failed), f"exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
    # The first line of each failure: where and why (the texts are made-up words).
    why = [f"{at}: {msg[:240]}" for at, msg in re.findall(r"panicked at (\S+):\n(.{0,300})", text)]
    return (failed or None), why


only = [x for x in os.environ.get("ONLY", "").split(",") if x]
code_at = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
for name in RUNS:
    base, err = run(name)
    assert base is None and not isinstance(err, str), f"the unchanged code does not pass {name}: {base} {err}"
rows = []
for n, bug, runs, edits in BUGS:
    if only and n not in only:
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
    rows.append({"step": "gate 5 step 2", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
