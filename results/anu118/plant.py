#!/usr/bin/env python3
"""ANU-118 (the upgrade in place), the planted bugs of each gate (docs/DESIGN-UPGRADE.md B12). Plants one bug at a
time in a scratch worktree of the branch, runs the runs of the bug, puts the files back. A bug is one or more edits:
each replaces `code` with `planted` in `file`. The unchanged code must pass every run first, and again at the end.

Usage: plant.py <gate: L or R> <scratch worktree> <out.jsonl>   (ONLY=3,5 for some of the bugs)
       MINIO_BIN=<the MinIO binary> for the runs with S3 (without it those runs are refused, not skipped).
Nothing else may build in that worktree while it runs. Every folder that the runs make is in the system's temporary
folder (the tests) or in the worktree (`target/`, `stress/work`)."""
import json, os, re, subprocess, sys

gate, repo, out = sys.argv[1], sys.argv[2], sys.argv[3]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
NICE = ["nice", "-n", "15"]
CORE = ["cargo", "test", "--release", "-p", "magpiedb"]
S3 = ["cargo", "test", "--release", "-p", "magpie-server", "--features", "magpiedb/test-gen-layout", "--target-dir", "target/test-feature-test-gen-layout", "--test", "s3"]
# (the command, more environment). GEN 1: every new store in a generation with a decoy old store in its store
# folder. GEN 2: in a generation with nothing else in the store folder (as after `--finalize`).
RUNS = {
    "generations": (CORE + ["--test", "generations", "--test", "compat", "--", "--test-threads=2"], {}),
    "gen_layout_core": (CORE + ["--test", "generations", "--test", "compat", "--test", "backup", "--test", "references", "--test", "disk_space", "--", "--test-threads=2"], {"MAGPIE_TESTING_GEN_LAYOUT": "1"}),
    "gen_layout_s3": (S3, {"MAGPIE_TESTING_GEN_LAYOUT": "1", "S3_TESTS": "require"}),
    "gen_layout_s3_no_old_store": (S3, {"MAGPIE_TESTING_GEN_LAYOUT": "2", "S3_TESTS": "require"}),
}
DOOR, STORE, UPGRADE, BACKUP, SPACE, S3W = "crates/core/src/door.rs", "crates/core/src/store.rs", "crates/core/src/upgrade.rs", "crates/core/src/backup.rs", "crates/core/src/space.rs", "crates/s3/src/writer.rs"
BOTH = ["generations", "gen_layout_core"]
# (the bug, its edits, the runs)
BUGS = {"L": [
    ("the door reads the commit payloads of the store folder, also for a store in a generation",
     [(DOOR, 'vec![live.join("meta.json"), live.join(crate::store::TRACES_DIR).join("meta.json")]', 'vec![path.join("meta.json"), path.join(crate::store::TRACES_DIR).join("meta.json")]')], BOTH),
    ("the write log is opened in the store folder", [(STORE, "Wal::open(&path, span_seq,", "Wal::open(&root, span_seq,")], BOTH),
    ("the spool of the store folder is emptied, not the one of the generation",
     [(STORE, "                crate::wal::empty_spool(&live)?;", "                crate::wal::empty_spool(&root)?;")], BOTH),
    ("the leftover rule removes the generation below the live one too", [(UPGRADE, "is_some_and(|g| g > live_gen)", "is_some_and(|g| g != live_gen)")], BOTH),
    ("the leftover rule runs before the door",
     [(STORE, "        let look = crate::door::look(&root, false)?;\n        let path = match look {",
       "        crate::upgrade::remove_leftovers(&root, &crate::door::live(&root).unwrap_or_else(|_| root.clone()))?;\n        let look = crate::door::look(&root, false)?;\n        let path = match look {")], BOTH),
    ("the backup copies the files of the store folder", [(BACKUP, "let snap = snapshot(&live).map_err(|e| named(e, &live, from))?;", "let snap = snapshot(from)?;")], BOTH),
    ("disk_bytes counts the files of the store folder",
     [(STORE, "        let Some((_, path)) = &self.path else {\n            return Ok(self.follow", "        let Some((path, _)) = &self.path else {\n            return Ok(self.follow")], BOTH),
    ("the uploader opens the files of a commit in the store folder",
     [(S3W, "(magpiedb::internals::live_folder(&self.dir)?, uploaded.clone(), Feed(waiting.clone()), status.clone());", "(self.dir.clone(), uploaded.clone(), Feed(waiting.clone()), status.clone());")], ["gen_layout_s3"]),
    ("a record that names a generation with no folder becomes a new store", [(DOOR, "            if !live.is_dir() {", "            if false {")], BOTH),
    ("open_room reads the log and the segment files of the store folder",
     [(SPACE, "log_and_unfinished(&crate::door::live(dir).unwrap_or_else(|_| dir.to_path_buf()));", "log_and_unfinished(dir);")], BOTH),
    ("the S3 writer asks the store folder if it has a store (has_store)",
     [(S3W, 'let has_store = !restoring && magpiedb::internals::live_folder(dir)?.join("meta.json").exists();', 'let has_store = !restoring && dir.join("meta.json").exists();')], ["gen_layout_s3", "gen_layout_s3_no_old_store"]),
    ("the S3 writer reads the commit number of the store folder (local_seq)",
     [(S3W, 'std::fs::read(magpiedb::internals::live_folder(dir)?.join("meta.json"))?', 'std::fs::read(dir.join("meta.json"))?')], ["gen_layout_s3", "gen_layout_s3_no_old_store"]),
    ("an open of a generation folder is taken as an open of a store folder", [(DOOR, "Some(up) if is_gen && up.join(RECORD).exists() =>", "Some(up) if false && is_gen && up.join(RECORD).exists() =>")], BOTH),
    ("the backup looks in the store folder for writes that are only in the write log",
     [(BACKUP, "    all_committed(from, &live, snap.point.wal_seq)?;", "    all_committed(from, from, snap.point.wal_seq)?;")], BOTH),
]}[gate]


def run(names, keep=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error). `keep`: the output of a run that
    failed goes to the file `<out>.<keep>.<run name>.txt` (a failure of the unchanged code must be read)."""
    res = {}
    for name in names:
        cmd, more = RUNS[name]
        if "S3_TESTS" in more:
            assert os.path.isfile(env.get("MINIO_BIN", "")), "MINIO_BIN must be the MinIO binary for the runs with S3"
        try:
            r = subprocess.run(NICE + cmd, cwd=repo, env=dict(env, **more), capture_output=True, text=True, timeout=2400)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 40 minutes: a test hangs)"]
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
used = sorted({n for i, (_, _, names) in enumerate(BUGS, 1) if not only or i in only for n in names})
base, err = run(used, "before")
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": f"Bugs planted one at a time in the code of gate {gate} of ANU-118 by results/anu118/plant.py: it replaces `code` with `planted` in `file`, runs the runs of the bug, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(f'{k}={v}' for k, v in RUNS[n][1].items())} {' '.join(RUNS[n][0])})" for n in used) + ". The unchanged code passed all of them before the first bug and after the last."}]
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
    rows.append({"step": f"ANU-118 gate {gate}", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(used, "after")
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
