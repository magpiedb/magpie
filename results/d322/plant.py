#!/usr/bin/env python3
"""F-D322 (a delete whose query is refused). Plants one bug at a time in a scratch worktree of the branch, runs the
tests, puts the files back. A bug is one or more edits: each replaces `code` with `planted` in `file`. The unchanged
code must pass first, and again at the end.
Usage: plant.py <scratch worktree> <out.jsonl>   (ONLY=3,5 for some of the bugs)
Nothing else may build in that worktree while it runs. Every folder that the runs make is in the system's temporary
folder (the tests) or in the worktree (`stress/work`, `results/stress-crash-plant-*.json`)."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
NICE = ["nice", "-n", "15"]
RUNS = {
    "refused_delete": ["cargo", "test", "--release", "-p", "magpiedb", "--test", "refused_delete", "--", "--test-threads=2"],
    "model_refused_deletes": ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "--", "--test-threads=2", "model_refused_deletes"],
    "compat": ["cargo", "test", "--release", "-p", "magpiedb", "--test", "compat", "--", "--test-threads=2"],
    # The crash test: 6 kills with the log in the page cache. Its status is the status of the run (`pass` in its result).
    "stress_crash": ["cargo", "run", "--release", "-p", "magpie-stress", "--", "crash", "--durability", "os", "--n", "6", "--tag", "plant-os"],
}
CORE = ["refused_delete", "model_refused_deletes", "compat"]
DELETE, STORE = "crates/core/src/store/delete.rs", "crates/core/src/store.rs"
PAST = """                self.commit()?;
                return Ok(Deleted::Refused(why));"""
ARM = "            Err(why @ Error::InvalidQuery(_)) => {"
ANSWER = "                                Ok(delete::Deleted::Refused(why)) => Err(why),"
CHECK = """                let (spans, ts) = self.both();
                self.joined(&spans, &ts, tf)?;"""
REPLAY = "                        let (delete::Deleted::Done(_) | delete::Deleted::Refused(_)) = w.delete_traces(&what, seq, delete::Hook::None)?;"
FIND = "        let nums = match self.find(what, hook) {\n            Ok(nums) => nums,"
# (the bug, its edits, the runs)
BUGS = [
    ("main's rule: a query that is refused at its turn is a failure of the writer", [(DELETE, PAST, "                return Err(why);")], CORE + ["stress_crash"]),
    ("no commit past the record: the refused delete gives its error and leaves the record for a later commit", [(DELETE, PAST, "                return Ok(Deleted::Refused(why));")], CORE),
    ("a commit, but not past the record: it has the number of the record before", [(DELETE, PAST, "                self.applied_seq = seq - 1;\n" + PAST)], CORE),
    ("the refusal is swallowed: the caller gets Ok with nothing deleted", [(STORE, ANSWER, "                                Ok(delete::Deleted::Refused(_)) => Ok(DeleteReport::default()),")], CORE),
    ("a refused delete goes on as a delete of no trace (a no-op that the caller is not told of; a session loses its scores)",
     [(DELETE, FIND, "        let nums = match self.find(what, hook).or_else(|e| if matches!(e, Error::InvalidQuery(_)) { Ok(NumSet::default()) } else { Err(e) }) {\n            Ok(nums) => nums,")], CORE),
    ("the check at the call is skipped: main's line, the queries are built and none is run", [(DELETE, CHECK, "                self.plan_filter(tf, &mut Vec::new())?;")], CORE),
    ("an open stops by a refused record, as on main", [(STORE, REPLAY, "                        if let delete::Deleted::Refused(why) = w.delete_traces(&what, seq, delete::Hook::None)? {\n                            return Err(why);\n                        }")], CORE),
    ("an open ends its replay at a refused record: the records after it are not applied", [(STORE, REPLAY + "\n                        continue;", "                        if let delete::Deleted::Refused(_) = w.delete_traces(&what, seq, delete::Hook::None)? {\n                            break;\n                        }\n                        continue;")], CORE),
    ("the rule is for a filter only: a refused delete by user, session or id list fails the writer", [(DELETE, ARM, "            Err(why @ Error::InvalidQuery(_)) if matches!(what, DeleteTraces::Filter(_)) => {")], CORE),
    ("every error of the search for the traces is a refusal, also a read that failed: the store goes on, and the record is committed past",
     [(DELETE, ARM, "            Err(why) => {"), (DELETE, "            Err(e) => return Err(e),\n        };\n        let res = self.delete_inner(what, nums);", "        };\n        let res = self.delete_inner(what, nums);")], CORE),
]


def run(names, keep=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error). `keep`: the output of a run that
    failed goes to the file `<out>.<keep>.<run name>.txt` (a failure of the unchanged code must be read)."""
    res = {}
    for name in names:
        try:
            r = subprocess.run(NICE + RUNS[name], cwd=repo, env=env, capture_output=True, text=True, timeout=2400)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 40 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        if name == "stress_crash":
            result = json.load(open(os.path.join(repo, "results/stress-crash-plant-os.json")))
            assert (r.returncode == 0) == bool(result["pass"]), f"{name}: exit {r.returncode}, pass {result['pass']}"
            res[name] = None if result["pass"] else [f[:300] for f in result["failures"][:3]]
            continue
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if keep and r.returncode != 0:
            open(f"{out}.{keep}.{name}.txt", "w").write(text)
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
base, err = run(list(RUNS), "before")
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in the fix of D322 (F-D322) by results/d322/plant.py: it replaces `code` with `planted` in `file`, runs the runs of the bug, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS.items()) + ". The unchanged code passed all of them before the first bug and after the last."}]
for n, (bug, edits, names) in enumerate(BUGS, 1):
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
    rows.append({"step": "D322", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(list(RUNS), "after")
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
