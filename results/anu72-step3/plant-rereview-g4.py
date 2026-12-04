#!/usr/bin/env python3
"""ANU-72, the fixes of the re-review of gate 4 (2026-12-04, /tmp/magpie-rereview-gate4.md, MAJOR 1 and 2): each
fix planted again into the fixed code (the reverse of its fix), one at a time, with the earlier plants whose code or
tests changed (R2, R3, R6, R12, V6); the tests that the bug names must catch it. V6 and V7 must PASS. The same
runner as plant-review-g4.py (it edits the source: run it in a scratch copy, `git worktree add --detach <dir>
<commit>`), two test threads.

Usage: plant-rereview-g4.py <repo> <out.json>   (ONLY=Q1,Q7 for some of the bugs)"""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
T2 = ["--", "--test-threads=2"]
RUNS = {
    "anchors": BASE + ["--test", "anchors"] + T2,
    "admission": BASE + ["--test", "admission"] + T2,
    "budget": BASE + ["--test", "budget"] + T2,
    "fuel": BASE + ["--test", "fuel"] + T2,
    "lib": BASE + ["--lib"] + T2,
    "narrow": BASE + ["--test", "narrow"] + T2,
    "fast": BASE + ["--test", "fast"] + T2,
    "alloc": BASE + ["--test", "alloc"] + T2,
    "alloc_direct": BASE + ["--test", "alloc_direct"] + T2,
    "cold_reads": BASE + ["--test", "cold_reads"] + T2,
    "alloc_whole": BASE + ["--test", "alloc_whole"] + T2,
}
NARROW = "crates/core/src/narrow.rs"
FAST = "crates/core/src/fast.rs"
BUGS = [
    ("R2", "B2: an admission reads the request count, then adds to it in a second step (check, then add)", ["lib", "admission", "narrow", "fast"], [(FAST, "        match count.compare_exchange_weak(now, next, Relaxed, Relaxed) {", "        match {\n            count.fetch_add(n, Relaxed);\n            Ok::<usize, usize>(now)\n        } {")]),
    ("R3", "B1: the positions of a word in a text with no pointer read with no room asked (the direct path)", ["budget", "narrow", "alloc_direct"], [(NARROW, "            if !self.fw.room(m, &mut self.places[u], c.term_freq() as usize) {", "            if !self.fw.room(m, &mut self.places[u], 0) {")]),
    ("R6", "B1: a cursor of the direct path opened with no room asked", ["budget", "narrow", "alloc_direct"], [(NARROW, "                    if !fw.grow_cursor(m) {\n                        return Ok(Err(stop_of(m)));\n                    }\n                    let Some(c) = Cursor::open(&inv, &info, positions, blocks, &mut m.tank)?", "                    let Some(c) = Cursor::open(&inv, &info, positions, blocks, &mut m.tank)?")]),
    ("R12", "B1: the text of a trace id made with no room asked", ["budget", "fuel", "narrow", "alloc_direct"], [(NARROW, "        if !fw.grow(m, content) || !fw.map_entry(", "        if !fw.grow(m, 0) || !fw.map_entry(")]),
    ("Q1", "MAJOR 1: the slots, places and requirements of Lists made with no reservation", ["narrow", "alloc_direct"], [(NARROW, "        if !bytes.is_some_and(|b| fw.grow(m, b)) {", "        if !bytes.is_some_and(|b| fw.grow(m, 0 * b)) {")]),
    ("Q2", "MAJOR 1 audit: the list of keys made with no room asked", ["narrow", "alloc_direct"], [(NARROW, "        if !fw.room(&mut m, &mut keys, self.n.keys.len()) {", "        if !{\n            keys.reserve_exact(self.n.keys.len());\n            true\n        } {")]),
    ("Q3", "MAJOR 1 audit: the text of the trace key copied with no room asked", ["narrow", "alloc_direct"], [(NARROW, "                if !fw.grow(m, t.len()) {", "                if !fw.grow(m, 0) {")]),
    ("Q4", "MAJOR 1 audit: the requirements of the phrase left out of the reservation of Lists", ["narrow", "alloc_direct"], [(NARROW, "            .and_then(|b| b.checked_add(part.words.len().checked_mul(std::mem::size_of::<(u32, usize)>())?));", "            .and_then(|b| b.checked_add(0));")]),
    ("Q5", "MAJOR 1 audit: the frequencies of the anchor made with no room asked", ["narrow", "alloc_direct"], [(NARROW, "        if !self.fw.room(m, &mut freq, self.part.uniq.len()) {", "        if !{\n            freq.reserve_exact(self.part.uniq.len());\n            true\n        } {")]),
    ("Q6", "MAJOR 1 audit: the key buffer of holds grown with no room asked", ["narrow", "fast", "alloc_direct"], [(FAST, "            if !self.work_room(w, id.len() - w.key.capacity()) {", "            if !self.work_room(w, 0) {")]),
    ("Q7", "MAJOR 1 audit: the walk's cursor made with no room asked", ["narrow", "alloc_direct"], [(NARROW, "        if !fw.grow(m, crate::fast::CURSOR_BYTES) || !fw.room(m, &mut cands, info0.doc_freq as usize) {", "        if !fw.room(m, &mut cands, info0.doc_freq as usize) {")]),
    ("Q8", "MAJOR 2: the cold check of the recipes reads the column's directory and header before its charge", ["fuel", "narrow", "cold_reads"], [(FAST, "    let name = f::PIECE_COLUMNS[4 + which];\n    if !tank.pay(crate::prim::Prim::Directory, crate::prim::directory(name.len())) {\n        return Ok(None);\n    }\n    tank.read(crate::prim::READ_DIRECTORY);", "    let name = f::PIECE_COLUMNS[4 + which];\n    tank.read(crate::prim::READ_DIRECTORY);")]),
    ("Q9", "MAJOR 2: the cold check reads, THEN pays (the charge after the read)", ["fuel", "narrow", "cold_reads"], [(FAST, "    let name = f::PIECE_COLUMNS[4 + which];\n    if !tank.pay(crate::prim::Prim::Directory, crate::prim::directory(name.len())) {\n        return Ok(None);\n    }\n    tank.read(crate::prim::READ_DIRECTORY);\n    let known = match look_column(seg.fast_fields(), name)? {", "    let name = f::PIECE_COLUMNS[4 + which];\n    let look = look_column(seg.fast_fields(), name)?;\n    if !tank.pay(crate::prim::Prim::Directory, crate::prim::directory(name.len())) {\n        return Ok(None);\n    }\n    tank.read(crate::prim::READ_DIRECTORY);\n    let known = match look {")]),
    ("Q10", "the strict test: the look-up of a word's list in Lists makes a term (a buffer) with no room asked", ["narrow", "alloc_direct"], [(NARROW, "            let c = match inv.terms().get(word.as_bytes())? {", "            let c = match inv.get_term_info(&Term::from_field_text(field, word))? {")]),
    ("Q11", "the strict test: the walk of the owner map opens its list with no cursor reserved", ["narrow", "fast", "alloc_direct"], [(FAST, "            if !grow_meter_as(self, &mut w.meter, CURSOR_BYTES, Prim::RoomCursor) || !w.meter.pay(Prim::Walk, walk(info.doc_freq)) {", "            if !w.meter.pay(Prim::Walk, walk(info.doc_freq)) {")]),
    ("Q12", "the strict test: the trace-id column looked up and opened with no room asked", ["narrow", "fuel", "alloc_direct"], [(NARROW, "            if !fw.grow(m, crate::fast::LOOK_BYTES + crate::fast::READER_BYTES) {", "            if !fw.grow(m, 0) {")]),
    ("Q13", "the gate 4c review, rule 1: the setup of the slots of Lists not paid in fuel", ["fuel", "narrow"], [(NARROW, "        if !m.pay(Prim::Grow, prim::grow(3 * n + part.words.len())) {\n            return Err(Stop::Fuel);\n        }\n", "")]),
    ("Q14", "the gate 4c review, rule 1: the matcher's list for each word made with no room asked (the whole answer)", ["alloc_whole", "fast", "narrow"], [(FAST, "        if !lists.is_some_and(|b| self.search_grow(&mut tmp, b)) {", "        if !lists.is_some_and(|b| self.search_grow(&mut tmp, 0 * b)) {")]),
    ("Q15", "the gate 4c review, rule 1: D's tables of each word made with no room asked", ["alloc_whole", "fast", "narrow"], [(FAST, "        if !tables.is_some_and(|b| self.search_grow(&mut tmp, b)) {", "        if !tables.is_some_and(|b| self.search_grow(&mut tmp, 0 * b)) {")]),
    ("Q16", "the gate 4c review, rule 1: D's list of stitches for each word made with no room asked", ["alloc_whole", "fast", "narrow"], [(FAST, "            if !x.is_some_and(|b| self.search_grow(&mut tmp, b)) {", "            if !x.is_some_and(|b| self.search_grow(&mut tmp, 0 * b)) {")]),
    ("Q17", "rule 2: the kept answer of the recipe check not used (paid on every call)", ["cold_reads", "narrow"], [(FAST, "    if let Some(known) = lock(&state.recipes).get(&key) {\n        return Ok(Some(*known));\n    }\n", "")]),
    ("V6", "MUST PASS: a cursor reserves 8 KiB (more than it needs: the answers and the stops stay right)", ["budget", "narrow", "fast", "anchors", "alloc_direct"], [(FAST, "pub(crate) const CURSOR_BYTES: usize = 4096;", "pub(crate) const CURSOR_BYTES: usize = 8192;")]),
    ("V7", "MUST PASS: Lists reserves twice what it makes (the answers and the stops stay right)", ["budget", "narrow", "alloc_direct", "cold_reads"], [(NARROW, "        if !bytes.is_some_and(|b| fw.grow(m, b)) {", "        if !bytes.is_some_and(|b| b.checked_mul(2).is_some_and(|b2| fw.grow(m, b2))) {")]),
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
        rows.append({"step": os.environ.get("STEP", "re-review g4"), "n": n, "bug": bug, "planted": False, "why": why_not[0], "code_at": code_at})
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
    rows.append({"step": os.environ.get("STEP", "re-review g4"), "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
