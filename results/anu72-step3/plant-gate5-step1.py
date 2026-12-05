#!/usr/bin/env python3
"""ANU-72 gate 5, step 1 (the word limit of several pieces on the whole text of a segment: `contains::expansions`
and its call in `ScanWeight::answer`, D320, D321). Plants one bug at a time, runs the tests that the bug names, puts
the files back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The unchanged code must
pass every run first, and again at the end.

The bugs: the rows of the mutation table of the gate 5 design research (2026-12-03, section 7) that step 1 has code
for, and more of the validator's own (S1 to S18); V1 is a variant that must PASS. A row of the table with no code
in step 1 (the fast matcher of steps 2 and later) is not planted here.

Usage: plant-gate5-step1.py <repo> <out.json>   (ONLY=S1,S3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. About
two minutes for each bug (a release build of the crate and its test `limit`)."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
# Every step through the shared slot wrapper of the Mac (at most 4 heavy jobs, and only under a load of 24).
SLOT = os.path.expanduser("~/magpie-work-notes/slot.sh")
BASE = ([SLOT] if os.path.exists(SLOT) else []) + ["nice", "-n", "15", "cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "limit": BASE + ["--test", "limit", "--", "--test-threads=2"],
    "pieces": BASE + ["--test", "pieces", "--", "--test-threads=2"],
}
ONE = ["limit"]
C = "crates/core/src/contains.rs"
S = "crates/core/src/scan.rs"

CALL = "            if crate::contains::expansions(regexes, own.terms(), w.terms())?.is_none() {"
GUARD = "        if let Some(regexes) = &self.limit {"
LIMIT = "            limit: self.today.downcast_ref::<RegexPhraseQuery>().map(|q| q.regexes().map(<[_]>::to_vec)).transpose()?,"
SUM = "        sum += n;\n        if sum > u64::from(MAX_WORDS) {"

BUGS = [
    ("S1", "the limit for each requirement alone, not for their sum", ONE, [
        (C, "        let room = u64::from(MAX_WORDS) - sum;", "        let room = u64::from(MAX_WORDS);"),
        (C, SUM, "        sum += n;\n        if n > u64::from(MAX_WORDS) {")]),
    ("S2", "a requirement equal to an earlier one is not counted again", ONE, [
        (S, LIMIT, "            limit: self.today.downcast_ref::<RegexPhraseQuery>().map(|q| q.regexes().map(|r| { let t = q.phrase_terms(); r.iter().zip(&t).enumerate().filter(|(i, (_, p))| !t[..*i].contains(p)).map(|(_, (r, _))| r.clone()).collect::<Vec<_>>() })).transpose()?,")]),
    ("S3", "a word of an earlier requirement is not counted again (one set of words for all requirements)", ONE, [
        (C, "    let mut sum = 0u64;\n    for regex in regexes {", "    let mut sum = 0u64;\n    let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();\n    for regex in regexes {"),
        (C, "        let mut n = 0u64;\n        while (more_a || more_b) && n <= room {\n            n += 1;",
         "        let mut n = 0u64;\n        let mut any = false;\n        while (more_a || more_b) && n <= room {\n            any = true;\n            let key = if more_a && (!more_b || a.key() <= b.key()) { a.key().to_vec() } else { b.key().to_vec() };\n            n += u64::from(seen.insert(key));"),
        (C, "        if n == 0 {\n            return Ok(None);", "        if !any {\n            return Ok(None);")]),
    ("S4", "a word in the own list and in W is counted twice", ONE, [
        (C, "                    std::cmp::Ordering::Equal => (more_a, more_b) = (a.advance(), b.advance()),", "                    std::cmp::Ordering::Equal => more_a = a.advance(),")]),
    ("S5", "the sums of the two text fields of a segment are added", ONE, [
        (S, CALL, "            let other = (seg.inverted_index([self.fields.input, self.fields.output][1 - self.which])?, seg.inverted_index(self.fields.w[1 - self.which])?);\n"
         "            if let (Some(a), Some(b)) = (crate::contains::expansions(regexes, own.terms(), w.terms())?, crate::contains::expansions(regexes, other.0.terms(), other.1.terms())?) {\n"
         "                if a + b > u64::from(crate::contains::MAX_WORDS) {\n                    return Err(tantivy::TantivyError::InvalidArgument(format!(\"Phrase query exceeded max expansions {}\", a + b)));\n                }\n            }\n" + CALL)]),
    ("S6", "the own word list only (the gate 4 rule)", ONE, [
        (S, CALL, "            if crate::contains::expansions(regexes, own.terms(), own.terms())?.is_none() {")]),
    ("S7", "W only, not the own word list", ONE, [
        (S, CALL, "            if crate::contains::expansions(regexes, w.terms(), w.terms())?.is_none() {")]),
    ("S8", "asked only for a segment with live candidates (spans with a pointer alive)", ONE, [
        (S, GUARD, "        if let Some(regexes) = self.limit.as_ref().filter(|_| !self.candidates(seg).unwrap_or_default().is_empty()) {")]),
    ("S9", "asked for every segment of the searcher when the weight is made, not where the query reaches the text", ONE, [
        (S, "        Ok(Box::new(ScanWeight {",
         "        if let (Some(q), Some(s)) = (self.today.downcast_ref::<RegexPhraseQuery>(), scoring.searcher()) {\n"
         "            for seg in s.segment_readers() {\n"
         "                crate::contains::expansions(q.regexes()?, seg.inverted_index([self.fields.input, self.fields.output][self.which])?.terms(), seg.inverted_index(self.fields.w[self.which])?.terms())?;\n"
         "            }\n        }\n        Ok(Box::new(ScanWeight {")]),
    ("S10", "the input only: the output is not asked", ONE, [
        (S, GUARD, "        if let Some(regexes) = self.limit.as_ref().filter(|_| self.which == 0) {")]),
    ("S11", "empty requirements first: a requirement with no word is looked for before any sum (rarest first)", ONE, [
        (C, "    let mut sum = 0u64;\n    for regex in regexes {",
         "    for regex in regexes {\n        if !own.search(regex.as_ref()).into_stream()?.advance() && !w.search(regex.as_ref()).into_stream()?.advance() {\n            return Ok(None);\n        }\n    }\n    let mut sum = 0u64;\n    for regex in regexes {")]),
    ("S12", "a requirement with no word is passed over: the later ones are still counted", ONE, [
        (C, "        if n == 0 {\n            return Ok(None);\n        }", "        if n == 0 {\n            continue;\n        }")]),
    ("S13", "W of the input for both text fields", ONE, [
        (S, "seg.inverted_index(self.fields.w[self.which])?);", "seg.inverted_index(self.fields.w[0])?);")]),
    ("S14", "a sum of exactly 16,384 is refused (`>=`)", ONE, [
        (C, SUM, "        sum += n;\n        if sum >= u64::from(MAX_WORDS) {")]),
    ("S15", "the count of a requirement stops one word early", ONE, [
        (C, "        while (more_a || more_b) && n <= room {", "        while (more_a || more_b) && n < room {")]),
    ("S16", "the error with another text: not the public message of the limit", ONE, [
        (C, 'return Err(tantivy::TantivyError::InvalidArgument(format!("{TANTIVY_LIMIT} {sum}")));', 'return Err(tantivy::TantivyError::InvalidArgument(format!("too many words {sum}")));')]),
    ("S17", "no word for a requirement goes on to the fast search, today's query and the scan (they read the texts)", ONE, [
        (S, "                return Ok(Some(Box::new(EmptyScorer)));\n", "")]),
    ("S18", "the requirements in the reverse order", ONE, [
        (S, LIMIT, "            limit: self.today.downcast_ref::<RegexPhraseQuery>().map(|q| q.regexes().map(|r| r.iter().rev().cloned().collect::<Vec<_>>())).transpose()?,")]),
    ("S19", "not asked with the test switch of the scan (the forced scan)", ONE, [
        (S, GUARD, "        if let Some(regexes) = self.limit.as_ref().filter(|_| !self.every) {")]),
    ("V1", "MUST PASS: also asked for a segment with no recipe in the field (more work there, the same answers and errors)", ["limit", "pieces"], [
        (S, "        if !self.recipes(seg)? {\n            return Ok(None);\n        }\n        // The word limit",
         "        if let Some(regexes) = &self.limit {\n            let field = [self.fields.input, self.fields.output][self.which];\n"
         "            if crate::contains::expansions(regexes, seg.inverted_index(field)?.terms(), seg.inverted_index(self.fields.w[self.which])?.terms())?.is_none() {\n"
         "                return Ok(Some(Box::new(EmptyScorer)));\n            }\n        }\n"
         "        if !self.recipes(seg)? {\n            return Ok(None);\n        }\n        // The word limit")]),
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
    rows.append({"step": "gate 5 step 1", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
