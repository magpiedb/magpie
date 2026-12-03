#!/usr/bin/env python3
"""ANU-72 build step 3, gate 3d (a trace that was not in the cache learns its table again, docs/DESIGN-PIECES.md "Gate
3d", D246 to D249, D280, D281). Plants one bug at a time, runs the tests that the bug names, puts the files back. A bug is one or more edits: each replaces `code`
with `planted` in `file`. The unchanged code must pass every run first, and again at the end.

The bugs are the list of the design for gate 3d ("Planted bugs"), and 0: the code before gate 3d in what it writes (no
trace is loaded), the evidence that each new test fails without the change.

Usage: plant-3d.py <repo> <out.json>   (ONLY=1,3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=4"],
    "model": BASE + ["--test", "model", "--", "model_cut", "--exact"],
    "unit": BASE + ["--lib", "--", "plan::tests", "cut::tests"],
}
STORE = "crates/core/src/store.rs"
LOAD = "crates/core/src/load.rs"
ALL = ["pointers", "model", "unit"]

BUGS = [
    ("0", "the code before gate 3d in what it writes: no trace is loaded (a trace that was not in the cache does not share)", ALL, [
        (STORE, "                    if load {\n                        self.load(&trace_id);", "                    if false && load {\n                        self.load(&trace_id);")]),
    ("1", "POINTED not set from the recipes of other documents", ALL, [
        (LOAD, "                } else if !tables.point(d.hour, n) {", "                } else if tables.id(d.hour, n).is_none() {")]),
    ("2", "POINTED set for a pointer inside one document (a needless rebuild)", ALL, [
        (LOAD, "                if mine(n) {", "                if false && mine(n) {")]),
    ("3", "GLUED set for every own pair: the gaps are not looked at (I3)", ALL, [
        (LOAD, "i + 1 < values.len() && d.o[w][i] & 1 == 0", "i + 1 < values.len()")]),
    ("4", "the identity of a loaded piece made with another hour than its document's", ALL, [
        (LOAD, "                let id = hasher.piece(d.hour, str::as_bytes(v));", "                let id = hasher.piece(0, str::as_bytes(v));")]),
    ("5", "a deleted document is loaded", ALL, [
        (LOAD, "            if !seg.is_deleted(doc) {", "            if true {")]),
    ("6", "a refused load leaves what it made: the tables are published before phase D", ALL, [
        (LOAD, "            return Ok(Err(Refused::Doubt)); // the test hook: a refusal after entries were made", "            return Ok(Ok(Loaded { facts, tables, bytes })); // the test hook: a refusal after entries were made")]),
    ("7", "the table limit is not checked", ALL, [
        (LOAD, " || own > lim.table as u64 ", " ")]),
    ("8", "the facts are loaded with no piece part (row 2 again)", ALL, [
        (LOAD, "                fact.pieces = Some(Box::new(own));", "                fact.pieces = None;")]),
    ("9", "the hash of a text with a recipe is not made (no keep of a text with pointers after a load)", ALL, [
        (LOAD, "        tables.learn_text(d.hour, d.own[w].0, hasher.text_of(n as usize, ids, end.as_bytes()));", "        let _ = (n, ids, end);")]),
    ("10", "the end bytes are left out of the hash of a loaded text", ALL, [
        (LOAD, "                tables.learn_text(d.hour, first, hasher.text(&ids, end.as_bytes()));", "                tables.learn_text(d.hour, first, hasher.text(&ids, b\"\"));"),
        (LOAD, "hasher.text_of(n as usize, ids, end.as_bytes())", "hasher.text_of(n as usize, ids, b\"\")")]),
    ("11", "an hour with a whole text is made PLAIN by the load (the error of revision 1, the re-check of 3c)", ALL, [
        (LOAD, "    let mut tables = Tables::new(lim.table);", "    let mut tables = Tables::new(lim.table);\n    let mut plain = Vec::new();"),
        (LOAD, "        if d.own.iter().all(|(_, n)| *n == 0) {\n            continue;\n        }", "        if d.own.iter().all(|(_, n)| *n == 0) {\n            if d.recipe.iter().all(Vec::is_empty) {\n                plain.push(d.hour);\n            }\n            continue;\n        }"),
        (LOAD, "    Ok(Ok(Loaded { facts, tables, bytes }))\n}", "    for h in plain {\n        tables.make_plain(h);\n    }\n    Ok(Ok(Loaded { facts, tables, bytes }))\n}")]),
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
    rows.append({"step": "3d", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
