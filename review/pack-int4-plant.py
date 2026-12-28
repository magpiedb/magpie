#!/usr/bin/env python3
"""The planted bugs of the fourth integration of the packs (review/pack-int4.md): the joints of the purge of main, gate 7,
gate 8, gate 9a and gate 9b.

    python3 review/pack-int4-plant.py <scratch folder> [the number of a bug ..]

One bug at a time in a worktree of HEAD, with a target folder of its own: a quick build, for counts and answers and never
for a time. It writes review/pack-int4-planted.json. Each bug runs the tests of its joint: crates/core (`pack_int4`,
`purge_leaves`, and `pack_copies` where the row says so) or crates/s3 (`packs_tests`, a bucket in memory).
"""
import json, os, re, subprocess, sys
D = "crates/core/src/store/delete.rs"
P = "crates/core/src/packs.rs"
A = "crates/core/src/store/pack_again.rs"
U = "crates/core/src/store/upgrade.rs"
B = "crates/core/src/backup.rs"
C = "crates/core/src/store.rs"
W = "crates/s3/src/writer.rs"
Y = "crates/s3/src/sync.rs"
R = "crates/s3/src/reader.rs"
CORE = ["core", "--test", "pack_int4", "--test", "purge_leaves"]
COPIES = CORE + ["--test", "pack_copies"]
S3 = ["s3", "--lib", "--", "packs_tests"]
# (the bug, the file, the code, the bug's code, the tests)
BUGS = [
    ("the end of a purge does not wait for a merge that lost, so the packs are made again next to it", D,
     "        if self.lost_merges()? {\n            return Ok(None);\n        }", "        let _ = self.lost_merges()?;", CORE),
    ("the end of a purge with packs forgets the packs when it had to wait for a merge", D,
     "        self.purge_packs(&mut report)?;", "        if wait < Duration::from_millis(4) {\n            self.purge_packs(&mut report)?;\n        }", CORE),
    ("a purge gives the turn of the pack work back before its merges: a job runs next to it", D,
     "        let _packs = self.front.as_ref().and_then(|f| f.pack.alone(\"a purge of deleted spans\"));", "        drop(self.front.as_ref().and_then(|f| f.pack.alone(\"a purge of deleted spans\")));", CORE),
    ("the old file of a pack stays in the folder after a purge", A,
     "        let not_removed = self.remove_packs(&gone).err().map(|e| e.to_string());", "        let not_removed: Option<String> = None;", CORE),
    ("an upgrade reads the rows of its packs through the account of the searches", U,
     "packs::Set::apart(&IndexDir::open(live).map_err(tantivy::TantivyError::from)?, &named)?", "packs::Set::open(&IndexDir::open(live).map_err(tantivy::TantivyError::from)?, &named, &packs::Set::none())?", CORE),
    ("the readers of an upgrade are not kept: a pack is opened for each row", P,
     "        kept.push((open.named.id, pack.clone()));\n", "", CORE),
    ("a reader that an upgrade keeps is given for the pack that was read before", P,
     "kept.iter().position(|(id, _)| *id == open.named.id)", "kept.iter().position(|(id, _)| *id <= open.named.id)", CORE),
    ("a backup passes over a pack that was made again before its open", B,
     "            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Err(rel)),", "            Err(e) if e.kind() == io::ErrorKind::NotFound && rel.starts_with(crate::packs::DIR) => continue,\n            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Err(rel)),", COPIES),
    ("an upgrade of a store with no live span expects the id of the next pack to be 0", U,
     "    let (want, next): (&[Named], u64) = (&source.carried, source.next_pack);", "    let (want, next): (&[Named], u64) = if sums.spans == 0 { (&[], 0) } else { (&source.carried, source.next_pack) };", CORE),
    ("the uploader leaves the packs out of a manifest", W,
     "    Ok(cp.files()?.into_iter().map(", "    Ok(cp.files()?.into_iter().filter(|f| !f.starts_with(\"packs\")).map(", S3),
    ("a folder that follows the bucket deletes the packs of its old state before the switch", Y,
     "names(&CommitPoint { wal_seq: 0, spans_meta, traces_meta }).map(|n| n.into_iter().collect())", "names(&CommitPoint { wal_seq: 0, spans_meta, traces_meta }).map(|n| n.into_iter().filter(|n| !n.starts_with(\"packs/\")).collect())", S3),
    ("the cache of a reader names the blocks of a pack by its id alone, so generation 1 reads those of generation 0", R,
     "        let cached = at.key.strip_prefix(\"seg/\").unwrap_or(&at.key).replace('/', \"_\");", "        let cached = at.key.strip_prefix(\"seg/\").unwrap_or(&at.key).replace('/', \"_\");\n        let cached = if name.starts_with(\"packs/\") { name.split('-').next().unwrap_or(\"\").replace('/', \"_\") } else { cached };", S3),
    ("the commit hook does not open a pack of generation 1, so its commit never goes up", W,
     "            let opened = new.into_iter().filter_map(|n| Some((File::open(dir.join(&n)).ok()?, n))).map(|(f, n)| (n, f)).collect();", "            let opened = new.into_iter().filter(|n| !n.contains(\"-1-\")).filter_map(|n| Some((File::open(dir.join(&n)).ok()?, n))).map(|(f, n)| (n, f)).collect();", S3),
]


def main():
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    scratch = os.path.abspath(sys.argv[1])
    wt = os.path.join(scratch, "wt")
    git = lambda *a: subprocess.run(["git", *a], check=True, capture_output=True, text=True).stdout.strip()
    head = git("-C", here, "rev-parse", "HEAD")
    if os.path.isdir(wt):
        git("-C", wt, "checkout", "-q", "-f", "--detach", head)
    else:
        git("-C", here, "worktree", "add", "--detach", wt, head)
    # A quick build: counts and answers, no times. The optimizer changes neither.
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(scratch, "target"), CARGO_INCREMENTAL="1",
               CARGO_PROFILE_RELEASE_OPT_LEVEL="1", CARGO_PROFILE_RELEASE_LTO="off", CARGO_PROFILE_RELEASE_CODEGEN_UNITS="64",
               PACK_TESTS="require", PACK_INT4_STEPS="60")

    def tests(which):
        crate, rest = which[0], which[1:]
        if crate == "core":
            what = ["-p", "magpiedb", "--features", "test-next-format", *rest, "--", "--test-threads=2"]
        else:
            what = ["-p", "magpie-s3", "--features", "magpiedb/test-next-format", *rest, "--test-threads=2"]
        r = subprocess.run(["cargo", "test", "--release", "--no-fail-fast", *what], cwd=wt, env=env, capture_output=True, text=True, timeout=900)
        out = r.stdout + r.stderr
        if "could not compile" in out:
            sys.exit("a build failed:\n" + "\n".join(l for l in out.splitlines() if l.startswith("error"))[:3000])
        return sorted(set(re.findall(r"^    ([\w:]+)$", out, re.M))) or (["(the process of the tests ended)"] if r.returncode else [])

    if len(sys.argv) == 2:
        for which in (COPIES, S3):
            base = tests(which)
            print("unchanged", which, base, flush=True)
            if base:
                sys.exit("the unchanged copy does not pass")
    rows = []
    for n, (name, path, old, new, which) in enumerate(BUGS, 1):
        if len(sys.argv) > 2 and str(n) not in sys.argv[2:]:
            continue
        full = os.path.join(wt, path)
        src = open(full).read()
        if src.count(old) != 1:
            sys.exit(f"bug {n} ({name}): its place is there {src.count(old)} times in {path}")
        now = src.replace(old, new)
        open(full, "w").write(now)
        try:
            fails = tests(which)
        except subprocess.TimeoutExpired:
            fails = ["(no end: the tests were stopped after 15 minutes)"]
        finally:
            open(full, "w").write(src)
        rows.append({"bug": n, "name": name, "file": path, "tests_that_fail": fails})
        print(json.dumps(rows[-1]), flush=True)
    out = os.path.join(here, "review", "pack-int4-planted.json")
    if len(sys.argv) > 2 and os.path.exists(out):
        rows += [r for r in json.load(open(out))["bugs"] if r["bug"] not in {x["bug"] for x in rows}]
    rows.sort(key=lambda r: r["bug"])
    json.dump({"commit": head, "caught": sum(bool(r["tests_that_fail"]) for r in rows), "of": len(rows), "bugs": rows}, open(out, "w"), indent=1)


main()
