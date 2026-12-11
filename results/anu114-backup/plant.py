#!/usr/bin/env python3
"""Planted bugs for ANU-114 (a backup of a running store). Runs in the scratch worktree only.

Each plant changes the code by exact text (it must be found), runs the tests that must catch it, records PASS
(the tests failed: the bug was caught) or MISSED, and puts the files back. Log: plant.log next to this file.
"""
import os
import subprocess
import sys
import time

SCR = "/tmp/magpie-anu114-plant"
NOTES = os.path.dirname(os.path.abspath(__file__))
LOG = os.path.join(NOTES, "plant.log")
ENV = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_TARGET_DIR=SCR + "/target", CARGO_BUILD_JOBS="4")

CORE = ["cargo", "test", "--release", "-p", "magpiedb", "--test", "backup", "--", "--test-threads=4"]
SERVER = ["cargo", "test", "--release", "-p", "magpie-server", "--test", "backup", "--", "--test-threads=2"]

PLANTS = [
    ("P1 copy by path, not from the open files", [
        ("crates/core/src/backup.rs", "let copied = copy(&snap, to, &mut steps)?;", "let copied = copy(&snap, to, &mut steps, from)?;"),
        ("crates/core/src/backup.rs", "fn copy(snap: &Snapshot, to: &Path, steps: &mut Steps) -> Result<usize> {", "fn copy(snap: &Snapshot, to: &Path, steps: &mut Steps, from: &Path) -> Result<usize> {"),
        ("crates/core/src/backup.rs", "        copy_file(h, &to.join(&h.rel), &mut buf).map_err(|e| full(e, to))?;", "        let h = &Held { rel: h.rel.clone(), file: File::open(from.join(&h.rel)).map_err(|e| full(e, to))?, len: h.len };\n        copy_file(h, &to.join(&h.rel), &mut buf).map_err(|e| full(e, to))?;"),
    ], [CORE]),
    ("P2 the record first and no mark", [
        ("crates/core/src/backup.rs", "    fs::create_dir(to.join(TRACES_DIR)).map_err(|e| full(e, to))?;\n", "    fs::create_dir(to.join(TRACES_DIR)).map_err(|e| full(e, to))?;\n    crate::door::write_record(to)?;\n    fs::remove_file(to.join(UNFINISHED_BACKUP))?;\n"),
        ("crates/core/src/backup.rs", "    crate::door::write_record(to).map_err(|e| match e {\n        Error::Io(e) => full(e, to),\n        e => e,\n    })?;\n    steps.step(\"record\");\n    fs::remove_file(to.join(UNFINISHED_BACKUP))?;\n", "    steps.step(\"record\");\n"),
    ], [CORE, SERVER]),
    ("P3 the door does not look for the mark", [
        ("crates/core/src/door.rs", "    if names.iter().any(|n| n == crate::backup::UNFINISHED_BACKUP) {", "    if false && names.iter().any(|n| n == crate::backup::UNFINISHED_BACKUP) {"),
        ("crates/core/src/store.rs", "        if spans.exists(Path::new(crate::backup::UNFINISHED_BACKUP)).unwrap_or(false) {", "        if false && spans.exists(Path::new(crate::backup::UNFINISHED_BACKUP)).unwrap_or(false) {"),
    ], [CORE, SERVER]),
    ("P4 no clean-up after an error", [
        ("crates/core/src/backup.rs", "    let mut guard = Unfinished(Some(&target));\n    let copied", "    let mut guard = Unfinished(None);\n    let copied"),
    ], [CORE]),
    ("P5 Store::backup does not commit first", [
        ("crates/core/src/store.rs", "        if self.front.is_some() {\n            self.commit()?;\n        }\n        crate::backup::backup(path, to)", "        crate::backup::backup(path, to)"),
    ], [CORE]),
    ("P6 no .managed.json in the copy", [
        ("crates/core/src/backup.rs", "        write_new(&to.join(sub).join(\".managed.json\"), &list).map_err(|e| full(e, to))?;", "        let _ = &list;"),
    ], [CORE]),
    ("P7 two meta.json of two commits are taken", [
        ("crates/core/src/backup.rs", "            (Some(a), Some(b)) if a == b => {", "            (Some(a), Some(_)) => {"),
    ], [CORE]),
    ("P8 no look at the room before the copy", [
        ("crates/core/src/backup.rs", "    room(from, to, bytes)?;\n", ""),
    ], [CORE]),
    ("P9 a tenants backup with a failed tenant removes its mark", [
        ("crates/server/src/backup.rs", "    if !failed.is_empty() {\n        return Err((", "    if false {\n        return Err(("),
    ], [SERVER]),
    ("P10 a server starts on a tenants folder with the mark", [
        ("crates/server/src/tenants.rs", "        crate::backup::refuse_unfinished(&root)?;\n", ""),
    ], [SERVER]),
]


def log(msg):
    with open(LOG, "a") as f:
        f.write(time.strftime("%H:%M:%S ") + msg + "\n")


def run(cmd, tag):
    out = os.path.join(NOTES, f"plant-{tag}.txt")
    with open(out, "a") as f:
        f.write("$ " + " ".join(cmd) + "\n")
        f.flush()
        r = subprocess.run([os.path.expanduser("~/magpie-work-notes/slot.sh"), "nice", "-n", "15"] + cmd, cwd=SCR, env=ENV, stdout=f, stderr=subprocess.STDOUT)
    return r.returncode, out


def main():
    only = sys.argv[1:]
    log("start" + (f" (only {only})" if only else ""))
    # The tests pass with no plant (else a plant proves nothing).
    if not only:
        for i, cmd in enumerate([CORE, SERVER]):
            code, out = run(cmd, f"clean-{i}")
            log(f"clean run {' '.join(cmd[4:7])}: exit {code}")
            if code != 0:
                log(f"the clean tests fail: see {out}. all done (stopped)")
                return
    for name, edits, cmds in PLANTS:
        tag = name.split()[0]
        if only and tag not in only:
            continue
        saved = {}
        ok = True
        for path, old, new in edits:
            p = os.path.join(SCR, path)
            if path not in saved:
                saved[path] = open(p).read()
            text = open(p).read()
            if text.count(old) != 1:
                log(f"{name}: the text to change is found {text.count(old)} times in {path}: NOT RUN")
                ok = False
                break
            open(p, "w").write(text.replace(old, new))
        if ok:
            caught = []
            for i, cmd in enumerate(cmds):
                code, out = run(cmd, f"{tag}-{i}")
                fails = [l.strip() for l in open(out).read().splitlines() if l.strip().endswith("FAILED") and l.startswith("test ")]
                built = "error[E" not in open(out).read() and "could not compile" not in open(out).read()
                caught.append((code, built, fails))
                log(f"{name}: {' '.join(cmd[4:7])}: exit {code}, built {built}, failed tests: {fails}")
            verdict = "PASS (caught)" if any(code != 0 and built and fails for code, built, fails in caught) else "MISSED"
            log(f"{name}: {verdict}")
        for path, text in saved.items():
            open(os.path.join(SCR, path), "w").write(text)
    log("all done")


if __name__ == "__main__":
    main()
