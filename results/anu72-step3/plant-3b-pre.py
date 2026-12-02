#!/usr/bin/env python3
"""ANU-72, a precondition of gate 3b: the purge test covers a stored piece (F63, "Limit (the review of part 2)").
Plants one bug at a time, runs the two purge tests of `tests/delete.rs` (`the_bytes_are_gone_after_a_purge`, the
old one, and `the_bytes_of_stored_pieces_are_gone_after_a_purge`, the new one), puts the files back. A bug is one
or more edits: each replaces `code` with `planted` in `file`. The unchanged code must pass first, and again at the
end. `caught_by` names the test that failed: a bug that only the new test catches shows what the old one missed.

Usage: plant-3b-pre.py <repo> <out.json>   (ONLY=1,3 for some of the bugs)
Run it in a scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source. About
one minute for each bug."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH", "MODEL_SEED"]:
    env.pop(name, None)
RUN = ["cargo", "test", "--release", "-p", "magpiedb", "--test", "delete", "--", "the_bytes"]
STORE = "crates/core/src/store.rs"
DELETE = "crates/core/src/store/delete.rs"
WAL = "crates/core/src/wal.rs"

BUGS = [
    (1, "a store with the cut marks every trace hour dirty from its open, as the old purge test did: every document is written whole at its commit, so no piece and no end bytes are stored", [
        (STORE, "        let force = Arc::new(std::sync::atomic::AtomicU64::new(testing::DIRTY.get()));\n",
         "        let force = Arc::new(std::sync::atomic::AtomicU64::new(if cut { 1 } else { testing::DIRTY.get() }));\n")]),
    (2, "the purge skips the segments that hold the old copies of a rebuild: it writes again only the segments to which the last commit with deletes gave deleted documents (the old copies died at the commit of the rebuild, before the delete)", [
        (DELETE, "            let groups = if first && !testing::PURGE_ALONE.load(Relaxed) {\n                rule.purge_plan()\n",
         "            let groups = if first && !testing::PURGE_ALONE.load(Relaxed) {\n"
         "                let last = w.index().searchable_segment_metas()?.iter().filter_map(|m| m.delete_opstamp()).max();\n"
         "                rule.purge_plan().into_iter().map(|g| g.into_iter().filter(|m| m.delete_opstamp() == last).collect::<Vec<_>>()).filter(|g| !g.is_empty()).collect::<Vec<_>>()\n")]),
    (3, "a delete leaves a piece of an old copy: the delete of a rebuild is lost, so the old copy of the committed document, with its pieces, stays a live document beside the whole copy", [
        (STORE, "            self.index.delete_query(Box::new(BooleanQuery::intersection(gone)))?;\n            testing::abort_in_rebuild(0);\n",
         "            drop(gone);\n            testing::abort_in_rebuild(0);\n")]),
    (4, "a file of the write log or of the spool is not removed at the commit that holds its records (bug 32 of 3a-2, on the store with stored pieces)", [
        (WAL, "            } else {\n                remove(path)\n            };", "            } else {\n                let _ = remove;\n                Ok(())\n            };")]),
]


def run():
    """-> ([failed tests] or None when the run passed, compile error)."""
    p = subprocess.Popen(RUN, cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=900)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
        p.communicate()
        return ["(the run did not end in 15 minutes: a test hangs)"], ""
    if "error: could not compile" in text or "error[E" in text:
        return None, text[-3000:]
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    assert (p.returncode == 0) == (not failed), f"exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
    # The first line of each failure: where and why (no text of a data set: the secrets are made-up words).
    why = re.findall(r"panicked at (\S+):\n(.{0,200})", text)
    return (failed or None), why


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
code_at = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
base, err = run()
assert base is None and not isinstance(err, str), f"the unchanged code does not pass: {base} {err}"
rows = []
for n, bug, edits in BUGS:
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
        failed, why = run()
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert failed is not None or not isinstance(why, str), f"bug {n} does not compile:\n{why}"
    tests = ["the_bytes_are_gone_after_a_purge", "the_bytes_of_stored_pieces_are_gone_after_a_purge"]
    rows.append({"step": "3b precondition: purge with stored pieces", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits],
                 "caught": bool(failed), "caught_by": {"delete": failed} if failed else {}, "tests_that_passed": [t for t in tests if t not in (failed or [])],
                 "failed_at": [f"{at}: {msg}" for at, msg in why], "code_at": code_at})
    print(n, bug, f"caught by {failed}" if failed else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
again, err = run()
assert again is None and not isinstance(err, str), "the code put back does not pass"
print("put back: pass")
