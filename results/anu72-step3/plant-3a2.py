#!/usr/bin/env python3
"""ANU-72 build step 3, change 3a-2 (the dirty mark and the rebuild, forced by the test hook `testing::DIRTY`, with
every piece still own). Plants one bug at a time, runs the tests, puts the files back. A bug is one or more edits:
each replaces `code` with `planted` in `file`. The unchanged code must pass first, and again at the end.

Bugs 1 to 12 and 14 to 16 are the bugs of the table in docs/DESIGN-PIECES.md section 13, "Change 3a-2", with the
numbers of the table (13 is of gate 3b: it needs the resolver of owners). Bugs of the table that name two faults are
two or three rows here: 17 and 18 are the second fault of 6 (the lines of the hour at the ends of `i64`, in two
forms), 19 and 20 are 8 for two more fields, 21 is the second fault of 15 (a new trace number). 22 to 29 are more
bugs of the same code and of its hook (27: an error of a rebuild; 28: a panic in one; 29: the seed of the hook).
30 to 32 are of part 2: the schema test of the copy list (after the review of part 1), and the two privacy tests
with forced rebuilds and the spool (31, 32). A bug can name its runs. Bug 16 is planted for `r_in_end` and `r_out_end` only: no writer makes a stored preview
(`pv_in`) before gate 3b.

The runs: `tests/rebuild.rs`, and `model_rebuild` of `tests/model.rs` (check 5 of 12.1); for some bugs the unit
test of the copy list, or the two privacy tests (`tests/delete.rs`, `tests/mask.rs`).
Usage: plant-3a2.py <repo> <out.json>   (ONLY=3,14 for some of the bugs; RUNS=model_rebuild for some of the runs)
Nothing else may build in the checkout while it runs. About 3 minutes for each bug. A run that does not end in 15
minutes is stopped (its own processes only)."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH", "MODEL_SEED"]:
    env.pop(name, None)
RUNS = [
    ("rebuild", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "rebuild"]),
    ("model_rebuild", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "model_rebuild"]),
    ("unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "a_rebuild_copies"]),
    ("privacy", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "delete", "--test", "mask", "--", "the_bytes_are_gone", "nothing_private"]),
]
CORE = ["rebuild", "model_rebuild"]  # the runs of a bug that names none
if os.environ.get("RUNS"):  # RUNS=model_rebuild: some of the runs only
    RUNS = [r for r in RUNS if r[0] in os.environ["RUNS"].split(",")]
WAL = "crates/core/src/wal.rs"
STORE = "crates/core/src/store.rs"
COMMITTED = """                            if inside && !column_text(&ids, doc)?.is_some_and(|id| p.replaced.contains(&id)) {
                                committed.push((ord, doc));
                            }
"""
LISTS = "            let (mut committed, mut visits): (Vec<(usize, DocId)>, usize) = (Vec::new(), 0);\n"
DELETE = "            self.index.delete_query(Box::new(BooleanQuery::intersection(gone)))?;\n"
RANGE = "            gone.extend(time_range(fs.started_at, from, to));\n"
LINES = "            let (from, to) = (hour.checked_mul(HOUR_MS), hour.checked_add(1).and_then(|h| h.checked_mul(HOUR_MS)));\n"
COPY = "                let (new, bytes) = copy_document(&fs, &stored.get(doc)?, columns, doc);\n"
LAST_ADD = """                testing::REBUILD_DONE[9].fetch_max(at.len as u64, Relaxed);
            }
"""
KILL_POINT = "                if std::mem::replace(&mut added, 1) > 0 {\n                    testing::abort_in_rebuild(1);\n                }\n"
PENDING_ADD = "                doc.add_u64(fs.trace_num, num);\n" + KILL_POINT + """                self.index.add_document(doc)?;
                self.count_rebuild(3, 1);
"""
NUMBER = "        if let Some(n) = column.first(doc) {\n            new.add_u64(*field, n);"
FLAG = "        if let Some(b) = column.first(doc) {\n            new.add_bool(*field, b);"
TEXT_FIELD = "        if let Some(which) = (0..2).find(|&i| field == [fs.input, fs.output][i] || field == fs.r_end[i]) {\n"
INSIDE = "                            let inside = time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour);\n"
MARK_HOUR = "                    let hour = fact.started_at.div_euclid(HOUR_MS);\n"

BUGS = [
    (1, "a rebuild reads one document for each span id", [
        (STORE, LISTS, LISTS + "            let mut seen: HashSet<String> = HashSet::new();\n"),
        (STORE, COMMITTED, """                            let id = column_text(&ids, doc)?.unwrap_or_default();
                            if inside && !p.replaced.contains(&id) && seen.insert(id) {
                                committed.push((ord, doc));
                            }
""")]),
    (2, "a rebuild leaves out the pending spans of the hour", [
        (STORE, "            for at in pending {\n", "            for at in pending.into_iter().take(0) {\n")]),
    (3, "a rebuild adds a committed document whose span id is in `replaced`", [
        (STORE, COMMITTED, """                            if inside && (true || !column_text(&ids, doc)?.is_some_and(|id| p.replaced.contains(&id))) {
                                committed.push((ord, doc));
                            }
""")]),
    (4, "the delete of a rebuild is given after its adds", [
        (STORE, DELETE + "            testing::abort_in_rebuild(0);\n", "            testing::abort_in_rebuild(0);\n"),
        (STORE, LAST_ADD, LAST_ADD + DELETE)]),
    (5, "the delete of a rebuild has no hour (it kills the trace)", [
        (STORE, RANGE, "            let _ = (from, to);\n")]),
    (6, "the hour of the delete of a rebuild is a closed range (it takes the first millisecond of the next hour)", [
        (STORE, RANGE, "            gone.extend(time_range(fs.started_at, from, to.map(|t| t + 1)));\n")]),
    (7, "a committed document goes through `from_doc` and `to_doc`", [
        (STORE, COPY, """                let (new, bytes) = {
                    let d: TantivyDocument = stored.get(doc)?;
                    let span = fs.from_doc(&d)?;
                    let bytes = span.input.len() + span.output.len();
                    let mut new = fs.to_doc(span, None)?.0;
                    new.add_u64(fs.trace_num, num);
                    let _ = (columns, copy_document);
                    (new, bytes)
                };
""")]),
    (8, "a field that is not stored is left out of the copy: `trace_num`", [
        (STORE, NUMBER, "        if let Some(n) = column.first(doc).filter(|_| *field != fs.trace_num) {\n            new.add_u64(*field, n);")]),
    (9, "a rebuild calls `Facts::take` for the pending spans of its hour (the summary, the saved sums and the session row move)", [
        (STORE, LAST_ADD, LAST_ADD + """            let ids: Vec<String> = self.pending[&trace_id].facts.iter().filter(|x| x.started_at.div_euclid(HOUR_MS) == hour).map(|x| x.span_id.clone()).collect();
            for id in ids {
                self.pending.get_mut(&trace_id).expect("the trace is pending").facts.take(&id);
            }
""")]),
    (10, "a rebuild counts its documents in `Writer::spans` and `text_bytes`", [
        (STORE, "                self.count_rebuild(2, 1);\n", "                self.count_rebuild(2, 1);\n                self.spans += 1;\n                self.text_bytes += bytes as u64;\n"),
        (STORE, "                self.count_rebuild(3, 1);\n", "                self.count_rebuild(3, 1);\n                self.spans += 1;\n                self.text_bytes += bytes as u64;\n")]),
    (11, "a write to a dirty hour is also given to the index after the delete of the rebuild (a span two times)", [
        (STORE, PENDING_ADD, PENDING_ADD.replace("                self.index.add_document(doc)?;\n", "                self.index.add_document(doc.clone())?;\n                self.index.add_document(doc)?;\n"))]),
    (12, "after a `delete_trace` a rebuild adds the committed documents again", [
        (STORE, "            if !p.reset {\n                for (ord, seg) in searcher.segment_readers().iter().enumerate() {", "            if !p.reset || p.reset {\n                for (ord, seg) in searcher.segment_readers().iter().enumerate() {")]),
    (14, "two marks of one hour give two rebuilds in one commit", [
        (STORE, "        todo.sort_unstable();\n        let fs = self.fields;", "        todo.sort_unstable();\n        todo = todo.iter().flat_map(|t| [t.clone(), t.clone()]).collect();\n        let fs = self.fields;")]),
    (15, "a pending span that a rebuild writes again gets no `trace_num`", [
        (STORE, PENDING_ADD, PENDING_ADD.replace("                doc.add_u64(fs.trace_num, num);\n", "                let _ = num;\n"))]),
    (16, "the copy of a committed document also copies `r_in_end` and `r_out_end`", [
        (STORE, TEXT_FIELD, "        if let Some(which) = (0..2).find(|&i| field == [fs.input, fs.output][i]) {\n")]),
    (17, "bug 6, second fault: the lines of the hour wrap at the ends of `i64`", [
        (STORE, LINES, "            let (from, to) = (Some(hour.wrapping_mul(HOUR_MS)), Some(hour.wrapping_add(1).wrapping_mul(HOUR_MS)));\n")]),
    (18, "bug 6, second fault, another form: the lines of the hour stop at the ends of `i64` (the span at `i64::MAX` is outside its hour)", [
        (STORE, LINES, "            let (from, to) = (Some(hour.saturating_mul(HOUR_MS)), Some(hour.saturating_add(1).saturating_mul(HOUR_MS)));\n")]),
    (19, "bug 8 for another field: `has_error` is left out of the copy", [
        (STORE, FLAG, "        if let Some(b) = column.first(doc).filter(|_| *field != fs.has_error) {\n            new.add_bool(*field, b);")]),
    (20, "bug 8 for another field: `total_tokens` is left out of the copy", [
        (STORE, NUMBER, "        if let Some(n) = column.first(doc).filter(|_| *field != fs.total_tokens) {\n            new.add_u64(*field, n);")]),
    (21, "bug 15, second fault: a pending span that a rebuild writes again gets a new trace number", [
        (STORE, PENDING_ADD, PENDING_ADD.replace("                doc.add_u64(fs.trace_num, num);\n", "                let _ = num;\n                doc.add_u64(fs.trace_num, self.next_num);\n                self.next_num += 1;\n"))]),
    (22, "the hour of a committed document is made by a division that rounds to zero (a span at -1 is taken into hour 0)", [
        (STORE, INSIDE, "                            let inside = time.first(doc).is_some_and(|t| t / HOUR_MS == hour);\n")]),
    (23, "the hour of the mark is made by a division that rounds to zero (a span at -1 marks hour 0, and no rebuild adds it)", [
        (STORE, MARK_HOUR, "                    let hour = fact.started_at / HOUR_MS;\n")]),
    (24, "the copy of a committed document adds its two texts after every other stored value", [
        (STORE, "    let (mut new, mut done, mut bytes) = (TantivyDocument::default(), [false; 2], 0);\n", "    let (mut new, mut done, mut bytes) = (TantivyDocument::default(), [false; 2], 0);\n    let mut late: Vec<(Field, String)> = Vec::new();\n"),
        (STORE, "                    new.add_text([fs.input, fs.output][which], text);\n", "                    late.push(([fs.input, fs.output][which], text.into_owned()));\n"),
        (STORE, "    for (field, column) in &columns.numbers {\n", "    for (field, text) in late {\n        new.add_text(field, text);\n    }\n    for (field, column) in &columns.numbers {\n")]),
    (25, "a rebuild cuts the text of a pending span again (it must be written whole)", [
        (STORE, "                let (mut doc, _) = fs.to_doc(span, None)?;\n", "                let (mut doc, _) = fs.to_doc(span, Some(&mut Cutter::new(crate::cut::TARGET)))?;\n")]),
    (26, "a write to a hour that is dirty is given to the index, and the rebuild leaves it out (the delete of the rebuild kills it)", [
        (STORE, "                    let dirty = p.dirty.contains_key(&hour);\n", "                    let dirty = p.dirty.contains_key(&hour) && false;\n"),
        (STORE, "            for at in pending {\n", "            for at in pending.into_iter().filter(|r| (r.file, r.at) < mark) {\n")]),
    (27, "an error of a rebuild is dropped: the commit goes on without the documents that the rebuild did not write", [
        (STORE, "        self.rebuild()?;\n        let (dropped, erased, taken) = match alone {", "        let _ = self.rebuild();\n        let (dropped, erased, taken) = match alone {")]),
    (28, "the code before ANU-64: a writer thread that ends by a panic (here: in a rebuild) does not wake the callers that wait for room in the queue", [
        (STORE, "                    self.0.space.notify_all();\n", "")]),
    (29, "the hook with a seed marks with every span (the seed is not used)", [
        (STORE, "                *x % 3 == 0\n", "                *x % 3 == 0 || *x % 3 != 0\n")]),
    (30, "review of part 1: a field that is not stored is forgotten in the copy list of a rebuild (`has_output`)", [
        (STORE, "const COPIED_FLAGS: [&str; 4] = [f::IS_ROOT, f::HAS_ERROR, f::HAS_INPUT, f::HAS_OUTPUT];", "const COPIED_FLAGS: [&str; 4] = [f::IS_ROOT, f::HAS_ERROR, f::HAS_INPUT, f::HAS_INPUT];")], ["unit", "rebuild"]),
    (31, "the mask runs after the log record is made: the write log and the spool hold the text as it came, and a rebuild writes that text into the index", [
        (STORE, "        spans.iter_mut().for_each(|s| s.settle_cost(self.prices.as_ref()));\n", "        spans.iter_mut().for_each(|s| s.settle_cost(self.prices.as_ref()));\n        let as_it_came = spans.clone();\n"),
        (STORE, "        let mut record = self.record(&OpRef::Spans { replace, spans: &spans })?;", "        let mut record = self.record(&OpRef::Spans { replace, spans: &as_it_came })?;")], ["privacy"]),
    (32, "a file of the write log or of the spool is not removed at the commit that holds its records (it is forgotten)", [
        (WAL, "            } else {\n                remove(path)\n            };", "            } else {\n                let _ = remove;\n                Ok(())\n            };")], ["privacy"]),
]


def run(names=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        if name not in (names or CORE):
            continue
        p = subprocess.Popen(cmd, cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
        try:
            text, _ = p.communicate(timeout=900)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
            p.communicate()
            res[name] = ["(the run did not end in 15 minutes: a test hangs)"]
            continue
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (p.returncode == 0) == (not failed), f"{name}: exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
code_at = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
ALL = [r[0] for r in RUNS if any(r[0] in (b[3] if len(b) > 3 else CORE) for b in BUGS if not only or b[0] in only)]
base, err = run(ALL)
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = []
for entry in BUGS:
    n, bug, edits, names = entry[0], entry[1], entry[2], (entry[3] if len(entry) > 3 else CORE)
    if only and n not in only:
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    try:
        for file, src in after.items():
            open(os.path.join(repo, file), "w").write(src)
        res, err = run(names)
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "3a-2", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed], "code_at": code_at})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
again, _ = run(ALL)
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
