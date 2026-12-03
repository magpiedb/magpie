#!/usr/bin/env python3
"""Gates D and F of docs/DESIGN-UPGRADE.md (the door, the rule of the write log, the S3 restore, the fixtures; D250 to
D255, F76). Plants one bug at a time, runs the tests that must catch it, puts the files back. A bug is one or more
edits: each replaces `code` with `planted` in `file`. The unchanged code must pass first, and again at the end.
The bugs: the list of gates D and F in the design, as the code was built.
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,14 for some of the bugs; MINIO_BIN=<minio> for the S3 runs)
Run it in a checkout of its own, with a target folder of its own: nothing else may build there while it runs."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", S3_TESTS="require")
S3 = lambda name: ["cargo", "test", "--release", "-p", "magpie-server", "--test", "s3", "--", name]
RUNS = {
    "compat": ["cargo", "test", "--release", "-p", "magpiedb", "--test", "compat"],
    "fixtures": ["cargo", "test", "--release", "-p", "magpiedb", "--test", "fixtures"],
    "server": ["cargo", "test", "--release", "-p", "magpie-server", "--test", "compat"],
    "s3-prepare": S3("prepare_changes_nothing_for_a_store_it_refuses"),
    "s3-restore": S3("restore_refuses_before_the_first_byte"),
    "s3-reader": S3("a_reader_keeps_its_manifest_and_says_why"),
    "s3-order": S3("a_restore_keeps_its_mark_until_the_store_is_whole"),
}
STORE, DOOR, WAL, WRITER, READER = "crates/core/src/store.rs", "crates/core/src/door.rs", "crates/core/src/wal.rs", "crates/s3/src/writer.rs", "crates/s3/src/reader.rs"
FIX = "crates/core/tests/fixtures.rs"
CORE = ["compat", "fixtures", "server"]
BUGS = [
    ("the spool is emptied before the door (the order of `main`)", CORE, [
        (STORE, "        let look = crate::door::look(&path, false)?;", "        crate::wal::empty_spool(&path)?;\n        let look = crate::door::look(&path, false)?;")]),
    ("only the span payload is asked by the door", CORE, [
        (DOOR, 'vec![path.join("meta.json"), path.join(crate::store::TRACES_DIR).join("meta.json")]', 'vec![path.join("meta.json")]')]),
    ("the record is not asked", CORE, [
        (DOOR, "            check_record(&b, &path.join(RECORD).display().to_string())?;\n            true", "            let _ = b;\n            true")]),
    ("an unknown field of the record is let through", CORE, [
        (DOOR, "#[serde(deny_unknown_fields)]\nstruct Record {", "struct Record {")]),
    ("a store is made in a folder with files and no record", CORE, [
        (DOOR, "    name.starts_with('.') || name == \"s3-writer.lock\" || name == \"s3-writer.json\"", "    let _ = name;\n    true")]),
    ("the record is written after the indexes", CORE, [
        (STORE, "        if let crate::door::Look::Empty = look {\n            crate::door::write_record(&path)?;\n        }", "        let _ = &look;"),
        (STORE, "        let fresh = span_seq.is_none();", "        if let crate::door::Look::Empty = look {\n            crate::door::write_record(&path)?;\n        }\n        let fresh = span_seq.is_none();")]),
    ("a name of 20 digits with another ending in wal/ is passed over (the code of `main`)", CORE, [
        (WAL, "&& &b[21..] != b\"log\" {", "&& &b[21..] != b\"log\" && false {")]),
    ("a .DS_Store (any name that is not a log file of form 1) in wal/ stops the open", CORE, [
        (WAL, "if b.len() > 20 && b[..20].iter().all(u8::is_ascii_digit) && b[20] == b'.' && &b[21..] != b\"log\" {", "if !(b.len() == 24 && b[..20].iter().all(u8::is_ascii_digit) && &b[20..] == b\".log\") {")]),
    ("open_on does not read the record", CORE, [
        (STORE, "        if spans.exists(record).unwrap_or(false) {", "        if false && spans.exists(record).unwrap_or(false) {")]),
    ("prepare does not ask the local door (it writes the note and a claim first, as on `main`)", ["s3-prepare"], [
        (WRITER, "    magpiedb::internals::door(dir, true)?;\n    let mut probed = false;", "    let mut probed = false;")]),
    ("prepare asks the door only in its first round", ["s3-prepare"], [
        (WRITER, "        if let Some((m, _)) = &newest {\n            m.check(url)?;\n        }", "        if let (Some((m, _)), false) = (&newest, probed) {\n            m.check(url)?;\n        }")]),
    ("restore asks no door on its manifest", ["s3-restore"], [
        (WRITER, "    m.check(&bucket.url)?;\n    let _store = magpiedb::internals::writer_lock(dir)", "    let _store = magpiedb::internals::writer_lock(dir)")]),
    ("Reader::update shows a manifest before the door", ["s3-reader"], [
        (READER, "        if let Err(e) = m.check(&self.bucket.url) {", "        if let Err(e) = Ok::<(), Box<dyn std::error::Error + Send + Sync>>(()) {")]),
    ("Reader::open makes its cache dir before the door", ["s3-reader"], [
        (READER, "        m.check(&bucket.url)?;\n        std::fs::create_dir_all(cache_dir)?;", "        std::fs::create_dir_all(cache_dir)?;\n        m.check(&bucket.url)?;")]),
    ("the mark of a restore is removed before the record is there", ["s3-order"], [
        (WRITER, "    magpiedb::internals::write_record(dir)?;\n    crate::testing::step(\"write record\");\n    std::fs::remove_file(dir.join(RESTORING))?;\n    crate::testing::step(\"remove mark\");",
         "    std::fs::remove_file(dir.join(RESTORING))?;\n    crate::testing::step(\"remove mark\");\n    magpiedb::internals::write_record(dir)?;\n    crate::testing::step(\"write record\");")]),
    ("traces/ is not flushed in a restore", ["s3-order"], [
        (WRITER, "    flush_folder(&dir.join(\"traces\"))?;\n    crate::testing::step(\"flush traces/\");\n", "")]),
    ("the mark is not flushed before the first download (the order of `main`)", ["s3-order"], [
        (WRITER, "    crate::testing::step(\"flush mark\");\n    flush_folder(dir)?;\n    crate::testing::step(\"flush folder\");\n    std::fs::create_dir_all(dir.join(\"traces\"))?;", "    std::fs::create_dir_all(dir.join(\"traces\"))?;")]),
    ("the maker leaves out the copies with different content", ["fixtures"], [
        (FIX, '    st.write(vec![span("t-copies", "root", None, T0 + 3 * HOUR, &long("copy B, one start", 210))])?;\n', "")]),
    ("expected-traces.jsonl is made with preview_chars 200 only", ["fixtures"], [
        (FIX, "    for preview in [200, 201] {", "    for preview in [200] {")]),
]


def run(names):
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name in names:
        cmd = RUNS[name]
        try:
            r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True, timeout=1800)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 30 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
ALL = list(RUNS)
base, err = run(ALL)
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": "Bugs planted one at a time in the code of gates D and F of docs/DESIGN-UPGRADE.md (the door, D250 to D255, F76), by results/gate-d/plant.py: it replaces `code` with `planted` in `file`, runs the tests named in `runs`, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(c)})" for n, c in RUNS.items()) + ". The unchanged code passed all of them before the first bug and after the last."}]
for n, (bug, runs, edits) in enumerate(BUGS, 1):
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
        res, err = run(runs)
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "gates D and F", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs, "caught": bool(caught_by), "caught_by": caught_by})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(ALL)
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
