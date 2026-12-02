#!/usr/bin/env python3
"""ANU-72 build step 3, change 3b-1 (reads through owners, against documents laid out by hand). Plants one bug at a
time, runs the tests that the bug names, puts the files back. A bug is one or more edits: each replaces `code` with
`planted` in `file`. The unchanged code must pass every run first, and again at the end.

The bugs 1 to 7 are the list of the design for 3b-1 (docs/DESIGN-PIECES.md, "Change 3b-1"; bug 3 has three forms).
8 is bug 13 of the table of change 3a-2 ("of gate 3b"). 9 is the code before this change: no read puts a text
together from its owners (the evidence that each read test fails without the change).

Usage: plant-3b1.py <repo> <out.json>   (ONLY=1,3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. One to
three minutes for each bug."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH", "MODEL_SEED"]:
    env.pop(name, None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "owners": BASE + ["--test", "owners", "--", "--test-threads=4"],
    "export": BASE + ["--test", "export", "--", "a_filtered_export_needs_an_owner_it_does_not_match"],
    "previews": BASE + ["--test", "previews", "--", "fifty_rows_with_an_own_han_start_and_a_pointer"],
}
OWNERS = "crates/core/src/owners.rs"
EXPORT = "crates/core/src/export.rs"
HAND = "crates/core/src/hand.rs"
SCAN = "crates/core/src/scan.rs"
STORE = "crates/core/src/store.rs"
ALL = ["owners", "export", "previews"]

BUGS = [
    (1, "a read takes a deleted document as the owner: the map of a trace and hour takes the own runs of dead documents too", ALL, [
        (OWNERS, "                if !seg.is_deleted(doc) && time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour) {",
         "                if time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour) {")]),
    (2, "the resolver visits the columns of the trace for each text: no map is kept, and each text of a document makes it again", ALL, [
        (OWNERS, "        if let Some(m) = self.maps.get(&(trace.to_string(), hour)) {\n            return Ok(m.clone());\n        }\n", ""),
        (OWNERS, "            let map = self.map(&trace, hour)?;\n            for p in &mut plans {\n",
         "            for p in &mut plans {\n                let map = self.map(&trace, hour)?;\n")]),
    (3, "the export drops an owner segment that has no matching row: its list of owners has only the segments with a row of the filter", ["export"], [
        (EXPORT, "                let last = ff.i64(f::STARTED_AT)?.max_value();\n",
         "                let last = ff.i64(f::STARTED_AT)?.max_value();\n"
         "                let mut rows = false;\n"
         "                weight.for_each_no_score(seg, &mut |d| rows |= !d.is_empty())?;\n"
         "                if !rows {\n                    continue;\n                }\n")]),
    (4, "the export drops an owner segment that starts later: its list of owners has only the segments that the rows reach first (the earliest start of the store)", ["export"], [
        (EXPORT, "                let last = ff.i64(f::STARTED_AT)?.max_value();\n",
         "                let last = ff.i64(f::STARTED_AT)?.max_value();\n"
         "                let first = s.segment_readers().iter().map(|g| g.fast_fields().i64(f::STARTED_AT).map(|c| c.min_value()).unwrap_or(i64::MAX)).min().unwrap_or(i64::MAX);\n"
         "                if ff.i64(f::STARTED_AT)?.min_value() > first {\n                    continue;\n                }\n")]),
    (5, "the export lets an owner segment go when the rows of its hours were only handed out: the rows that wait for a later chunk are not counted", ["export"], [
        (EXPORT, "        let next = [self.pending.front().map(|r| r.0), self.heap.peek().map(|x| x.0 .0), self.waiting.last().map(|w| w.0)].into_iter().flatten().min();",
         "        let next = [self.heap.peek().map(|x| x.0 .0), self.waiting.last().map(|w| w.0)].into_iter().flatten().min();")]),
    (6, "the preview is taken from a pointer's owner when pv_* is there: the stored preview is not read", ["previews", "owners"], [
        (OWNERS, "        if n <= KEPT_PREVIEW_CHARS {\n            if let Some(pv) = d.get_first(self.fs.pv[which]).and_then(|v| v.as_str()) {\n                return Ok(pv.chars().take(n).collect());\n            }\n        }\n", "")]),
    (7, "the limit of the preview is counted in bytes: the writer by hand stores a preview only when a pointer starts inside the first 200 BYTES", ["previews", "owners"], [
        (HAND, "                pv_needed |= text[..at].chars().count() < KEPT_PREVIEW_CHARS;", "                pv_needed |= at < KEPT_PREVIEW_CHARS;")]),
    (8, "the scan leaves out a span whose W is empty: a candidate must have a word in its words field", ["owners"], [
        (SCAN, "        Ok((0..seg.max_doc()).filter(|doc| alive.is_none_or(|a| a.is_alive(*doc)) && take(*doc)).collect())",
         "        let w = seg.inverted_index(self.fields.w[self.which])?;\n"
         "        let mut has = BitSet::with_max_value(seg.max_doc());\n"
         "        let mut terms = w.terms().stream()?;\n"
         "        while terms.advance() {\n"
         "            let mut list = w.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;\n"
         "            while list.doc() != TERMINATED {\n                has.insert(list.doc());\n                list.advance();\n            }\n"
         "        }\n"
         "        Ok((0..seg.max_doc()).filter(|doc| alive.is_none_or(|a| a.is_alive(*doc)) && take(*doc) && (self.every || has.contains(*doc))).collect())")]),
    (9, "a scan waits when nothing is held: each turn waits for a signal (50 ms at most) before it looks at the lock", ["owners"], [
        (STORE, "        if t.1 != mine {\n            self.turns[1].fetch_add(1, Relaxed);\n        }\n",
         "        self.turns[1].fetch_add(1, Relaxed);\n        t = self.turned.wait_timeout(t, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;\n")]),
    (10, "the resolver of a rebuild leaves out an owner that is in `replaced` (bug 13 of the table of change 3a-2): it looks for owners among the final documents of the hour only", ["owners"], [
        (STORE, "        let mut texts = crate::owners::Texts::new(fs, std::borrow::Cow::Borrowed(searcher.segment_readers()), crate::owners::REBUILD_CACHE, self.view.owner_counts.clone());",
         "        let mut texts = crate::owners::Texts::of_trace(fs, self.view.owner_counts.clone());"),
        (STORE, "                let whole = texts.whole(searcher.segment_reader(ord as u32), doc, stored.get(doc)?)?;",
         "                let d: TantivyDocument = stored.get(doc)?;\n                texts.keep_own(searcher.segment_reader(ord as u32), doc, &d)?;\n                let whole = texts.whole(searcher.segment_reader(ord as u32), doc, d)?;")]),
    (11, "the code before change 3b-1: no read puts a text together from its owners (no text has a pointer for the reads, the rebuild and the scan)", ALL, [
        (OWNERS, "            Some(r) if r.any_r => [r.pointed(doc, 0), r.pointed(doc, 1)],", "            Some(r) if r.any_r && false => [r.pointed(doc, 0), r.pointed(doc, 1)],")]),
]


def run(name):
    """-> ([failed tests] or None when the run passed, why)."""
    p = subprocess.Popen(RUNS[name], cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=900)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
        p.communicate()
        return ["(the run did not end in 15 minutes: a test hangs)"], []
    if "error: could not compile" in text or "error[E" in text:
        return None, text[-3000:]
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    assert (p.returncode == 0) == (not failed), f"exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
    # The first line of each failure: where and why (no text of a data set: the texts are made-up words).
    why = [f"{at}: {msg[:240]}" for at, msg in re.findall(r"panicked at (\S+):\n(.{0,300})", text)]
    why += [f"Error: {msg[:240]}" for msg in re.findall(r"^Error: (.{0,300})", text, re.M)]
    return (failed or None), why


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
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
    rows.append({"step": "3b-1", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
