#!/usr/bin/env python3
"""Gate T of docs/DESIGN-UPGRADE.md (the copy order, D140 to D144, F66). Plants one bug at a time, runs the tests,
puts the files back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The unchanged code
must pass first, and again at the end. The bugs: the list of gate T in the design, minus what the brief's three
decisions removed (the order of the key for the output preview among several: the long preview takes the copy
order; the walk of every segment), plus the bugs of the code that was built (the copy named by root flag and end,
the order of copies on the pages of a list).
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,14 for some of the bugs)
Nothing else may build in the checkout while it runs. About 2 minutes for each bug."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH"]:
    env.pop(name, None)
RUNS = [
    ("unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "trace::", "export::", "store::tests::facts"]),
    ("copies", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "copies"]),
    ("previews", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "previews"]),
    ("model_small", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "model_small"]),
]
CORE = [r[0] for r in RUNS]
TRACE, QUERY, EXPORT, STORE = "crates/core/src/trace.rs", "crates/core/src/query.rs", "crates/core/src/export.rs", "crates/core/src/store.rs"
BUGS = [
    ("the branch for an equal key keeps the first that came (the code of today)", [
        (TRACE, "    if n < 2 {\n        return None;\n    }\n    crate::testing::copy_tie(0);", "    if n < 2 || n >= 2 {\n        return None;\n    }\n    crate::testing::copy_tie(0);")]),
    ("the fact part has `tags` in it (before the kept texts)", [
        (TRACE, "    fact_cmp(a, b).then_with(|| kept_texts(a).cmp(&kept_texts(b)))\n}", "    fact_cmp(a, b).then_with(|| a.tags.cmp(&b.tags)).then_with(|| kept_texts(a).cmp(&kept_texts(b)))\n}")]),
    ("the read of tied copies at a commit does not compare the fact part (a copy read from the index is not held to the fact part of the one the summary took)", [
        (QUERY, "if let (true, Some(k)) = (fact_cmp(&fact, &tie.fact).is_eq(), kept_texts(&fact)) {", "if let (true, Some(k)) = (fact_cmp(&fact, &tie.fact).is_eq() || true, kept_texts(&fact)) {")]),
    ("a full tie takes the first copy, not the least kept texts (in the summary)", [
        (TRACE, "let x = same.into_iter().min_by(|a, b| kept_texts(a).cmp(&kept_texts(b))).expect(\"the least is in it\");", "let x = same.into_iter().next().expect(\"the least is in it\");")]),
    ("a full tie takes the first copy, not the least kept texts (in the read at a commit)", [
        (QUERY, "if best.as_ref().is_none_or(|b| k < [b[0].as_str(), b[1].as_str()]) {", "if best.is_none() {")]),
    ("the read of tied copies at a commit takes the first live document with that start (the code of today)", [
        (STORE, "Some(tie) => Of::Tied { started_at: src.started_at, tie },", "Some(_) => Of::One { started_at: src.started_at, is_root: src.is_root, ended_at: src.ended_at },")]),
    ("the long preview takes the first live match (the code of today)", [
        (QUERY, "Of::Starts(kept) if !text.starts_with(kept) => {", "Of::Starts(kept) if false && !text.starts_with(kept) => {")]),
    ("\"starts with\" on the first 200 BYTES", [
        (QUERY, "Of::Starts(kept) if !text.starts_with(kept) => {", "Of::Starts(kept) if text.as_bytes()[..text.len().min(200)] != kept.as_bytes()[..kept.len().min(200)] => {")]),
    ("no copy starts with the kept preview: the kept preview with no error", [
        (QUERY, "                        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what)));", "                        let _ = what;\n                        return Ok((wanted.iter().map(|_| kept.to_string()).collect(), 0));")]),
    ("get_span takes the highest address of the copies with the latest start (the code of today)", [
        (EXPORT, "                let i = least_copy(&self.fields, &docs)?;", "                let i = (0..latest.len()).max_by_key(|i| latest[*i].1).expect(\"several\");")]),
    ("get_trace keeps the order of the documents (the code of today)", [
        (QUERY, "        if copies.get() {\n            for run in spans.chunk_by_mut", "        if copies.get() && false {\n            for run in spans.chunk_by_mut")]),
    ("a cost is compared through a float (the fact of a stored copy from `from_doc`, not the stored whole nano-dollars)", [
        (EXPORT, "    Ok(SpanFact::of(&exact_span(fs, d)?))", "    Ok(SpanFact::of(&fs.from_doc(d)?))")]),
    ("the text of the last commit is taken again for a copy with the same span id and start alone (no root flag, no end)", [
        (TRACE, "self.tie.is_none() && (self.span_id.as_str(), self.started_at, self.is_root, self.ended_at) == (old.span_id.as_str(), old.started_at, old.is_root, old.ended_at)", "self.tie.is_none() && (self.span_id.as_str(), self.started_at) == (old.span_id.as_str(), old.started_at)")]),
    ("the read at a commit finds the copy by span id and start alone (no root flag, no end)", [
        (QUERY, "start.first(x) == Some(started_at) && root.first(x) == Some(is_root) && end.first(x) == ended_at", "start.first(x) == Some(started_at) && (root.first(x) == Some(is_root) || true) && (end.first(x) == ended_at || true)")]),
    # Rounds 1 and 2 had another 15 (no tie by the place of the document); that code is gone with the fix of the
    # review (D143): the place of a document is no order of copies any more.
    ("copies with one key come in the order of their places in the index, not by the copy order (the pages of a list)", [
        (QUERY, "                if self.time_field == f::STARTED_AT {\n                    let docs = run.iter()", "                if false && self.time_field == f::STARTED_AT {\n                    let docs = run.iter()")]),
    ("the copy order puts a value that is not set after a value (`ended_at` compared as a number with None last)", [
        (TRACE, "((is_root, kind, name, model, user_id, session_id, service, environment, has_error, ended_at), (input_tokens,", "((is_root, kind, name, model, user_id, session_id, service, environment, has_error, ended_at.map_or(i64::MAX, |e| e)), (input_tokens,")]),
    ("a segment chooses among the copies of its worst row by document (it keeps one, not all)", [
        (QUERY, "            std::cmp::Ordering::Equal => self.ties.push(key), // a copy of the worst row", "            std::cmp::Ordering::Equal => {}")]),
    ("a copy that a better row pushes out of a full heap is lost, also when it is still a copy of the worst row", [
        (QUERY, "                    self.ties.push(out); // still a copy of the worst row", "                    let _ = out;")]),
]


def run(names=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        if name not in (names or CORE):
            continue
        try:
            r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True, timeout=900)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 15 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
base, err = run()
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in the code of gate T of docs/DESIGN-UPGRADE.md (the copy order, D140 to D144, F66), by results/gate-t/plant.py: it replaces `code` with `planted` in `file`, runs the tests, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS) + ". The unchanged code passed all of them before the first bug and after the last."}]
for n, (bug, edits) in enumerate(BUGS, 1):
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
        res, err = run()
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "gate T", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run()
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
