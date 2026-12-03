#!/usr/bin/env python3
"""ANU-72 build step 3, gate 3c (a text that did not change keeps its part, docs/DESIGN-PIECES.md 3.6). Plants one bug
at a time, runs the tests that the bug names, puts the files back. A bug is one or more edits: each replaces `code`
with `planted` in `file`. The unchanged code must pass every run first, and again at the end.

The bugs are the list of the design for gate 3c, and 0: the code before gate 3c in what it writes (no text is kept),
the evidence that each new test fails without the change. 4 and 7 have no path of their own in this code (the
report says what holds them); they are planted as the design names them, to see it.

Usage: plant-3c.py <repo> <out.json>   (ONLY=1,3 for some of the bugs; ONLY=5 runs 5a and 5b)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=4"],
    "model": BASE + ["--test", "model", "--", "model_cut", "model_rebuild"],
    "unit": BASE + ["--lib", "--", "plan::tests"],
    "pieces": BASE + ["--test", "pieces", "--", "next_piece_survives_a_reopen"],
}
STORE = "crates/core/src/store.rs"
PLAN = "crates/core/src/plan.rs"
ALL = ["pointers", "model", "unit", "pieces"]

CAND = "                                    if *old_hour == hour && parts[w].1 > 0 && cuts[w].is_some() {"
BUGS = [
    ("0", "the code before gate 3c in what it writes: no text is kept (every replaced text is lost, 3b-2)", ALL, [
        (STORE, CAND, "                                    if false && *old_hour == hour && parts[w].1 > 0 && cuts[w].is_some() {")]),
    ("1", "a text is kept when only its entries agree: no hash of the text", ALL, [
        (PLAN, "    if old.1 == 0 || table.texts.get(&old.0) != Some(&cut.hash) {", "    if old.1 == 0 || !table.texts.contains_key(&old.0) {")]),
    ("2", "a text is kept with two live copies: the keep is of the first copy, and that text of the other copies is not lost", ALL, [
        (STORE, "                            if let ([(old_hour, parts)], 1, false) = (lost.as_mut_slice(), copies, row2) {",
         "                            if let ([(old_hour, parts), rest @ ..], _, false) = (lost.as_mut_slice(), copies, row2) {"),
        (STORE, "                                        old[w] = Some((*old_hour, std::mem::take(&mut parts[w])));",
         "                                        old[w] = Some((*old_hour, std::mem::take(&mut parts[w])));\n                                        rest.iter_mut().for_each(|r| r.1[w] = (0, 0));")]),
    ("3", "a text is kept over an hour line: the old version may be in another hour", ALL, [
        (STORE, CAND, "                                    if parts[w].1 > 0 && cuts[w].is_some() {")]),
    ("4", "a text is kept in a trace that does not share: a trace that was not in the cache gets a new table (the rule of 3.4 that holds it)", ALL, [
        (STORE, "{ self.cache.traces.get_mut(&trace_id).and_then(|c| c.facts.tables.take()) };",
         "{ Some(self.cache.traces.get_mut(&trace_id).and_then(|c| c.facts.tables.take()).unwrap_or_else(|| Tables::new(self.table_limit))) };")]),
    ("5a", "a kept text gets only its numbers, not its values again", ALL, [
        (PLAN, "    finish(table, cut, here, &t.is, &t.number, out, bw)\n}", "    let p = finish(table, cut, here, &t.is, &t.number, out, bw);\n    Planned { values: p.values.iter().map(|_| None).collect(), ..p }\n}")]),
    ("5b", "a kept text gets only its numbers and values, not its W or its stitches again", ALL, [
        (PLAN, "    finish(table, cut, here, &t.is, &t.number, out, bw)\n}", "    Planned { words: None, stitches: None, ..finish(table, cut, here, &t.is, &t.number, out, bw) }\n}")]),
    ("6", "the guard of the numbers runs after the keep: a text is kept while the option acts as off", ALL, [
        (STORE, "                        if let (Some(tables), true) = (&p.tables, on) {", "                        if let (Some(tables), true) = (&p.tables, self.pieces) {")]),
    ("7", "a text is kept in an hour that is dirty: the trials run in a dirty hour", ALL, [
        (STORE, "                    while old.iter().any(Option::is_some) && !p.dirty.contains_key(&hour) {", "                    while old.iter().any(Option::is_some) {")]),
    ("8", "the old text in memory (a span of this batch) is not compared: the hash of the text is trusted in one batch too", ALL, [
        (PLAN, "        if batch == here.batch && here.texts.get(item as usize).and_then(|t| t[which as usize].as_deref()) != Some(cut.text.as_str()) {",
         "        if false && batch == here.batch && here.texts.get(item as usize).and_then(|t| t[which as usize].as_deref()) != Some(cut.text.as_str()) {")]),
    ("9", "a failed trial does not lose its old run: its entries stay (and their POINTED is not looked at)", ALL, [
        (STORE, "                            if !tables.lose(old_hour, first, count) {", "                            if false && !tables.lose(old_hour, first, count) {")]),
    ("10", "the trials do not run again after a failed trial lost its run: the other text keeps pointers to that run", ALL, [
        (STORE, "                    while old.iter().any(Option::is_some) && !p.dirty.contains_key(&hour) {",
         "                    for _ in 0..1 {\n                        if !(old.iter().any(Option::is_some) && !p.dirty.contains_key(&hour)) {\n                            break;\n                        }")]),
    ("11", "the entries of a kept text keep the place of the version before (no adopt): a pointer of the other kept text of the span sets POINTED (the review of 3c, finding 1)", ALL, [
        (STORE, "                        for w in 0..2 {\n                            if let (Some(t), Some((old_hour, _)), Some(c), Some(tables))",
         "                        for w in 0..0 {\n                            if let (Some(t), Some((old_hour, _)), Some(c), Some(tables))")]),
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
    rows.append({"step": "3c", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
