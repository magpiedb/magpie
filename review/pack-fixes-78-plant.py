#!/usr/bin/env python3
"""The planted bugs of the repairs of the reviews of gates 7 and 8 (review/pack-fixes-78.md).

    python3 review/pack-fixes-78-plant.py <scratch folder> [the number of a bug ..]

One bug at a time in a worktree of HEAD, with a target folder of its own. Bugs 1 to 15 break one repair each. Bugs
16 to 24 are bugs of the two reviewers that no test of the gates caught, at their places in the code of today.
It writes review/pack-fixes-78-planted.json.
"""
import json, os, re, subprocess, sys
A = "crates/core/src/packs/ask.rs"
P = "crates/core/src/packs.rs"
ST = "crates/core/src/store.rs"
AG = "crates/core/src/store/pack_again.rs"
D = "crates/core/src/store/delete.rs"
BUGS = [
    # --- the repairs ---
    ("A: the kept packs of a segment are taken for any delete number", A, ".get(&seg).filter(|k| k.0 == deletes).map(|k| k.1.clone())", ".get(&seg).map(|k| k.1.clone())"),
    ("A: one table of kept segments for all stores of the process", P, "(Arc::default(), KeptSegments::new())", "(Arc::default(), { static T: OnceLock<Arc<KeptSegments>> = OnceLock::new(); T.get_or_init(KeptSegments::new).clone() })"),
    ("A: a segment that a merge took away stays in the table", A, "            map.retain(|seg, _| live.contains(seg));", "            let _ = live;"),
    ("B: the answer of a call in the lane keeps its bytes of the floor", A, "        if found._lease.of_floor() {\n            found = found.into_docs(call)?;", "        if false {\n            found = found.into_docs(call)?;"),
    ("B: an answer that was turned into document sets has no document", A, "            return Ok(docs.get(&seg.segment_id()).cloned());", "            return Ok(None);"),
    ("C4: a condition does not say what it needs after its first round", A, "        turn.tell(need);\n        let need = before.saturating_add(need);", "        let need = before.saturating_add(need);"),
    ("C4: the need of the earlier conditions is not added", A, "        let need = before.saturating_add(need);", "        let _ = before;"),
    ("C5: nobody tells the thread that asks to stop", A, "        self.stop.store(true, Relaxed);\n        let mut slot", "        let mut slot"),
    ("C5: the last holder does not wait for the thread that asks", A, "        while matches!(*slot, Slot::Running) {\n            slot = self.slot.1.wait(slot).unwrap_or_else(|e| e.into_inner());\n        }\n        let answer", "        let answer"),
    ("C6: a read-only open has the start value of the work limit", ST, "Some((root, path, folders)), pack_scan_of(&opts));", "Some((root, path, folders)), PACK_SCAN_BYTES);"),
    ("D2: a purge does not sweep the folder of the packs", AG, "        let swept = match turn && self.fields.pk.is_some() {", "        let swept = match false {"),
    ("D3: a round stops at the first pack that fails", AG, "            Err(e) => failed.push((old.id, e)),", "            Err(e) => {\n                unnamed(&changes, &|_| false);\n                return Err(e);\n            }"),
    ("D3: a round that committed the other packs forgets the pack that failed", AG, "    if let Some(e) = failure(failed) {\n        return Err(e);\n    }\n    if let Some(why) = not_removed {", "    drop(failed);\n    if let Some(why) = not_removed {"),
    ("D3: the thread does not wait after a round that failed", AG, "    WAIT.set((failures, Some(std::time::Instant::now() + wait)));", "    let _ = wait;\n    WAIT.set((failures, None));"),
    ("D4: the packs of a purge count as packs of a round of the rule", AG, "        if which == Which::Rule {\n            st.packs_again_rule", "        {\n            st.packs_again_rule"),
    # --- bugs of the reviewers that no test caught ---
    ("review 7, bug 3: of several errors the one of the last pack is given", A, "is_none_or(|(at, _)| i < at)", "is_none_or(|(at, _)| i > at)"),
    ("review 7, bug 6: a panic of the thread that asks gives no answer", A, "                let r = self.1.take().unwrap_or_else(|| Err(TantivyError::InternalError(\"the search of the packs stopped (a panic)\".into())));", "                let Some(r) = self.1.take() else { return };"),
    ("review 7, bug 7: the work limit stays lifted after a replay", D, "                self.view.pack_scan = scan;", "                let _ = scan;"),
    ("review 7, bug 8: the times of a pack are those of its last run in a segment", A, "q.last.max(p.last), q.min.min(p.min), q.max.max(p.max), q.top.max(p.top))", "q.last.max(p.last), p.min, p.max, q.top.max(p.top))"),
    ("review 7, bug 9: the rows of a pack are those of its last segment", A, "        place.ranges.push((ord, p.first, p.last));", "        place.ranges = vec![(ord, p.first, p.last)];"),
    ("review 7, bug 10: a page of more than 8,192 rows keeps the best 8,192", A, "        let want = if limit > TOP_MOST { Want::All } else { Want::Top { newest, limit, after } };", "        let want = Want::Top { newest, limit: limit.min(TOP_MOST), after };"),
    ("review 7, bug 12: the working sets of a question are not reserved", A, "room(one * (1 + call.question.working_sets() + SETS) + page + SMALL)?", "room(one * (1 + SETS) + page + SMALL)?"),
    ("review 8, R9: the thread never makes a pack again", AG, "    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {\n        let _turn = ctx.turn();\n        round(ctx, Which::Rule, shape)\n    }));", "    let _ = shape;\n    let ran: std::thread::Result<Result<AgainReport>> = Ok(Ok(AgainReport::default()));"),
    ("review 8, R12: a drop lets a pack go whose live row starts at the cutoff", AG, "is_none_or(|t| t >= cutoff)", "is_none_or(|t| t > cutoff)"),
]
# (test file, filter words): the tests of the reviews, of the repairs, and the test of gate 7 that got a new part.
TESTS = [("pack_fixes78", []), ("pack_review_gate7", ["finding_"]), ("pack_gate8_review", ["--skip", "random_schedules"]), ("pack_lists", ["a_delete_by_a_filter"])]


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
               CARGO_PROFILE_RELEASE_OPT_LEVEL="1", CARGO_PROFILE_RELEASE_LTO="off", CARGO_PROFILE_RELEASE_CODEGEN_UNITS="64")

    def run(what):
        try:
            r = subprocess.run(["cargo", "test", "--release", "--no-fail-fast", "-p", "magpiedb", "--features", "test-next-format", *what],
                               cwd=wt, env=env, capture_output=True, text=True, timeout=900)
        except subprocess.TimeoutExpired:
            return ["(no end: stopped after 15 minutes)"], 1
        out = r.stdout + r.stderr
        if "could not compile" in out:
            sys.exit("a build failed:\n" + "\n".join(l for l in out.splitlines() if l.startswith("error"))[:3000])
        return re.findall(r"^    ([\w:]+)$", out, re.M), r.returncode

    def tests():
        fails = []
        for name, words in TESTS:
            got, rc = run(["--test", name, "--", "--test-threads=1", *words])
            fails += got if got or not rc else [f"({name}: the process of the tests ended)"]
        got, rc = run(["--lib", "packs::", "--", "--test-threads=4"])
        fails += got if got or not rc else ["(lib: the process of the tests ended)"]
        return sorted(set(fails))

    base = tests()
    print("unchanged", base, flush=True)
    if base:
        sys.exit("the unchanged copy does not pass")
    rows = []
    for n, (name, path, old, new) in enumerate(BUGS, 1):
        if len(sys.argv) > 2 and str(n) not in sys.argv[2:]:
            continue
        full = os.path.join(wt, path)
        src = open(full).read()
        if src.count(old) != 1:
            sys.exit(f"bug {n} ({name}): its place is there {src.count(old)} times in {path}")
        open(full, "w").write(src.replace(old, new))
        try:
            fails = tests()
        finally:
            open(full, "w").write(src)
        rows.append({"bug": n, "name": name, "file": path, "tests_that_fail": fails})
        print(json.dumps(rows[-1]), flush=True)
    out = os.path.join(here, "review", "pack-fixes-78-planted.json")
    if len(sys.argv) > 2 and os.path.exists(out):
        rows += [r for r in json.load(open(out))["bugs"] if r["bug"] not in {x["bug"] for x in rows}]
    rows.sort(key=lambda r: r["bug"])
    json.dump({"commit": head, "tests": [t[0] for t in TESTS] + ["--lib packs::"], "caught": sum(bool(r["tests_that_fail"]) for r in rows), "of": len(rows), "bugs": rows}, open(out, "w"), indent=1)


main()
