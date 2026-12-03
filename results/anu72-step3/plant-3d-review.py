#!/usr/bin/env python3
"""ANU-72 build step 3, gate 3d after its review (F79, M1 and M2: the admission of a load in two passes, the bytes of a
load counted and charged, D248, D249). Plants one bug at a time, runs the tests that the bug names, puts the files
back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The unchanged code must pass every
run first, and again at the end.

Bugs 0 to 11: the bugs of gate 3d (`plant-3d.py`) again, on the load of two passes (the same rules, the code they
edit moved). Bugs 20 to 22 (the re-review of F79): copies of one span on a pick, and the peak of the checks; bugs 16
and 17 edit the code of the re-review (run again with them). Bugs 12 to 19: the rules of the review: the limits checked only after the facts are made (the order
before the fix), the recipe numbers not counted, a byte count that leaves out the tags, a charge that leaves out the
tables, the running summary not checked before each span, the summary's copy left out of the count, a list of facts
that grows, the own-text limit not checked.

Laptop rule (2026-12-03): `nice -n 15`, `CARGO_BUILD_JOBS=4`, `--test-threads=2`; one campaign at a time.

Usage: plant-3d-review.py <repo> <out.json>   (ONLY=1,3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
env.pop("MODEL_SEED", None)
BASE = ["nice", "-n", "15", "cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=2"],
    "model": BASE + ["--test", "model", "--", "model_cut", "--exact", "--test-threads=2"],
    "unit": BASE + ["--lib", "--", "plan::tests", "cut::tests", "--test-threads=2"],
    "load": BASE + ["--lib", "--", "_load_", "copies_on_a_pick", "--test-threads=2"],
}
STORE = "crates/core/src/store.rs"
LOAD = "crates/core/src/load.rs"
TRACE = "crates/core/src/trace.rs"
ALL = ["pointers", "model", "unit"]
REVIEW = ["load", "pointers"]
CHECK = ("            if spans + (own / 8) as usize > lim.cache || own > lim.table as u64 || recipe > lim.recipe || (need + counts) as u64 > lim.bytes {\n"
         "                return Ok(Some(Refused::Limit));\n"
         "            }\n")

BUGS = [
    ("0", "the code before gate 3d in what it writes: no trace is loaded (a trace that was not in the cache does not share)", ALL, [
        (STORE, "                    if load {\n                        self.load(&trace_id);", "                    if false && load {\n                        self.load(&trace_id);")]),
    ("1", "POINTED not set from the recipes of other documents", ALL, [
        (LOAD, "                } else if !tables.point(d.hour, n) {", "                } else if tables.id(d.hour, n).is_none() {")]),
    ("2", "POINTED set for a pointer inside one document (a needless rebuild)", ALL, [
        (LOAD, "                if mine(n) {", "                if false && mine(n) {")]),
    ("3", "GLUED set for every own pair: the gaps are not looked at (I3)", ALL, [
        (LOAD, "i + 1 < values.len() && gaps[i] & 1 == 0", "i + 1 < values.len()")]),
    ("4", "the identity of a loaded piece made with another hour than its document's", ALL, [
        (LOAD, "                let id = hasher.piece(d.hour, str::as_bytes(v));", "                let id = hasher.piece(0, str::as_bytes(v));")]),
    ("5", "a deleted document is loaded", ALL, [
        (LOAD, "        if !seg.is_deleted(doc) {", "        if true {")]),
    ("6", "a refused load leaves what it made: the tables are published before phase D", ALL, [
        (LOAD, "            return Ok(Err(Refused::Doubt)); // the test hook: a refusal after entries were made", "            return Ok(Ok(Loaded { slots, sum, tables, peak: 0 })); // the test hook: a refusal after entries were made")]),
    ("7", "the table limit is not checked", ALL, [
        (LOAD, " || own > lim.table as u64 ", " ")]),
    ("8", "the facts are loaded with no piece part (row 2 again; the count of the bytes follows)", ALL, [
        (LOAD, "            fact.pieces = Some(Box::new(o));", "            fact.pieces = None;"),
        (LOAD, "sg.facts.fact_bytes(doc, &mut buf)? + size_of::<[(u64, u32); 2]>();", "sg.facts.fact_bytes(doc, &mut buf)?;")]),
    ("9", "the hash of a text with a recipe is not made (no keep of a text with pointers after a load)", ALL, [
        (LOAD, "        tables.learn_text(d.hour, d.own[e.w as usize].0, hasher.text_of(n as usize, ids, e.end.as_bytes()));", "        let _ = (n, ids, &e.end);")]),
    ("10", "the end bytes are left out of the hash of a loaded text", ALL, [
        (LOAD, "                tables.learn_text(d.hour, first, hasher.text(&ids, end.as_bytes()));", "                tables.learn_text(d.hour, first, hasher.text(&ids, b\"\"));"),
        (LOAD, "hasher.text_of(n as usize, ids, e.end.as_bytes())", "hasher.text_of(n as usize, ids, b\"\")")]),
    ("11", "an hour with a document with no piece is made PLAIN by the load (the error of revision 1, the re-check of 3c)", ALL, [
        (LOAD, "    let (mut sum, mut made) = (Running::default(), 0usize);", "    let (mut sum, mut made) = (Running::default(), 0usize);\n    let mut plain = Vec::new();"),
        (LOAD, "                list.push(Doc { seg: k as u32, doc, hour: fact.started_at.div_euclid(HOUR_MS), own: o, recipe: with_recipe });\n            }",
               "                list.push(Doc { seg: k as u32, doc, hour: fact.started_at.div_euclid(HOUR_MS), own: o, recipe: with_recipe });\n            } else {\n                plain.push(fact.started_at.div_euclid(HOUR_MS));\n            }"),
        (LOAD, "    Ok(Ok(Loaded { slots, sum, tables, peak }))\n}", "    for h in plain {\n        tables.make_plain(h);\n    }\n    Ok(Ok(Loaded { slots, sum, tables, peak }))\n}")]),
    ("12", "M1: the limits are checked only after the facts are made (the order before the fix)", REVIEW, [
        (LOAD, CHECK, ""),
        (LOAD, "    // The facts are what the first pass counted, byte for byte (`FactColumns::fact_bytes`).\n",
               "    if spans + (own / 8) as usize > lim.cache || own > lim.table as u64 || recipe > lim.recipe || need as u64 > lim.bytes {\n        return Ok(Err(Refused::Limit));\n    }\n"
               "    // The facts are what the first pass counted, byte for byte (`FactColumns::fact_bytes`).\n")]),
    ("13", "M1: the first pass does not count the recipe numbers", REVIEW, [
        (LOAD, "                    recipe += run.end - run.start;", "                    let _ = run;")]),
    ("14", "M2: the count of a fact leaves out its tags (and the check that the facts are what was counted)", REVIEW, [
        (TRACE, "                n += size_of::<String>() + buf.len();", "                let _ = &buf;"),
        (LOAD, "    if slots.len() != spans || list.len() != docs || made != heap {", "    if slots.len() != spans || list.len() != docs || made < heap {")]),
    ("15", "M2: the charge leaves out the tables", REVIEW, [
        (STORE, "    let bytes = facts.bytes() + l.tables.bytes();", "    let bytes = facts.bytes();")]),
    ("16", "M2: the running summary is not checked before each span (only at the end)", REVIEW, [
        (LOAD, "            if at_most as u64 > lim.bytes {", "            if false {")]),
    ("17", "M2: the copy that the summary makes is left out of the count", REVIEW, [
        (LOAD, "    let publish = fixed + sum.heap_bytes() + sum.summary_bound();", "    let publish = fixed + sum.heap_bytes();")]),
    ("18", "M2: the list of facts grows as they come (no exact room)", REVIEW, [
        (LOAD, "    let mut slots: Vec<Option<SpanFact>> = Vec::with_capacity(spans);", "    let mut slots: Vec<Option<SpanFact>> = Vec::new();")]),
    ("19", "D248: the own-text limit is not checked", REVIEW, [
        (LOAD, "        if text > lim.text {", "        if false {")]),
    ("20", "the re-review: a load with copies of one span on a pick is not refused (its summary holds whole copies outside the count)", REVIEW, [
        (LOAD, "    if sum.tied() {", "    if false && sum.tied() {")]),
    ("21", "the re-review: the check of copies looks at the root only (copies on the input and output picks of a child are missed)", REVIEW, [
        (TRACE, "[self.root.n(), self.user.n(), self.session.n(), self.input.n(), self.output.n()].into_iter().any(|n| n > 1)", "[self.root.n()].into_iter().any(|n| n > 1)")]),
    ("22", "the re-review: Loaded::peak leaves out the checks of the second pass (a limit at the count refuses the load again)", REVIEW, [
        (LOAD, "            most = most.max(at_most);\n", "")]),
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
    if only and n not in only:
        continue
    files = sorted({file for file, _, _ in edits})
    before = {file: open(os.path.join(repo, file)).read() for file in files}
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
    rows.append({"step": "3d after its review", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
