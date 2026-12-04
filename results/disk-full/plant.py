#!/usr/bin/env python3
"""F-FULL (a full disk: the reserve, the health, the reopen by the server). Plants one bug at a time in a scratch
worktree of the branch, runs the tests of the bug, puts the files back. A bug is one or more edits: each replaces
`code` with `planted` in `file`. The unchanged code must pass first, and again at the end.
Usage: plant.py <scratch worktree> <out.jsonl>   (ONLY=3,5 for some of the bugs)
Start it through the slot wrapper (it is one heavy job). Nothing else may build in that worktree while it runs.
The tests make their disk images and stores in folders of their own in the temporary folder and remove them."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
NICE = ["nice", "-n", "15"]
RUNS = {
    "core": ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--test", "disk_space", "--", "--test-threads=2", "space::", "under_the", "a_store_opens", "an_accepted", "the_reserve", "a_write_on"],
    "server": ["cargo", "test", "--release", "-p", "magpie-server", "--test", "disk_full", "--", "--test-threads=1"],
}
STORE, SPACE, DELETE = "crates/core/src/store.rs", "crates/core/src/space.rs", "crates/core/src/store/delete.rs"
LIB, LOCAL, TENANTS = "crates/server/src/lib.rs", "crates/server/src/local.rs", "crates/server/src/tenants.rs"
ROOM = "        self.room(bytes)?;\n        self.submit(bytes, record, op)?;"
FALLBACK = "        if !(e.disk_full() || low.is_some()) {"
# (the bug, its edits, the runs)
BUGS = [
    ("no reserve for spans: `write` and `upsert` do not ask for room", [(STORE, ROOM, "        self.submit(bytes, record, op)?;")], ["core", "server"]),
    ("no reserve for scores", [(STORE, "            self.room(SCORE_BYTES * n)?; // the reserve, as for spans\n", "")], ["core"]),
    ("a refused write is in the write log: the room is asked after the record is appended", [(STORE, ROOM, "        self.submit(bytes, record, op)?;\n        self.room(bytes)?;")], ["core"]),
    ("the bytes that wait for their commit are not counted", [(STORE, "            Some(f) => f.space.room(f.pending(), bytes as u64),", "            Some(f) => f.space.room(0, bytes as u64),")], ["core", "server"]),
    ("the bytes of the write itself are not counted", [(SPACE, "let (free, own) = (self.free(), bytes.saturating_mul(2));", "let (free, own) = (self.free(), bytes.saturating_mul(0));")], ["core"]),
    ("a delete is refused under the reserve too", [(DELETE, "        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;\n        match what {", "        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;\n        self.room(1)?;\n        match what {")], ["core", "server"]),
    ("`health` does not see a writer that failed", [(STORE, "        if let Some(why) = f.shared.failed.lock().unwrap().clone() {\n            return Health::Failed(why);\n        }\n", "")], ["core", "server"]),
    ("`health` forgets the last refused write: a store that refuses writes says Ok", [(SPACE, ".saturating_add(self.margin.load(Relaxed))", "")], ["core"]),
    ("`disk_full` does not know the error of the system inside a wrapped error", [(SPACE, "        Error::Index(t) => by_text(t.to_string()),", "        Error::Index(_) => false,")], ["core", "server"]),
    ("`/healthz` always says ok", [(LIB, "    srv.health().into_response()", "    (StatusCode::OK, local::HEALTHY).into_response()")], ["server"]),
    ("the server never opens a failed store again", [(LOCAL, "                    let opened = self.reopen();", "                    let opened = false;")], ["server"]),
    ("no read-only start: a store that does not open for writing stops the start, also on a full disk", [(LOCAL, FALLBACK, "        if true {")], ["server"]),
    ("a read-only start for every error: a second server starts next to the first one", [(LOCAL, FALLBACK, "        if false {")], ["server"]),
    ("a write on a store that is held read-only does not say why", [(LIB, "                Stores::Local(l) => l.no_writes(),", "                Stores::Local(_) => Ok(()),")], ["server"]),
    ("the log has no line when the store cannot write", [(LOCAL, "                if state.said != Said::Cannot {", "                if false {")], ["server"]),
    ("the log has no line when the disk is nearly full", [(LOCAL, "                if state.said != Said::NearlyFull {", "                if false {")], ["server"]),
    ("the store of a tenant whose writer failed is not opened again", [(TENANTS, "                Health::Failed(_) => Arc::strong_count(s) == 1 && room(),", "                Health::Failed(_) => false,")], ["server"]),
]


def run(names, keep=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error). `keep`: the output of a run that
    failed goes to the file `<out>.<keep>.<run name>.txt` (a failure of the unchanged code must be read)."""
    res = {}
    for name in names:
        try:
            r = subprocess.run(NICE + RUNS[name], cwd=repo, env=env, capture_output=True, text=True, timeout=3000)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 50 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if keep and r.returncode != 0:
            open(f"{out}.{keep}.{name}.txt", "w").write(text)
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
base, err = run(list(RUNS), "before")
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in the fix of the full disk (F-FULL) by results/disk-full/plant.py: it replaces `code` with `planted` in `file`, runs the runs of the bug, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS.items()) + ". The unchanged code passed both before the first bug and after the last."}]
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
    rows.append({"step": "full disk", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(f"{k} {v}" for k, v in caught_by.items()) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(list(RUNS), "after")
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
