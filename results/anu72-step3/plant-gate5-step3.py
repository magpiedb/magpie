#!/usr/bin/env python3
"""ANU-72 gate 5, step 3 (D449 to D456: the cells of a `contains` or `prefix` of several pieces, `pfast.rs`;
the matcher in steps, `expand.rs`; D of a long phrase inside the time range of its level and its work that starts
again; an owner field over the word limit matched for B alone). Plants one bug at a time, runs the tests that the
bug names, puts the files back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The
unchanged code must pass every run first, and again at the end.

C1 to C9: the cells (A, B pushed to the hits of the targets, C, the owner cells an answer waits for, an owner field
with no recipe). M1 to M4: the matcher (steps, the half of a step, positions, the order of a group). D1 to D3: D's
time range and its work. L1, L2: an owner field over the limit. V1 to V3: variants that must PASS (V2 and V3 were planted as bugs C5 and C8 first and no test failed: what they change is no answer).
N1 to N9 (2026-12-27, D711 to D713): one automaton for a query, the count that reads W from its kept list, the
look-ups of C in the stitches' list. V4 must pass.

Usage: plant-gate5-step3.py <repo> <out.json>   (ONLY=C1,M2 for some of the bugs; NO_SLOT=1: the caller holds a
slot already; NO_BASE=1: no run of the unchanged code, for the second part of a list; FIRST=1: no more runs of a
bug after the first run that catches it, so `caught_by` names that run only)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`) with its own
`CARGO_TARGET_DIR`: it edits the source. About two minutes for each bug."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
SLOT = os.path.expanduser("~/magpie-work-notes/slot.sh")
BASE = ([SLOT] if os.path.exists(SLOT) and not os.environ.get("NO_SLOT") else []) + ["nice", "-n", "15", "cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "limit": BASE + ["--test", "limit", "--", "--test-threads=2"],
    "walks": BASE + ["--test", "walks", "--", "--test-threads=2"],
    "pfast": BASE + ["--test", "pfast", "--", "--test-threads=2"],
    "fast": BASE + ["--test", "fast", "--", "--test-threads=2"],
    "automaton": BASE + ["--test", "automaton"],
}
ALL = ["limit", "walks", "pfast"]
P = "crates/core/src/pfast.rs"
E = "crates/core/src/expand.rs"
S = "crates/core/src/scan.rs"
F = "crates/core/src/fast.rs"
PR = "crates/core/src/prim.rs"
Q = "crates/core/src/query.rs"

BUGS = [
    # --- the cells (pfast.rs, scan.rs)
    ("C1", "B: the recipe of a target must have the first piece only, not the pieces lo ..= hi one after the other", ALL, [
        (P, "                            if !crate::fast::names(&recipe, lo, hi) {", "                            if !crate::fast::names(&recipe, lo, lo) {")]),
    ("C2", "a text of 10 positions is answered from the cells (a stitch holds 8 on each side)", ALL, [
        (P, "pub(crate) const MOST: u32 = 9;", "pub(crate) const MOST: u32 = 10;")]),
    ("C3", "C looks in the stitches of the other text field", ALL, [
        (P, "            true => Some(seg.inverted_index(c.fs.x[which])?),", "            true => Some(seg.inverted_index(c.fs.x[1 - which])?),")]),
    ("C4", "B pushes a hit to the same text field of a target only", ALL, [
        (P, "                        for xwhich in 0..2 {", "                        for xwhich in [which] {")]),
    ("V2", "B pushes a hit to a deleted span of a target (no answer changes: a count, a list and a sum leave deleted documents out; not tested: D320's refusal where an AND goes on by deleted documents alone)", ALL, [
        (P, "                        if t.seg.is_deleted(x) {\n                            continue;\n                        }\n", "")]),
    ("C6", "the answer of a field takes the hits of its other text field", ALL, [
        (P, "        if let Some(h) = lock(&self.hits).get(&(seg.segment_id(), which as u8)).cloned() {", "        if let Some(h) = lock(&self.hits).get(&(seg.segment_id(), 1 - which as u8)).cloned() {")]),
    ("C7", "the answer of a field does not wait for the cells of its owner fields (their hits are not pushed yet)", ALL, [
        (P, "                if !self.cell(c, p, yseg, ywhich)?.full {\n                    return Ok(None);\n                }\n", "")]),
    ("V3", "C has no check of the slot and takes dead spans (a match of at most 9 positions never lies over two slots: the check is of the layout; dead spans as V2)", ALL, [
        (P, "            if !seg.is_deleted(d) && !docs.contains(d) && starts.iter().any(|s| s / slot == (s + last) / slot) {", "            if !docs.contains(d) && !starts.is_empty() {")]),
    ("C9", "an owner field with no recipe is not answered from its cell (today's query walks its word list again)", ALL, [
        (S, "            if !owner {\n                return Ok(Answer::Today);", "            if true {\n                return Ok(Answer::Today);")]),
    # --- the matcher (expand.rs)
    ("M1", "a step made again with half its candidates starts at its second half (the first half is lost)", ALL, [
        (E, "            walks.add(HALVED, 1);\n            size = chunk.len() / 2;\n", "            walks.add(HALVED, 1);\n            size = chunk.len() / 2;\n            from = chunk[size];\n")]),
    ("M2", "a word list whose next document is the last candidate of a step is not opened for the step", ALL, [
        (E, "                if next[base[g] + wi] > last {", "                if next[base[g] + wi] >= last && last > 0 {")]),
    ("M3", "the pairs of a group of several words are not sorted", ALL, [
        (E, "                pairs[a..b].sort_unstable();", "")]),
    ("M4", "the candidates of the second step on are not looked at (one step only)", ALL, [
        (E, "        if last == u32::MAX {\n            return Ok(true);\n        }\n        from = last + 1;", "        if last == u32::MAX || from > 0 {\n            return Ok(true);\n        }\n        from = last + 1;")]),
    # --- D of a long phrase (fast.rs)
    ("D1", "D tests the candidates outside the time range of the level too (the rule of D455 off)", ["fast"], [
        (F, " && inside(*d) && r.values_for_doc(*d).next().is_some()", " && r.values_for_doc(*d).next().is_some()")]),
    ("D2", "the time range of D takes its end in (`v <= to`)", ["fast"], [
        (F, "let inside = |d: DocId| self.range == (None, None) || cols.time.first(d).is_some_and(|v| from.is_none_or(|a| v >= a) && to.is_none_or(|b| v < b));", "let inside = |d: DocId| self.range == (None, None) || cols.time.first(d).is_some_and(|v| from.is_none_or(|a| v >= a) && to.is_none_or(|b| v <= b));")]),
    ("D3", "the work of D never starts again (the rule of D454 off)", ["fast"], [
        (F, "            if w.meter.lease.bytes - w.cursor_bytes() > WORK_KEEP && (w.key != id || w.hour != hour) {", "            if false && w.meter.lease.bytes - w.cursor_bytes() > WORK_KEEP && (w.key != id || w.hour != hour) {")]),
    ("D5", "a cursor of D that starts again from its kept copy stays where it was (no rewind: the owners before it are not found)", ["fast"], [
        (PR, "        self.list = opening(|| start.clone());\n        true", "        let _ = start;\n        true")]),
    ("D4", "the range of the level is applied to the cell of A too (a span outside it is lost for B)", ["fast"], [
        (F, "            // The spans come in their order.\n            match &mut cell.docs {", "            if self.range != (None, None) && d % 2 == 0 {\n                return true;\n            }\n            // The spans come in their order.\n            match &mut cell.docs {")]),
    # --- an owner field over the limit (pfast.rs)
    ("L1", "an owner field over the limit gives no matches for B (the rule of D456 off: the scan)", ["limit"], [
        (P, "            if !push || !budget.room(&mut lease, &mut beyond, p.groups) {", "            if true || !budget.room(&mut lease, &mut beyond, p.groups) {")]),
    ("L2", "an owner field over the limit is a legal cell with its matches (its own error is lost)", ["limit"], [
        (P, "            return Ok(Cell { verdict: Verdict::Refused(m), docs: None, full, _lease: lease });", "            let _ = m;\n            return Ok(Cell { verdict: Verdict::Legal, docs: Some(docs), full, _lease: lease });")]),
    # --- one automaton, the count with the kept words of W, the look-ups of C (D711 to D713)
    ("N1", "today's query of a `contains` of one piece builds its automaton again (two builds for a text field)", ["automaton"], [
        (Q, "                Some(automaton) => Box::new(tantivy::query::RegexQuery::from_regex(automaton, fld)),", "                Some(_) => crate::contains::query(fld, words, inside, limit)?,")]),
    ("N2", "the words that only W has are not counted (the word limit counts the own words alone, and C has no word of W)", ALL, [
        (E, "                if let Some(list) = only.filter(|_| has_w) {", "                if let Some(list) = only.filter(|_| false) {")]),
    ("N3", "a word that only W has is counted but not looked up in the stitches (C has no match with it)", ALL, [
        (E, "                            n += 1;\n                            if let Some(seams) = seams.as_deref_mut() {\n                                seams.look(g, word, walks)?;\n                            }\n", "                            n += 1;\n")]),
    ("N4", "an own word of the count is not looked up in the stitches", ALL, [
        (E, "                    if let Some(seams) = seams.as_deref_mut() {\n                        seams.look(g, if take_own { a.key() } else { b.as_ref().expect(\"a word of W\").key() }, walks)?;\n                    }\n", "")]),
    ("N5", "look-ups that ran out leave the words found so far as the whole list (C does not walk, and misses the later words)", ALL, [
        (E, "        if self.left == 0 {\n            self.whole = false;\n            return Ok(());", "        if self.left == 0 {\n            return Ok(());")]),
    ("N6", "C takes the words of the count when they are not the whole list", ALL, [
        (P, "seams.filter(|s| s.whole), &mut docs)?;", "seams, &mut docs)?;")]),
    ("N7", "the kept words of W are read from the start of the first requirement for every requirement", ALL, [
        (E, "                    let start = p.starts[i].as_bytes();", "                    let start = p.starts[0].as_bytes();")]),
    ("N8", "a piece that is open on its left has its word as its start (a word of W that ends with it is not counted)", ALL, [
        (E, "let start = |w: &String, pattern: &str| if pattern.starts_with(w.as_str()) && ", "let start = |w: &String, _: &str| if ")]),
    ("N9", "the count reads the kept words of W of the other text field", ALL, [
        (P, "            true if p.any_start() => crate::fast::words_of(c.state, seg, c.fs, which)?,", "            true if p.any_start() => crate::fast::words_of(c.state, seg, c.fs, 1 - which)?,")]),
    ("N10", "a pattern whose pieces all have a start makes the kept list of W (the first `prefix` streams the whole of W, D717)", ALL, [
        (P, "            true if p.any_start() => crate::fast::words_of(c.state, seg, c.fs, which)?,", "            true if p.any_start() || p.len > 0 => crate::fast::words_of(c.state, seg, c.fs, which)?,")]),
    ("N11", "only a pattern whose pieces ALL take any start makes the kept list of W (a `contains` walks W again)", ALL, [
        (E, "        self.starts.iter().any(String::is_empty)", "        self.starts.iter().all(String::is_empty)")]),
    ("V4", "the words that the count looked up are not sorted in the order of the stitches' list (the same answers; the order saves seeks)", ALL, [
        (E, "        self.lists.iter_mut().for_each(|l| l.sort_unstable_by_key(|i| i.postings_range.start));", "")]),
    # --- a variant that must pass
    ("V1", "the candidates of the matcher are the spans with a word of ANY group (more candidates, the same answers)", ALL, [
        (E, "            cand.iter_mut().zip(&tmp).for_each(|(c, t)| *c &= *t);", "            cand.iter_mut().zip(&tmp).for_each(|(c, t)| *c |= *t);")]),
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
for name in ([] if os.environ.get("NO_BASE") else RUNS):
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
                if os.environ.get("FIRST"):
                    break
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    must_pass = n.startswith("V")
    rows.append({"step": "gate 5 step 3", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in ([] if os.environ.get("NO_BASE") else RUNS):
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
