#!/usr/bin/env python3
"""Plants one bug at a time in the format step of the packs (gate 10, ANU-157) and says which tests fail.

Run it in a scratch copy of the repo with a target folder of its own, never in the work tree (docs/agents/lessons.md):

    git worktree add /tmp/<you>/plant HEAD && cd /tmp/<you>/plant
    CARGO_TARGET_DIR=/tmp/<you>/target-plant python3 results/pack-format-step/plant.py out.json [numbers]

First the unchanged copy: that run must pass. A bug is caught by a test that fails, never by a failure of the build.
"""
import json, re, subprocess, sys

TESTS = ["upgrade_relink", "fixtures_more", "fixtures", "pack_dead_text", "pack_off"]
U, S, P, M, B, K, F = ("crates/core/src/store/upgrade.rs", "crates/core/src/span.rs", "crates/core/src/packs.rs", "crates/core/src/merge.rs",
                       "crates/core/src/store/publish.rs", "crates/core/src/upgrade.rs", "crates/core/src/pack/format.rs")
BUGS = [
    ("the relink keeps the schema of the source in the new meta.json", U, "        meta.schema = schema();\n", "", []),
    ("the relink leaves the number 14 in the payload", "crates/core/src/store.rs", "    info.schema_version = SCHEMA_VERSION;\n    Ok(serde_json::to_string(&info)", "    Ok(serde_json::to_string(&info)", []),
    ("the relink writes an empty list of managed files", U, "let mut managed = serde_json::to_vec(&files)", "let mut managed = serde_json::to_vec(&Vec::<std::path::PathBuf>::new())", []),
    ("the relink does not link the files of deletes", U, "        let files = live_files(&meta);\n        for (i, name) in files.iter().enumerate() {", "        let files: Vec<std::path::PathBuf> = live_files(&meta).into_iter().filter(|f| f.extension().is_none_or(|e| e != \"del\")).collect();\n        for (i, name) in files.iter().enumerate() {", []),
    ("the relink names one segment less", U, "        meta.schema = schema();\n", "        meta.schema = schema();\n        if meta.segments.len() > 1 { meta.segments.pop(); }\n", []),
    ("the check of a relink takes every file as right", U, "    let (ma, mb) = (fs::metadata(a)?, fs::metadata(b)?);\n    if ma.len() != mb.len() {\n        return Ok(false);\n    }", "    let (ma, mb) = (fs::metadata(a)?, fs::metadata(b)?);\n    if ma.len() == mb.len() {\n        return Ok(true);\n    }", []),
    ("the check of a relink does not compare the segments", U, "        if segments(&old) != segments(&now) || old.opstamp != now.opstamp {", "        if false {", []),
    ("the relink takes a schema that is not the start of ours", U, "        if theirs.len() > ours.len() || theirs[..] != ours[..theirs.len()] ||", "        if theirs.len() > ours.len() ||", []),
    ("the two pack columns are before the fields of pieces", S, "    let mut b = before_pieces();\n    for name in f::PIECE_COLUMNS {", "    let mut b = before_pieces();\n    for name in f::PACK_COLUMNS {\n        b.add_u64_field(name, FAST);\n    }\n    for name in f::PIECE_COLUMNS {", []),
    ("a pack column is read with the strict call of Tantivy", P, "    Ok(seg.fast_fields().column_opt::<u64>(name)?.unwrap_or_else(|| Column::build_empty_column(seg.max_doc())))", "    seg.fast_fields().u64(name)", []),
    ("the step from 14 is a rebuild", K, "Step { from: 14, kind: Kind::Relink,", "Step { from: 14, kind: Kind::Rebuild,", []),
    ("the room of a relink is the room of a rebuild", U, "        Kind::Relink => RELINK_ROOM,\n", "        Kind::Relink => source_bytes.saturating_mul(BUILD_ROOM),\n", []),
    ("a relink with no hard link asks for no room for its copies", U, "                        if free < need.saturating_add(left) {\n                            let mb = |b: u64| b.div_ceil(1 << 20);\n                            return Err(Error::Io(std::io::Error::new(\n                                std::io::ErrorKind::StorageFull,\n                                format!(\"DISK_FULL: the upgrade of {} must copy", "                        if false {\n                            let mb = |b: u64| b.div_ceil(1 << 20);\n                            return Err(Error::Io(std::io::Error::new(\n                                std::io::ErrorKind::StorageFull,\n                                format!(\"DISK_FULL: the upgrade of {} must copy", []),
    ("an open with Upgrade::Never upgrades an older store", "crates/core/src/door.rs", "    if is_source(n) {\n        return Error::NeedsUpgrade", "    if false && is_source(n) {\n        return Error::NeedsUpgrade", []),
    ("the list of schema numbers of a pack starts at 14", F, "{ &[15, 16] } else { &[15] }", "{ &[14, 15, 16] } else { &[14, 15] }", ["pack_read"]),
    ("after a swap no segment is written again", M, "            .filter(|s| s.num_docs() > 0 && self.seg(s, false).dead)", "            .filter(|s| s.num_docs() > 0 && self.seg(s, false).dead && false)", []),
    ("after a swap every touched segment with a dead document is written again", M, "            .filter(|s| s.num_docs() > 0 && self.seg(s, false).dead)", "            .filter(|s| s.num_docs() > 0 && s.num_deleted_docs() > 0)", []),
    ("the readers do not follow the rewrite after a swap", B, "                self.joining = true;\n                self.packer.swaps[4]", "                self.packer.swaps[4]", []),
    ("a store with the option off starts the pack thread", "crates/core/src/store.rs", "match opts.pack_after.filter(|_| apply_log && commit_as.is_none() && fields.pk.is_some())", "match opts.pack_after.or(Some(Duration::from_secs(1 << 40))).filter(|_| apply_log && commit_as.is_none() && fields.pk.is_some())", []),
]


def run(tests):
    args = ["cargo", "test", "--release", "-p", "magpiedb", "--no-fail-fast"] + [x for t in tests for x in ("--test", t)] + ["--", "--test-threads=4"]
    p = subprocess.run(args, capture_output=True, text=True)
    out = p.stdout + p.stderr
    if re.search(r"^error(\[E\d+\])?: ", out, re.M) and "test result" not in out:
        return None, out[-2000:]
    return sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M))), ""


def main():
    out, only = sys.argv[1], [int(n) for n in sys.argv[2:]]
    base, why = run(TESTS + ["pack_read"])
    assert base == [], f"the unchanged copy does not pass: {base} {why}"
    results = []
    for i, (what, path, old, new, more) in enumerate(BUGS, 1):
        if only and i not in only:
            continue
        text = open(path).read()
        assert text.count(old) == 1, f"bug {i}: its place is {text.count(old)} times in {path}"
        open(path, "w").write(text.replace(old, new))
        try:
            failed, why = run(TESTS + more)
        finally:
            open(path, "w").write(text)
        results.append({"bug": i, "what": what, "file": path, "caught": bool(failed), "tests": failed if failed is not None else [], "build": "failed" if failed is None else "ok"})
        print(i, what, "->", "DOES NOT BUILD" if failed is None else (failed or "NOT CAUGHT"), flush=True)
        json.dump(results, open(out, "w"), indent=1)
    print(f"{sum(r['caught'] for r in results)} of {len(results)} caught")


main()
