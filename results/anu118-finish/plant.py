#!/usr/bin/env python3
"""ANU-118, the end of the upgrade in place: the planted bugs of the 12 points of the last review, of the parallel rebuild
and of gate S (a store in a bucket). One bug at a time: it replaces `code` with `planted` in `file`, runs the runs of the
bug, and puts the file back. A bug of a point is the fault as the review found it: so "caught" also means that the test of
the point fails without its fix. The unchanged code passes every run first, and again at the end.

Usage (Linux, in the folder of the repository; nothing else may build there meanwhile):
  MINIO_BIN=<minio> python3 results/anu118-finish/plant.py <out.jsonl>     ONLY=3,5: some of the bugs. CHECK=1: no run, only a
  look that the code of every bug is in its file once."""
import json, os, re, subprocess, sys

OUT = sys.argv[1]
T = "target/test-feature-test-next-format"
SERVER = ["cargo", "test", "--release", "-p", "magpie-server", "--features", "magpiedb/test-next-format", "--target-dir", T]
CORE = ["cargo", "test", "--release", "-p", "magpiedb", "--features", "test-next-format", "--target-dir", T]
OLD = os.path.abspath("target/plant-old-server")
S3 = {"S3_TESTS": "require", "MAGPIE_OLD_BIN": OLD, "S3_UPGRADE_KILLS": "30"}
RUNS = {
    "server": (SERVER + ["--test", "upgrade", "--", "--test-threads=8"], {}),
    "server_unit": (SERVER + ["--lib", "--", "upgrad"], {}),
    "core": (CORE + ["--test", "upgrade", "--test", "upgrade_memory", "--test", "fixtures_more", "--", "--test-threads=8"], {}),
    "core_unit": (CORE + ["--lib", "--", "ordered", "upgrade"], {}),
    "s3": (SERVER + ["--test", "s3", "--", "upgrade"], S3),
    "s3_unit": (["cargo", "test", "--release", "-p", "magpie-s3", "--features", "magpiedb/test-next-format", "--target-dir", T, "--lib"], {}),
    "s3_lease": (SERVER + ["--test", "s3", "--", "a_long_upload"], S3),
}
DESK, MAIN, TEN, SRV = (f"crates/server/src/{n}.rs" for n in ("upgrading", "main", "tenants", "upgrade"))
DOCTOR, HEALTH = "crates/server/src/doctor.rs", "crates/server/dist/healthcheck.sh"
UP, UPG, STORE, ORD = "crates/core/src/store/upgrade.rs", "crates/core/src/upgrade.rs", "crates/core/src/store.rs", "crates/core/src/ordered.rs"
S3W, S3L = "crates/s3/src/writer.rs", "crates/s3/src/lib.rs"
# (the part, the bug, its edits, the runs)
BUGS = [
    ("point 1", "no request is answered while the store is upgraded (the ports wait)", [(DESK, 'let http = Router::new().fallback(answer)', 'let http = Router::new().fallback(|| std::future::pending::<Response>())')], ["server"]),
    ("point 1", "health does not say that an upgrade runs", [(DESK, '    let text = text.strip_prefix(WORD).unwrap_or(text);\n    format!(', '    let text = if text.contains("failed") { text.strip_prefix(WORD).unwrap_or(text) } else { "not ready" };\n    format!(')], ["server", "server_unit"]),
    ("point 1", "an answer of the API has no Retry-After (the word of the upgrade is not in the list)", [("crates/server/src/lib.rs", "let upgrade = message.starts_with(upgrading::WORD);", "let upgrade = false;"), ("crates/server/src/api.rs", "let upgrade = self.1.starts_with(crate::upgrading::WORD);", "let upgrade = false;")], ["server"]),
    ("point 1", "the starts of an upgrade are not counted: a limit on the time of a start stops it for ever", [(UP, "starts: before + 1,", "starts: 1,")], ["server", "core"]),
    ("point 1", "a stop does not end the upgrade: the server waits for its end", [(UP, "        if !self.stopped() {", "        if !self.stopped() || true {")], ["server", "core"]),
    ("point 1", "after a failed upgrade the server does not see that a person ran the command", [(DESK, "                    if !c.needed {\n                        eprintln!", "                    if !c.needed && c.from == 0 {\n                        eprintln!")], ["server"]),
    ("point 1", "the health check of the image calls a server that upgrades unhealthy", [(HEALTH, '" the store is being upgraded"*)', '" no such line"*)')], ["server"]),
    ("point 1", "`doctor` gives the advice of a full disk for an upgrade", [(DOCTOR, 'upgrade.unwrap_or("see', 'upgrade.filter(|_| false).unwrap_or("see')], ["server"]),
    ("point 2", "the open of a tenant leaves the old files that a stop after the publish left", [(STORE, "                upgrade::finish_auto(&root, &live)?;\n", "")], ["server", "core"]),
    ("point 3", "a path with a space has no quotes in a command", [(UPG, "    if !word.is_empty() && word.chars().all(plain) {", "    if !word.is_empty() && word.chars().all(plain) || true {")], ["server"]),
    ("point 4", "the command on the folder of a writer does not say that a bucket has the old files", [(SRV, '    if !dir.join("s3-writer.json").exists() {', '    if !dir.join("s3-writer.json").exists() || true {')], ["s3"]),
    ("point 5", "a panic in the upgrade of a tenant ends the thread", [(TEN, "let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::upgrading::run(&format!(\"the store of tenant {id:?}\"), &dir, &opts, &progress)))\n                    .map_or_else(|_| Err(\"it stopped by a panic (above)\".to_string()), |done| done.map_err(|e| crate::upgrading::why(&e)));", "let done = crate::upgrading::run(&format!(\"the store of tenant {id:?}\"), &dir, &opts, &progress).map_err(|e| crate::upgrading::why(&e));")], ["server"]),
    ("point 6", "the deletes that were not run are not in the log", [(DESK, "    (r.deletes_not_run > 0).then(|| {", "    (r.deletes_not_run > u64::MAX - 1).then(|| {")], ["server", "server_unit"]),
    ("point 7", "`check_live` never says that the store moved", [(STORE, "    pub fn check_live(&self) -> Result<()> {\n        self.still_live()", "    pub fn check_live(&self) -> Result<()> {\n        Ok(())")], ["core"]),
    ("point 8", "the upgrade takes the last place of the open tenants", [(TEN, "let places = self.max_open.saturating_sub(upgrading).max(1);", "let places = self.max_open.saturating_sub(upgrading);")], ["server"]),
    ("point 10", "a failed finalize always says that nothing of the old copy was removed", [(SRV, "if c.old_copy_bytes > 0 && c.can_undo =>", "if c.old_copy_bytes > 0 =>")], ["server"]),
    ("point 10", "an undo is offered after a finalize that removed a part of the old copy", [(UP, "can_undo: whole_old_copy(root, &live).is_some(),", "can_undo: live != root,")], ["server", "core"]),
    ("point 11", "a step that changes queries runs with a sink that lacks a part of the log", [(UP, "    if queries_change && lacks {", "    if queries_change && lacks && tail.last_seq == 0 {")], ["core"]),
    ("rebuild", "the threads of the walk hold more memory than the limit", [(ORD, "gate.take(bytes, |s| s.held + bytes <= limit || s.held == 0);", "gate.take(bytes, |_| true);")], ["core_unit"]),
    ("rebuild", "the walk loses the parts with an odd number of rows", [(UP, "                    let made = part(entries);\n                    let bad = made.is_err();\n                    out.put(made);", "                    let odd = entries.len() % 2 == 1;\n                    let made = part(entries);\n                    let bad = made.is_err();\n                    if !odd {\n                        out.put(made);\n                    }")], ["core"]),
    ("rebuild", "the check of the files reads each file whole", [(UP, "const CHECK_PIECE: usize = 1 << 20;", "const CHECK_PIECE: usize = 1 << 40;")], ["core"]),
    ("gate S", "an empty folder takes an older store with no --upgrade auto", [(S3W, "number != this && opts.upgrade == magpiedb::Upgrade::Never {", "number != this && opts.upgrade == magpiedb::Upgrade::Never && number == 0 {")], ["s3"]),
    ("gate S", "the probe (a write in the bucket) comes before the refusals", [(S3W, "    let mut older = match magpiedb::internals::door(dir, true) {", "    if !bucket.refuses_a_second_create(&id)? { return Err(\"no\".into()); }\n    let mut older = match magpiedb::internals::door(dir, true) {")], ["s3"]),
    ("gate S", "the store in the bucket is claimed before the folder is upgraded", [(S3W, "        if let Some(error) = older.take().filter(|_| has_store) {", "        if let Some(error) = older.take().filter(|_| has_store && m.n == 0) {")], ["s3"]),
    ("gate S", "a reader takes a manifest of the older format", [(S3L, "        if n != magpiedb::internals::SCHEMA_VERSION {", "        if n > magpiedb::internals::SCHEMA_VERSION {")], ["s3"]),
    ("gate S", "a download of an older store gets the number of this build", [(S3W, "                restore_done_locked(dir, number)?;\n                return Err(", "                restore_done_locked(dir, this)?;\n                return Err(")], ["s3"]),
    ("gate S", "the writer that comes back after the upgrade of its download does not look who wrote meanwhile", [(S3W, "            if *writer != m.writer_id || local_seq(dir)? < m.wal_seq {", "            if *writer != m.writer_id && writer.is_empty() {")], ["s3"]),
    ("gate S", "the note of the download is not written (a stop in the upgrade leaves a folder that nobody knows)", [(S3W, "                write_note(dir, &Note { url: url.clone(), ids: vec![], manifest: Some(m.n), download_of: Some(m.writer_id.clone()) }, true)?;\n", "")], ["s3"]),
    ("gate S", "a long upload does not renew the lease", [(S3W, "                Err(_) => self.renew()?,", "                Err(_) => {}")], ["s3_lease"]),
    ("gate S", "the manifest of the new files goes up before the files", [(S3W, '        if !plant("manifest-first") {', '        if !plant("manifest-first") && false {')], ["s3"]),
    ("gate S", "the two parts of a manifest may have two formats", [(S3L, "        if spans != traces {", "        if spans != traces && false {")], ["s3_unit"]),
    ("gate S", "the log does not say when the new files are in the bucket", [(MAIN, "    if let Some(from) = older {", "    if let Some(from) = older.filter(|_| false) {")], ["s3"]),
    ("gate S", "the server upgrades the store in its folder with no flag", [(MAIN, "                Err(NotOpen::Older(e)) if a.upgrade == magpiedb::Upgrade::Never || upgraded =>", "                Err(NotOpen::Older(e)) if upgraded =>")], ["s3", "server"]),
    ("gate M", "the build store asks for the room of accepted writes (3 times the text that waits for its commit)", [(STORE, "            Some(f) if f.build => f.space.room(0, 0),\n", "")], ["core"]),
]


def run(names, keep=None):
    """-> {run name: the failed tests, or None when it passed}, or None and the text when it does not compile."""
    res = {}
    for name in names:
        cmd, more = RUNS[name]
        try:
            r = subprocess.run(cmd, env=dict(os.environ, **more), capture_output=True, text=True, timeout=900)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 15 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        # cargo's own tests say "test x ... FAILED"; the runner of tests/s3.rs too, with the reason behind it.
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if keep and r.returncode != 0:
            open(f"{OUT}.{keep}.{name}.txt", "w").write(text)
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


for n, (_, bug, edits, names) in enumerate(BUGS, 1):
    for file, code, _ in edits:
        assert open(file).read().count(code) == 1, f"bug {n}: the code is in {file} {open(file).read().count(code)} times:\n{code}"
    assert all(name in RUNS for name in names), f"bug {n}: {names}"
if os.environ.get("CHECK"):
    sys.exit(print(f"{len(BUGS)} bugs: the code of each is in its file once"))
assert os.path.isfile(os.environ.get("MINIO_BIN", "")), "MINIO_BIN must be the MinIO binary: the runs with S3 would be skipped"
subprocess.run(["cargo", "build", "--release", "-p", "magpie-server"], check=True, capture_output=True)
subprocess.run(["cp", "target/release/magpie-server", OLD], check=True)
only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
used = [name for name in RUNS if any(name in names for i, (*_, names) in enumerate(BUGS, 1) if not only or i in only)]
base, err = run(used, "before")
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
print("the unchanged code: pass", flush=True)
rows = [{"what": "Bugs planted one at a time in the code of the end of ANU-118 (the 12 points of the last review, the parallel rebuild, gate S) by results/anu118-finish/plant.py: it replaces `code` with `planted` in `file`, runs the runs of the bug, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(RUNS[n][0])})" for n in used) + ". The unchanged code passed all of them before the first bug and after the last."}]
for n, (part, bug, edits, names) in enumerate(BUGS, 1):
    if only and n not in only:
        continue
    before = {file: open(file).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        after[file] = after[file].replace(code, planted)
    try:
        for file, src in after.items():
            open(file, "w").write(src)
        res, err = run(names)
    finally:
        for file, src in before.items():
            open(file, "w").write(src)
    if res is None:
        print(f"bug {n} does not compile:\n{err}", flush=True)
        continue
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": f"ANU-118 {part}", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by, "runs_that_passed": [k for k, f in res.items() if not f]})
    print(n, part, "|", bug, "|", "caught by " + json.dumps(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(OUT, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(used, "after")
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
