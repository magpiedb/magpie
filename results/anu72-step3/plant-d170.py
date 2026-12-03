#!/usr/bin/env python3
"""ANU-72, D167 to D171 (F69): the planted bugs of the faster plan (plan::BatchWords, the words of W and the stitches
from the words of each piece, the same piece again by a map). Plants one bug at a time, runs the tests that the bug
names, puts the files back. The unchanged code must pass every run first, and again at the end.

Usage: plant-d170.py <repo> <out.json>   (ONLY=1,3)   Run it in a scratch copy of the checkout."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "unit": BASE + ["--lib", "--", "plan::tests"],
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=4"],
    "model": BASE + ["--test", "model", "--", "model_cut"],
}
PLAN = "crates/core/src/plan.rs"
ALL = ["unit", "pointers", "model"]

BUGS = [
    ("1", "the words of a piece keep only its first STITCH positions for the stitches, not its last", ALL, [
        (PLAN, "                if at < STITCH || at + STITCH >= positions {", "                if at < STITCH {")]),
    ("2", "the last STITCH positions of a piece are one too few (at + STITCH > positions)", ALL, [
        (PLAN, "                if at < STITCH || at + STITCH >= positions {", "                if at < STITCH || at + STITCH > positions {")]),
    ("3", "W has the words of the own pieces too: the own words get no mark (the W stamp stays)", ALL, [
        (PLAN, "            bw.mark[id as usize] = mark;", "            let _ = id;")]),
    ("4", "the same piece again in one text is taken by its identity alone (no compare of the bytes)", ALL, [
        (PLAN, "        let first = new_here.get(&id).and_then(|js| js.iter().copied().find(|&j| bytes(j) == bytes(i)));",
         "        let first = new_here.get(&id).and_then(|js| js.first().copied());")]),
    ("5", "a stitch takes words only from the piece after the seam", ALL, [
        (PLAN, "        for k in [i - 1, i] {", "        for k in [i] {")]),
    ("6", "the positions of a piece are given as the position after it in the text, not its count", ALL, [
        (PLAN, "        bw.piece(number[i], bytes(i), cut.pieces[i].1 - first_pos(i), &mut a);", "        bw.piece(number[i], bytes(i), cut.pieces[i].1, &mut a);")]),
    ("7", "the mark of a text is not new: the words that an earlier text of the batch marked count as own", ALL, [
        (PLAN, "    bw.stamp += 1;\n    let mark = bw.stamp;", "    let mark = bw.stamp;")]),
    ("8", "the cache is emptied inside a text (at every new piece once it is full), not before a text", ALL, [
        (PLAN, "        if !self.pieces.contains_key(&number) {", "        if !self.pieces.contains_key(&number) {\n            self.room();")]),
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
    rows.append({"step": "D170 faster plan", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
