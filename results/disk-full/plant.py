#!/usr/bin/env python3
"""F-FULL (a full disk: the reserve, the health, the reopen by the server). Plants one bug at a time in a scratch
worktree of the branch, runs the tests of the bug, puts the files back. A bug is one or more edits: each replaces
`code` with `planted` in `file`. The unchanged code must pass first, and again at the end.
Usage: plant.py <scratch worktree> <out.jsonl>   (ONLY=3,5 for some of the bugs; CHECK=1: no run, only a look that
the code of every bug is still in its file, for after a merge)
Each cargo step runs through the slot wrapper of this Mac (~/magpie-work-notes/slot.sh: one heavy job at a time for
each helper); do NOT start the script itself through the wrapper. Nothing else may build in that worktree while it
runs. The tests make their disk images and stores in folders of their own in the temporary folder and remove them."""
import json, os, re, signal, subprocess, sys, tempfile, time

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
env.setdefault("MAGPIE_SLOTS", "5")
env.setdefault("MAGPIE_LOADMAX", "40")
SLOT, SLOTS = os.path.expanduser("~/magpie-work-notes/slot.sh"), os.path.expanduser("~/magpie-work-notes/slots")
NICE = ["nice", "-n", "15"]
RUNS = {
    "core-unit": ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "--test-threads=2", "space::", "a_merge_with_no_room", "a_merge_that_has_ended"],
    "core": ["cargo", "test", "--release", "-p", "magpiedb", "--test", "disk_space", "--", "--test-threads=2"],
    "server-unit": ["cargo", "test", "--release", "-p", "magpie-server", "--lib", "--", "--test-threads=2"],
    "server": ["cargo", "test", "--release", "-p", "magpie-server", "--test", "disk_full", "--", "--test-threads=2"],
}
STORE, SPACE, DELETE, MERGE = "crates/core/src/store.rs", "crates/core/src/space.rs", "crates/core/src/store/delete.rs", "crates/core/src/merge.rs"
LIB, LOCAL, TENANTS = "crates/server/src/lib.rs", "crates/server/src/local.rs", "crates/server/src/tenants.rs"
ROOM = "        self.room(bytes.max(record.as_ref().map_or(0, |r| r.bytes.len())))?;\n        self.submit(bytes, record, op)?;"
SCORES = "            self.room(bytes)?;\n            self.submit(bytes, record, Prepared::Scores(docs, bytes))?;"
OPEN = "    Some(open_sum(free, Space::new(dir, min_free, None).min(), log, unfinished))"
FALLBACK = "        if !(e.disk_full() || low.is_some()) {"
OWN = "            Some(f) => f.space.room(f.pending(), (bytes as u64).saturating_mul(1 + COMMIT_ROOM)),"
FIRST = "        remove_unfinished(&tindex, &tpath, false)?;\n        remove_unfinished(&index, &path, false)?;\n"
WAITING = "    let waiting = (*shared.queued.lock().unwrap() as u64).saturating_add(shared.indexed.load(Relaxed));"
# (the bug, its edits, its runs: the one that is expected to catch it first; the others only if it does not)
BUGS = [
    ("no reserve for spans: `write` and `upsert` do not ask for room", [(STORE, ROOM, "        self.submit(bytes, record, op)?;")], ["core", "server"]),
    ("no reserve for scores", [(STORE, SCORES, "            self.submit(bytes, record, Prepared::Scores(docs, bytes))?;")], ["core"]),
    ("a refused write is in the write log: the room is asked after the record is appended", [(STORE, ROOM, "        let size = bytes.max(record.as_ref().map_or(0, |r| r.bytes.len()));\n        self.submit(bytes, record, op)?;\n        self.room(size)?;")], ["core"]),
    ("the bytes that wait for their commit are not counted", [(STORE, OWN, OWN.replace("f.pending()", "0"))], ["core", "server"]),
    ("the bytes of the write itself are not counted", [(STORE, OWN, OWN.replace("(bytes as u64).saturating_mul(1 + COMMIT_ROOM)", "0"))], ["core"]),
    ("a delete is refused under the reserve too", [(DELETE, "        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;\n        match what {", "        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;\n        self.room(1)?;\n        match what {")], ["core", "server"]),
    ("`health` does not see a writer that failed", [(STORE, "        if let Some(why) = f.shared.failed.lock().unwrap().clone() {\n            return Health::Failed(why);\n        }\n", "")], ["core", "server-unit", "server"]),
    ("`health` forgets the last refused write: a store that refuses writes says Ok", [(SPACE, ".saturating_add(self.margin.load(Relaxed))", "")], ["core"]),
    ("`disk_full` does not know the error of the system inside a wrapped error", [(SPACE, "        Error::Index(t) => by_text(t.to_string()),", "        Error::Index(_) => false,")], ["core-unit", "core", "server"]),
    ("`/healthz` always says ok", [(LIB, "    srv.health().into_response()", "    (StatusCode::OK, local::HEALTHY).into_response()")], ["server"]),
    ("the server never opens a failed store again", [(LOCAL, "                    let opened = self.reopen();", "                    let opened = false;")], ["server-unit", "server"]),
    ("no read-only start: a store that does not open for writing stops the start, also on a full disk", [(LOCAL, FALLBACK, "        if true {")], ["server"]),
    ("a read-only start for every error: a second server starts next to the first one", [(LOCAL, FALLBACK, "        if false {")], ["server"]),
    ("a write on a store that is held read-only does not say why", [(LIB, "                Stores::Local(l) => l.no_writes(),", "                Stores::Local(_) => Ok(()),")], ["server"]),
    ("the log has no line when the store cannot write", [(LOCAL, "                if state.said != Said::Cannot {", "                if false {")], ["server"]),
    ("the log has no line when the disk is nearly full", [(LOCAL, "                if state.said != Said::NearlyFull {", "                if false {")], ["server"]),
    ("the store of a tenant whose writer failed is not opened again", [(TENANTS, "                Health::Failed(_) => Arc::strong_count(s) == 1 && room(),", "                Health::Failed(_) => false,")], ["server-unit", "server"]),
    ("the bytes that the writer thread has handed to the index, and that are in no commit, are not counted", [(STORE, WAITING, "    let waiting = *shared.queued.lock().unwrap() as u64;")], ["core"]),
    ("a merge starts under the reserve: the store does not ask for its room", [(STORE, "        wanted == 0 || space.merge_room(pending(&shared), wanted.saturating_mul(MERGE_ROOM))", "        let _ = (&space, wanted);\n        true")], ["core"]),
    ("the merge rule does not look at the room on the disk", [(MERGE, "                let start = room(running, wanted);", "                let start = room(running, wanted) || true;")], ["core-unit", "core"]),
    ("an open on a full disk does not remove the files of no commit first", [(STORE, FIRST, "")], ["core", "server"]),
    ("the room of an open does not count the write log", [(SPACE, "    (free.saturating_add(unfinished), log.saturating_mul(OPEN_ROOM).saturating_add(reserve))", "    (free.saturating_add(unfinished), log.saturating_mul(0).saturating_add(reserve))")], ["core-unit"]),
    ("the room of an open does not count the segment files that the open removes", [(SPACE, "    (free.saturating_add(unfinished), log.saturating_mul(OPEN_ROOM).saturating_add(reserve))", "    (free, log.saturating_mul(OPEN_ROOM).saturating_add(reserve))")], ["core-unit"]),
    ("the server closes a failed store for an open that has no room", [(LOCAL, "                if reopen && Instant::now() >= state.next && room() {", "                if reopen && Instant::now() >= state.next {")], ["server-unit", "server"]),
    ("the failed store of a tenant is closed for an open that has no room", [(TENANTS, "                Health::Failed(_) => Arc::strong_count(s) == 1 && room(),", "                Health::Failed(_) => Arc::strong_count(s) == 1 || room(),")], ["server-unit", "server"]),
    ("no repair before the read-only open: a store between its two commits is not opened read-only", [(LOCAL, "    let repaired = magpiedb::internals::repair(dir, opts);", "    let repaired: Result<(), magpiedb::Error> = Ok(());\n    let _ = opts;")], ["server-unit", "server"]),
    ("a store that is held read-only is never opened for writing again", [(LOCAL, "        if matches!(self.slot.read().unwrap().as_ref().map(|s| s.health()), Some(Health::ReadOnly)) {\n            return match writer(&self.why) {", "        if matches!(self.slot.read().unwrap().as_ref().map(|s| s.health()), Some(Health::ReadOnly)) {\n            return match None::<Arc<Store>> {")], ["server-unit", "server"]),
    ("the close does not look one last time: a change of state in the last second has no log line", [(LOCAL, "        self.step(false);\n        self.stopping.store(true, Relaxed);", "        self.stopping.store(true, Relaxed);")], ["server-unit", "server"]),
    ("no read-only fall-back after a reopen that failed while the server runs: the store is then not open at all", [(LOCAL, "        *slot = writer.or_else(|| match open_read_only(&self.dir, &self.opts) {", "        *slot = writer.or_else(|| match Err::<Store, magpiedb::Error>(magpiedb::Error::ReadOnly) {")], ["server-unit", "server"]),
    # The review of 99dd8a2 (M1, M2, M3), and what was found with them.
    ("M1: a merge that has ended keeps its room when Tantivy gives the rule no list (one segment is left, or none)", [(MERGE, "                in_merge.retain(|id, _| named.contains(id));\n", "")], ["core", "core-unit"]),
    ("a merge that the rule starts is not counted while it runs", [(MERGE, "                        in_merge.extend(c.0.iter().map(|id| (*id, size.get(id).copied().unwrap_or(0))));\n", "")], ["core-unit"]),
    ("M2: a score counts as 256 bytes for the reserve, whatever its texts hold", [(STORE, SCORES, SCORES.replace("self.room(bytes)?;", "self.room(SCORE_BYTES * n)?;"))], ["core"]),
    ("M2: an accepted score counts as nothing until its commit", [(STORE, SCORES, SCORES.replace("self.submit(bytes, record, Prepared::Scores(docs, bytes))?;", "self.submit(0, record, Prepared::Scores(docs, 0))?;"))], ["core"]),
    ("M2: a score that the writer thread has handed to the index counts as nothing until its commit", [(STORE, "                // Until the commit: the index holds them, and their commit still needs room (`Shared::indexed`).\n                self.uncommitted_bytes += bytes;\n", "                let _ = bytes;\n")], ["core"]),
    ("the room of a write of spans is not its record: a span with large attributes counts as 4 KB", [(STORE, ROOM, "        self.room(bytes)?;\n        self.submit(bytes, record, op)?;")], ["core"]),
    ("M3: the reserve of an open is 5% of the volume, with no upper limit", [(SPACE, OPEN, OPEN.replace(".min(), log", ".min().max(volume(dir).map_or(0, |v| v.1 / SHARE)), log"))], ["core", "core-unit"]),
    # After the first whole run (35 of 36: no test caught "does not remove the files of no commit first").
    ("the first removal of an open takes the lock of Tantivy: a file that must be made", [(STORE, FIRST, FIRST.replace("false", "true"))], ["core"]),
]


def step(cmd):
    """One cargo step, through the slot wrapper. -> (exit code, output). The 50 minutes of a step start when it has
    its slot: the wait for a slot has no limit. A step that does not end is stopped, and the script ends: the
    tests of that step can have left a disk image mounted (`hdiutil info`), and a person must look."""
    with tempfile.TemporaryFile("w+") as log:
        p = subprocess.Popen([SLOT] + NICE + cmd, cwd=repo, env=env, stdout=log, stderr=subprocess.STDOUT, text=True, start_new_session=True)
        held = None
        while p.poll() is None:
            if held is None and any(open(os.path.join(SLOTS, d, "pid")).read().strip() == str(p.pid) for d in os.listdir(SLOTS) if os.path.exists(os.path.join(SLOTS, d, "pid"))):
                held = time.time()
            if held is not None and time.time() - held > 3000:
                os.killpg(p.pid, signal.SIGTERM)
                p.wait()
                log.seek(0)
                sys.exit(f"a step did not end in 50 minutes ({' '.join(cmd)}): stopped. Look for mounted test images (hdiutil info). Its output ends:\n{log.read()[-3000:]}")
            time.sleep(2)
        log.seek(0)
        return p.returncode, log.read()


def run(names, keep=None, first=False):
    """-> ({run name: [failed tests] or None when the run passed}, compile error). `keep`: the output of a run that
    failed goes to the file `<out>.<keep>.<run name>.txt` (a failure of the unchanged code must be read). `first`:
    stop after the first run that has a failed test (a planted bug is caught then; its other runs are not run)."""
    res = {}
    for name in names:
        if first and any(res.values()):
            break
        code, text = step(RUNS[name])
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if keep and code != 0:
            open(f"{out}.{keep}.{name}.txt", "w").write(text)
        assert (code == 0) == (not failed), f"{name}: exit {code} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
if os.environ.get("CHECK"):
    # CHECK=1: no run. Is the code of every bug in its file exactly once? (After a merge or a change of the files.)
    bad = [(n, file, open(os.path.join(repo, file)).read().count(code)) for n, (_, edits, _) in enumerate(BUGS, 1) for file, code, _ in edits]
    bad = [b for b in bad if b[2] != 1]
    sys.exit(f"the code of these bugs is not in its file exactly once (bug, file, times): {bad}" if bad else print(f"{len(BUGS)} bugs: the code of each is in its file once"))
# A run of this script that was ended in the middle leaves its bug in the files: never go on from that.
dirty = subprocess.run(["git", "status", "--porcelain"], cwd=repo, capture_output=True, text=True).stdout.strip()
assert not dirty, f"the scratch worktree is not clean:\n{dirty}"
base, err = run(list(RUNS), "before")
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in the fix of the full disk (F-FULL) by results/disk-full/plant.py: it replaces `code` with `planted` in `file`, runs the runs of the bug, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS.items()) + ". Each run goes through the slot wrapper of the machine, with `nice -n 15`. The unchanged code passed every run before the first bug and after the last. A bug is caught by the first of its runs that has a failed test; its other runs are then not run (`runs_not_run`)."}]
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
        res, err = run(names, first=True)
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "full disk", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed], "runs_not_run": [name for name in names if name not in res]})
    print(n, bug, "caught by " + ", ".join(f"{k} {v}" for k, v in caught_by.items()) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(list(RUNS), "after")
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
