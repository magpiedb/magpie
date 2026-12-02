#!/usr/bin/env python3
"""ANU-72 build step 3, change 3b-2 (the pointer writer). Plants one bug at a time, runs the tests that the bug
names, puts the files back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The unchanged
code must pass every run first, and again at the end.

The bugs are the table of the design for 3b-2 (docs/DESIGN-PIECES.md, "Change 3b-2"), 1 to 21; 15 and 20 have two
forms (a, b). 22 is the code before this change in what it writes (every text whole): the evidence that each test of
the writer fails without it.

Usage: plant-3b2.py <repo> <out.json>   (ONLY=1,3 for some of the bugs; ONLY=15 runs 15a and 15b)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. Three to
five minutes for each bug."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH", "MODEL_SEED"]:
    env.pop(name, None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=4"],
    "model": BASE + ["--test", "model", "--", "model_cut", "model_rebuild"],
    "unit": BASE + ["--lib", "--", "plan::tests"],
    "previews": BASE + ["--test", "previews", "--", "fifty_rows_with_an_own_han_start_and_a_pointer"],
    "pieces": BASE + ["--test", "pieces", "--", "the_option_makes_pointers_and_changes_no_answer"],
}
STORE = "crates/core/src/store.rs"
PLAN = "crates/core/src/plan.rs"
PM = ["pointers", "model"]

BUGS = [
    ("1", "a replaced text that a span points to gets fresh numbers and its hour is not dirty: row 1 marks no hour when it cannot prove", PM, [
        (STORE, "                            if !proved {\n                                dirty_hours.push((old_hour, 16));",
         "                            if false && !proved {\n                                dirty_hours.push((old_hour, 16));")]),
    ("2", "POINTED is not set for a pointer of the same commit: only an entry of an earlier batch gets it", PM, [
        (PLAN, "            if !e.at.is_some_and(|(b, item, ..)| b == here.batch && item == here.item) {",
         "            if !e.at.is_some_and(|(b, ..)| b == here.batch) {")]),
    ("3", "a span that moves to another hour leaves its old hour clean: the lost texts and the hard hours of row 2 are taken in the NEW hour", PM, [
        (STORE, "pending_old.iter().filter_map(|x| x.pieces.as_deref().map(|pp| (x.started_at.div_euclid(HOUR_MS), *pp))).collect();",
         "pending_old.iter().filter_map(|x| x.pieces.as_deref().map(|pp| (hour, *pp))).collect();"),
        (STORE, "Some(pp) => lost.push((x.started_at.div_euclid(HOUR_MS), *pp)),", "Some(pp) => lost.push((hour, *pp)),"),
        (STORE, "dirty_hours.extend(hard.into_iter().map(|h| (h, 17)));", "dirty_hours.extend(hard.into_iter().map(|_| (hour, 17)));")]),
    ("4", "the table outlives delete_trace: the trace written again after the delete keeps the tables it had (pending, or of the cache)", PM, [
        (STORE, "                self.pending.insert(trace_id, PendingTrace { reset: true, ..Default::default() });",
         "                let old = self.pending.remove(&trace_id).and_then(|p| p.tables).or_else(|| self.cache.traces.get_mut(&trace_id).and_then(|c| c.facts.tables.take()));\n"
         "                self.pending.insert(trace_id, PendingTrace { reset: true, decided: old.is_some(), tables: old, ..Default::default() });")]),
    ("5", "a trace that was not in the cache makes a pointer: it gets a new table", PM, [
        (STORE, "{ self.cache.traces.get_mut(&trace_id).and_then(|c| c.facts.tables.take()) };",
         "{ Some(self.cache.traces.get_mut(&trace_id).and_then(|c| c.facts.tables.take()).unwrap_or_else(|| Tables::new(self.table_limit))) };")]),
    ("6", "on a miss the look in the word list of r_piece is left out: row 2 proves every old version", PM, [
        (STORE, "                            let (hard, proved) = self.row2(&trace_id, &fact.span_id)?;",
         "                            let (hard, proved): (Vec<i64>, u64) = (Vec::new(), 0);")]),
    ("7", "a pending fact of a dirty hour is looked up in the index as an old committed version (row 2 for a pending version with no known piece part)", PM, [
        (STORE, "                        let mut row2 = false;\n",
         "                        let mut row2 = pending_old.iter().any(|x| x.pieces.is_none());\n")]),
    ("8", "a missing entry below the stop place is taken as no pointer", ["unit", "pointers", "model"], [
        (PLAN, "                None if below(n) => return false,", "                None if false && below(n) => return false,")]),
    ("9", "the table grows over its limit inside one batch: the limit is looked at only for the first span of a batch", PM, [
        (PLAN, "        if tables.stop.is_some() || tables.entries >= limit {", "        if tables.stop.is_some() || (tables.entries >= limit && here.item == 0) {")]),
    ("10", "a new text points to a piece of the version it replaces: a proved row 1 takes no entry out", PM, [
        (PLAN, "        for n in first..first + count as u64 {\n            if let Some(e) = t.entries.remove(&n) {",
         "        for n in (first..first + count as u64).filter(|_| false) {\n            if let Some(e) = t.entries.remove(&n) {")]),
    ("11", "the table of an hour is kept when the hour gets dirty (and when it is rebuilt): make_plain does nothing", PM, [
        (PLAN, "        if let Some(Hour::Table(t)) = self.hours.insert(hour, Hour::Plain) {",
         "        if let Some(Hour::Table(t)) = self.hours.get(&hour).filter(|_| false) {")]),
    ("12", "a PLAIN hour gets a piece column: the plan gives a PLAIN hour a new table", PM, [
        (PLAN, "    let table = match tables.hours.entry(hour).or_insert_with(|| Hour::Table(Table::default())) {",
         "    let table = match tables.hours.entry(hour).and_modify(|h| if matches!(h, Hour::Plain) { *h = Hour::Table(Table::default()) }).or_insert_with(|| Hour::Table(Table::default())) {")]),
    ("13", "an upsert of a span id with two copies checks one copy (of the cache)", PM, [
        (STORE, "                                    for x in c.facts.copies(&fact.span_id) {", "                                    for x in c.facts.copies(&fact.span_id).into_iter().take(1) {")]),
    ("14", "no gap between two own runs", PM, [
        (PLAN, "        if last_own.is_some_and(|l| l + 1 != i) {", "        if false && last_own.is_some_and(|l| l + 1 != i) {")]),
    ("15a", "W has all words (of the own pieces too)", PM, [
        (PLAN, "    let w: Vec<&str> = pointer_words.difference(&own_words).copied().collect();", "    let w: Vec<&str> = pointer_words.union(&own_words).copied().collect();")]),
    ("15b", "W has only the words of the first pointer piece", PM, [
        (PLAN, "            i if i < n => drop(pointer_words.insert(w.3.as_str())),",
         "            i if i < n && Some(i) == (0..n).find(|k| !own(is[*k])) => drop(pointer_words.insert(w.3.as_str())),\n            i if i < n => {}")]),
    ("16", "a seam gets no stitch when an earlier span has the same seam (the rule of step 1f)", PM, [
        (PLAN, "    for i in (1..n).filter(|i| seam[*i]) {",
         "    static SEEN: std::sync::Mutex<BTreeSet<(u64, u64)>> = std::sync::Mutex::new(BTreeSet::new());\n"
         "    for i in (1..n).filter(|i| seam[*i] && SEEN.lock().unwrap().insert((number[*i - 1], number[*i]))) {")]),
    ("17", "a glued pair of two pointers gets no check of GLUED: two pieces of two owners with numbers that follow each other get no stitch", PM, [
        (PLAN, " && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued)", " && number[i] == number[i - 1] + 1")]),
    ("18", "the preview is stored only when the text starts with a pointer", ["previews", "pointers", "model"], [
        (PLAN, "        if text[..start(i)].chars().nth(KEPT_PREVIEW_CHARS - 1).is_none() {", "        if start(i) == 0 {")]),
    ("19", "a table hit in the same batch does not compare bytes", PM, [
        (PLAN, ".is_some_and(|t| &t[from as usize..to as usize] == bytes(i))", ".is_some_and(|t| t.len() >= (to - from) as usize)")]),
    ("20a", "after the numbers ran out, a text is cut: the plan runs with the counter at 2^56", PM, [
        (STORE, "                    let on = self.pieces && self.next_piece < MAX_PIECE;", "                    let on = self.pieces;")]),
    ("20b", "with the option off a text is cut: a store with pieces off cuts and plans", ["pointers", "pieces"], [
        (STORE, "        let hasher = cut.then(|| Arc::new(crate::cut::PieceHasher::default()));", "        let hasher = Some(Arc::new(crate::cut::PieceHasher::default()));"),
        (STORE, "                        if !std::mem::replace(&mut p.decided, true) && self.pieces {", "                        if !std::mem::replace(&mut p.decided, true) {"),
        (STORE, "                    let on = self.pieces && self.next_piece < MAX_PIECE;", "                    let on = self.next_piece < MAX_PIECE;")]),
    ("21", "r_in is left out for a text with a pointer to the span itself (a piece of the text a second time)", PM, [
        (PLAN, "    let pointed = is.iter().any(|x| !own(*x));", "    let pointed = is.iter().any(|x| matches!(x, Is::Pointer(_)));")]),
    ("22", "the code before change 3b-2 in what it writes: no text is planned, every cut text is written whole (no piece, no pointer)", ["pointers", "model", "pieces"], [
        (STORE, "                                    let planned = plan(tables, hour, &c, &here, &mut self.next_piece);",
         "                                    let planned = Some(()).filter(|_| false).and_then(|_| plan(tables, hour, &c, &here, &mut self.next_piece));")]),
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
for n, bug, runs, edits in BUGS:
    if only and n not in only and n.rstrip("ab") not in only:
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
    rows.append({"step": "3b-2", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
