#!/usr/bin/env python3
"""ANU-72 gate 3c: the planted bugs of change 3b-2 (plant-3b2.py) again, on the code of gate 3c. Since D170 the
reference plan of the tests (`plan_reference`, in `#[cfg(test)]`) has the old lines of the plan, so an edit of
plan.rs is made ONLY in the part of the file before its test module. The bugs whose code moved get the code of now:
15a and 15b (W is made from the words of the pieces since D170: the bug is the same rule), 22 (the call of `plan`
has the batch words since D170). Every other bug is plant-3b2.py's own edit.

Usage: plant-3b2-at-3c.py <repo> <out.json>   (ONLY=1,3)   Run it in a scratch copy of the checkout."""
import json, os, re, signal, subprocess, sys

here = os.path.dirname(os.path.abspath(__file__))
src = open(os.path.join(here, "plant-3b2.py")).read()
ns = {"__name__": "plant3b2", "sys": sys, "os": os}
# The constants and the bug list of plant-3b2.py, without its run (it starts at `def run(`).
exec(src[src.index("BASE = "):src.index("\ndef run(")], ns)
repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
RUNS, PLAN, STORE, PM = ns["RUNS"], ns["PLAN"], ns["STORE"], ns["PM"]
NOW = {
    "15a": [(PLAN, "            bw.mark[id as usize] = mark;", "            let _ = id;")],
    "15b": [(PLAN, "    for i in (0..n).filter(|i| !own(is[*i])) {\n        for &id in &bw.pieces[&number[i]].words {",
             "    for i in (0..n).filter(|i| !own(is[*i])).take(1) {\n        for &id in &bw.pieces[&number[i]].words {")],
    "22": [(STORE, "                                    let planned = plan(tables, hour, &c, &here, &mut self.next_piece, &mut self.batch_words);",
            "                                    let planned = Some(()).filter(|_| false).and_then(|_| plan(tables, hour, &c, &here, &mut self.next_piece, &mut self.batch_words));")],
}
BUGS = [(n, bug, runs, NOW.get(n, edits)) for n, bug, runs, edits in ns["BUGS"]]
TESTS = "\n#[cfg(test)]\nmod tests {"


def split(file, text):
    """(the part an edit may touch, the rest): plan.rs before its test module, any other file whole."""
    if file == PLAN:
        at = text.index(TESTS)
        return text[:at], text[at:]
    return text, ""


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
        head, rest = split(file, after[file])
        assert head.count(code) == 1, f"bug {n}: the code is in {file} {head.count(code)} times:\n{code}"
        after[file] = head.replace(code, planted) + rest
    caught_by, why = {}, []
    try:
        for file, s in after.items():
            open(os.path.join(repo, file), "w").write(s)
        for name in runs:
            failed, w = run(name)
            assert failed is not None or not isinstance(w, str), f"bug {n} does not compile:\n{w}"
            if failed:
                caught_by[name] = failed
                why += w
    finally:
        for file, s in before.items():
            open(os.path.join(repo, file), "w").write(s)
    rows.append({"step": "3b-2 again at gate 3c", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
