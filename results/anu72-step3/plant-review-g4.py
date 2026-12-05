#!/usr/bin/env python3
"""ANU-72, the fixes of the two reviews of gates 4 and 4b (2026-12-03, ~/magpie-reviews/magpie-g4-review-a.md and
-b.md): each finding planted again into the fixed code (the reverse of its fix), one at a time; the tests that the
bug names must catch it. V6 must PASS. The same runner as plant-gate4b.py (it edits the source: run it in a scratch
copy, `git worktree add --detach <dir> <commit>`).

Usage: plant-review-g4.py <repo> <out.json>   (ONLY=R1,R3 for some of the bugs)"""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "anchors": BASE + ["--test", "anchors"],
    "admission": BASE + ["--test", "admission"],
    "budget": BASE + ["--test", "budget"],
    "fuel": BASE + ["--test", "fuel"],
    "lib": BASE + ["--lib"],
    "narrow": BASE + ["--test", "narrow"],
    "fast": BASE + ["--test", "fast"],
    "alloc": BASE + ["--test", "alloc"],
    "alloc_cols": BASE + ["--test", "alloc_cols"],
    "model": BASE + ["--test", "model", "--", "model_cut"],
}
NARROW = "crates/core/src/narrow.rs"
FAST = "crates/core/src/fast.rs"
QUERY = "crates/core/src/query.rs"
PRIM = "crates/core/src/prim.rs"
NO_CODE = "no code: an item of point 6 that was not built (no profile asked for it)"
BUGS = [
    ("R1", "A1: the anchor index keyed by its trace hour only (not by its word)", ["anchors", "narrow", "model"], [(FAST, "        let akey = (key.0, key.1, self.part.of[anchor] as u16);", "        let akey = (key.0, key.1, 0u16);")]),
    ("R2", "B2: an admission reads the request count, then adds to it in a second step (check, then add)", ["lib", "admission", "narrow", "fast"], [(FAST, "        match count.compare_exchange_weak(now, next, Relaxed, Relaxed) {", "        match {\n            count.fetch_add(n, Relaxed);\n            Ok::<usize, usize>(now)\n        } {")]),
    ("R3", "B1: the positions of a word in a text with no pointer read with no room asked (the direct path)", ["budget", "narrow", "fast", "alloc"], [(NARROW, "            if !self.fw.room(m, &mut self.places[u], c.term_freq() as usize) {", "            if !self.fw.room(m, &mut self.places[u], 0) {")]),
    ("R4", "B1: the positions of gate 4's matcher read with no room asked", ["budget", "narrow", "fast", "alloc"], [(FAST, "                if !room(out, l.term_freq() as usize) {", "                if !room(out, 0) {")]),
    ("R5", "B1: the answer list of the direct path leaves its lease behind (not counted while its scorer lives)", ["budget", "narrow", "fast"], [(NARROW, "        let lease = m.lease.split(cands.capacity() * std::mem::size_of::<DocId>());", "        let lease = m.lease.split(0);")]),
    ("R6", "B1: a cursor of the direct path opened with no room asked", ["budget", "narrow", "fast", "alloc"], [(NARROW, "                    if !fw.grow(m, crate::fast::CURSOR_BYTES) {\n                        return Ok(Err(stop_of(m)));\n                    }\n                    let Some(c) = Cursor::open(&inv, &info, positions, blocks, &mut m.tank)?", "                    let Some(c) = Cursor::open(&inv, &info, positions, blocks, &mut m.tank)?")]),
    ("R7", "B3: the offsets of a candidate's recipe read before they are paid", ["fuel", "narrow", "lib"], [(NARROW, "                    if !m.pay(Prim::Offsets, prim::OFFSETS) {\n                        return Ok(Err(Stop::Fuel));\n                    }\n                    m.tank.read(prim::READ_OFFSETS);\n                    let nr = r.index.value_row_ids(d).len();", "                    m.tank.read(prim::READ_OFFSETS);\n                    let nr = r.index.value_row_ids(d).len();")]),
    ("R8", "B3: the head of a positions range read with no charge", ["fuel", "narrow", "lib"], [(FAST, "    if !meter.pay(crate::prim::Prim::Head, crate::prim::HEAD) {\n        return Ok(None);\n    }\n    meter.tank.read(crate::prim::READ_HEAD);", "    meter.tank.read(crate::prim::READ_HEAD);")]),
    ("R9", "B3: the open of a blockwise-linear column charged one step a block", ["lib", "alloc_cols", "narrow"], [(FAST, "            Some((2 * blocks as usize * BLOCK_BYTES, 16 + 4 * blocks, 2))", "            Some((2 * blocks as usize * BLOCK_BYTES, blocks, 2))")]),
    ("R10", "B3: the text of an ordinal charged as a block of nothing (TEXT under the work of its block)", ["fuel", "narrow", "lib"], [(NARROW, "        if !m.pay(Prim::Text, prim::text(content, blocks)) {", "        if !m.pay(Prim::Text, prim::text(0, blocks)) {")]),
    ("R11", "B3: the look-up of the trace-id column in the directory with no charge", ["fuel", "narrow", "lib"], [(NARROW, "            if !m.pay(Prim::Directory, prim::directory(f::TRACE_ID.len())) {\n                return Ok(Err(Stop::Fuel));\n            }\n            m.tank.read(prim::READ_DIRECTORY);", "            m.tank.read(prim::READ_DIRECTORY);")]),
    ("R12", "B1: the text of a trace id made with no room asked", ["budget", "fuel", "narrow", "fast", "alloc"], [(NARROW, "        if !fw.grow(m, content) || !fw.map_entry(", "        if !fw.grow(m, 0) || !fw.map_entry(")]),
    ("V6", "MUST PASS: a cursor reserves 8 KiB (more than it needs: the answers and the stops stay right)", ["budget", "narrow", "fast", "anchors"], [(FAST, "pub(crate) const CURSOR_BYTES: usize = 4096;", "pub(crate) const CURSOR_BYTES: usize = 8192;")]),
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
        rows.append({"step": "review g4", "n": n, "bug": bug, "planted": False, "why": why_not[0], "code_at": code_at})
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
    rows.append({"step": "review g4", "n": n, "bug": bug, "planted": True, "must_pass": must_pass, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    verdict = ("PASSES (as it must)" if not caught_by else "FAILS (it must pass)") if must_pass else (f"caught by {caught_by}" if caught_by else "NOT CAUGHT")
    print(n, bug, verdict, flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
