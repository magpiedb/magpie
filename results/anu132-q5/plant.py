#!/usr/bin/env python3
"""ANU-132, the list of the traces of one user (D551 to D553, F142). Plants one bug at a time, runs the tests, puts the
file back. A bug is one or more edits: each replaces `code` with `planted` in a file of crates/core/src (`FILES`, each
piece of code is in one of them once). The unchanged code must pass first, and again at the end. On Linux: the test of a
cold disk is there only.
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,7 for some of the bugs)
Nothing else may build in the checkout while it runs. About 1 minute for each bug
on a machine with many cores. On a Mac set SDKROOT first (AGENTS.md, "Commands")."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, MAGPIE_LIST_SEEDS="12")
RUNS = [
    ("equality", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "list_tests", "termfile"]),
    ("counts", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "list_work"]),
]
FILES = [os.path.join(repo, "crates/core/src", f) for f in ("query.rs", "store.rs", "termfile.rs")]
BUGS = [
    ("the term dictionary is used with no check that it holds the strings of the column (a very long id moves the ordinals)", [
        ("let same = terms.terms().num_terms() == col.num_terms();", "let same = true;")]),
    ("the strings of the user come from the term dictionary of the session", [
        ("            user: strings(f::TR_USER)?,", "            user: ff.str(f::TR_USER)?.map(|col| Strings::new(seg, f::TR_SESSION, col, there)).transpose()?,")]),
    ("the place of a cursor's id: the string found is always taken as the id itself (an id that was deleted)", [
        ("(from.term_ord(), from.key() == s.as_bytes())", "(from.term_ord(), true)")]),
    ("the place of a cursor's id that is after every id of the segment: the last one, not the end", [
        ("(terms.terms().num_terms() as u64, false)", "(terms.terms().num_terms().saturating_sub(1) as u64, false)")]),
    ("the search of a cursor's id starts after the id, not at it", [
        ("terms.terms().range().ge(s).into_stream()?", "terms.terms().range().gt(s).into_stream()?")]),
    ("a short list stops its look-ups at the bound and takes the segments found so far as all of them", [
        ("            if docs > most.docs {\n                return Ok(None);", "            if docs > most.docs {\n                break;")]),
    ("the bound of the documents is one too low (4,096 documents are not a short list)", [
        ("            if docs > most.docs {", "            if docs >= most.docs {")]),
    ("the bound of the documents is for each segment, not for all", [
        ("            docs += info.doc_freq;", "            docs = info.doc_freq;")]),
    ("the bound of the segments is one too low", [
        ("segs.len() > most.segments ||", "segs.len() >= most.segments ||")]),
    ("the bound of the size of the index is one too low", [
        ("s.num_docs() > most.index", "s.num_docs() >= most.index")]),
    ("a short list still uses the search threads", [
        ("let parallel = short.is_none() && spread(s);", "let parallel = spread(s);")]),
    ("a short list takes the number of documents of the term as its count (deleted documents too)", [
        ("            if docs > most.docs {\n                return Ok(None);\n            }\n            with.push(ord as SegmentOrdinal);", "            if docs > most.docs {\n                return Ok(None);\n            }\n            c.work.0[SIZED].store(u64::from(docs), std::sync::atomic::Ordering::Relaxed);\n            with.push(ord as SegmentOrdinal);"),
        ("        let (count, top) = self.top_by_time(s, q, &c, true)?;\n", "        let (mut count, top) = self.top_by_time(s, q, &c, true)?;\n        if self.short(s, q, &c)?.is_some_and(|w| !w.is_empty()) {\n            count = c.work.0[SIZED].load(std::sync::atomic::Ordering::Relaxed);\n        }\n")]),
    ("the count of a short list is that of the segments that were read for the page only", [
        ("            n += each(&order[i..], &only_count)?.iter().map(|x| x.0).sum::<u64>();", "            if parallel || order.len() == s.segment_readers().len() {\n                n += each(&order[i..], &only_count)?.iter().map(|x| x.0).sum::<u64>();\n            }")]),
    ("the shared columns are kept by the place in the list of the visited segments, not by the segment", [
        ("        for ord in segs {\n            let col = c.time(ord, s.segment_reader(ord))?;", "        for (i, ord) in segs.into_iter().enumerate() {\n            let col = c.time(i as SegmentOrdinal, s.segment_reader(ord))?;")]),
    ("a field with no terms is looked up in the terms (no segment has it, so the list is empty)", [
        (".filter(|t| s.schema().get_field_entry(t.field()).is_indexed())", "")]),
    ("the visit stops at a segment that can still hold a row with the time of the worst one kept (ties between segments)", [
        ("if kept.len() >= c.limit && order[i].0 < kept[c.limit - 1] {", "if kept.len() >= c.limit && order[i].0 <= kept[c.limit - 1] {")]),
    ("`find_trace_ids` counts the ids of the page", [
        ("Ok(TraceIdList { count: p.count,", "Ok(TraceIdList { count: p.hits.len() as u64,")]),
    ("`find_trace_ids` gives no cursor", [
        ("trace_ids: p.hits.into_iter().map(|h| h.id).collect(), next_cursor: p.next_cursor })", "trace_ids: p.hits.into_iter().map(|h| h.id).collect(), next_cursor: None })")]),
    ("a list of spans takes its ids from the terms (more pages of the file)", [
        ("f::SPAN_ID, Some(f::TRACE_ID), q.sort, q.limit, after, None);", "f::SPAN_ID, Some(f::TRACE_ID), q.sort, q.limit, after, self.terms());")]),
    ("the time column is opened again by the collector", [
        ("            time: self.time(seg_ord, seg)?.clone(),", "            time: { self.work.add(OPENED, 1); seg.fast_fields().i64(self.time_field)? },")]),
    ("a store on folders of the caller (a bucket) reads its terms too", [
        ("term_files: path.is_some().then(|| crate::termfile::TermFiles::new(&follow.indexes[1])),", "term_files: Some(crate::termfile::TermFiles::new(&follow.indexes[1])),")]),
    ("the terms are read whatever the system says (a cold disk)", [
        ("        let there = in_memory(&file);", "        let there = true;")]),
    ("a row takes its strings from the terms with no question", [
        ("let there = terms.is_some_and(|t| t.there(seg));", "let there = terms.is_some();")]),
    ("a short list does not ask if the term files are in memory", [
        ("if (0..).zip(segs).filter(|(ord, seg)| !c.there(*ord, seg)).count() > 0 {", "if c.terms.is_none() {")]),
    ("one segment with its term file in memory is enough for a short list", [
        ("if (0..).zip(segs).filter(|(ord, seg)| !c.there(*ord, seg)).count() > 0 {", "if (0..).zip(segs).filter(|(ord, seg)| !c.there(*ord, seg)).count() == segs.len() {")]),
    ("the system is never asked to read a term file", [
        ("            t.files.load();", "            let _ = &t.files;")]),
    ("one page of a file in memory stands for all of it", [
        ("const LOOKS: usize = 16;", "const LOOKS: usize = 1;")]),
]


def run():
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        # No time limit: on a busy machine a build alone took 15 minutes, and a run that is cut off proves nothing.
        r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True)
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
src = {f: open(f).read() for f in FILES}
for n, (bug, edits) in enumerate(BUGS, 1):
    for code, _ in edits:
        found = {os.path.basename(f): s.count(code) for f, s in src.items() if code in s}
        assert sum(found.values()) == 1, f"bug {n}: the code is there {found}:\n{code}"
if "--check" in sys.argv:
    sys.exit(print(f"{len(BUGS)} bugs, every place found once"))
base, err = run()
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in query.rs, store.rs and termfile.rs of crates/core/src (ANU-132, D551 to D553, F142), by results/anu132-q5/plant.py: it replaces `code` with `planted`, runs the tests and puts the files back. Runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS) + ", with MAGPIE_LIST_SEEDS=12. The unchanged code passed them before the first bug and after the last."}]
for n, (bug, edits) in enumerate(BUGS, 1):
    if only and n not in only:
        continue
    try:
        for f, s in src.items():
            planted = s
            for code, new in edits:
                planted = planted.replace(code, new)
            if planted != s:
                open(f, "w").write(planted)
        res, err = run()
    finally:
        for f, s in src.items():
            if open(f).read() != s:
                open(f, "w").write(s)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"n": n, "bug": bug, "edits": [{"code": c, "planted": p} for c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + json.dumps(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run()
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
