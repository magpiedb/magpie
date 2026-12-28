#!/usr/bin/env python3
"""The planted bugs of the third integration of the packs (review/pack-int3.md).

    python3 review/pack-int3-plant.py <scratch folder> [the number of a bug ..]

One bug at a time in a worktree of HEAD, with a target folder of its own. Bugs 1 to 12 plant back what the integration
repaired, or break the joint of gates 7 and 8. Bugs 13 to 19 are the seven of the review of gate 6b that no test of
its builder caught, at their places in the code of today. It writes review/pack-int3-planted.json.
"""
import json, os, re, subprocess, sys
A = "crates/core/src/packs/ask.rs"
P = "crates/core/src/packs.rs"
S = "crates/core/src/pack/search.rs"
AG = "crates/core/src/store/pack_again.rs"
J = "crates/core/src/store/pack_job.rs"
D = "crates/core/src/store/delete.rs"
ST = "crates/core/src/steps.rs"
C = "crates/core/src/contracts.rs"
ERROR = "    if let Some(error) = error {\n        all.push(leaf(Leaf::Fact(Box::new(error)), leaves));\n    }\n"
TEXTS = "    for p in texts {\n        all.push(leaf(Leaf::Part(p), leaves));\n    }\n"
NOT = "    if let Some(c) = &f.not {\n        all.push(Cond::Not(Box::new(level(c, leaves)?)));\n    }\n"
TIME = "    if f.from.is_some() || f.to.is_some() {\n        all.push(leaf(Leaf::Time(f.from, f.to), leaves));\n    }\n"
FACTS = "    if let Some(facts) = facts {\n        all.push(leaf(Leaf::Fact(Box::new(facts)), leaves));\n    }\n"
WITHIN = "        let Some(first) = (first..=last).find(is) else { return Ok(None) };\n        Ok((first..=last).rev().find(is).map(|last| (first, last)))"
FIRST = "    if let Some(error) = &error {\n        all.push(leaf(Leaf::Fact(Box::new(error.clone())), leaves));\n    }\n"
BUGS = [
    ("a pack is made again through the account of the searches", AG, "open.apart(&set.counts)?", "open.pack(&set.counts)?"),
    ("the status opens every pack", J, "set.get(n.id)?.footer_facts()?.0;", "set.get(n.id)?.pack(&set.counts)?.rows() as u64;"),
    ("the reader of an old file is never given back", P, "                slot.held = Some(held.clone());", "                slot.held = Some(held.clone());\n                std::mem::forget(held.clone());"),
    ("every row of a pack counts as live, also a dead and an emptied one", A, "        dead.minus(&live);\n        Ok(dead)", "        dead = Bits::new(self.pack.rows());\n        Ok(dead)"),
    ("the error text is asked before the texts of its level", S, TEXTS + ERROR, ERROR + TEXTS),
    ("the error text is asked first of its level", S, TIME + FACTS, FIRST + TIME + FACTS),
    ("`not` is asked before the texts of its level", S, TEXTS + ERROR + NOT, NOT + TEXTS + ERROR),
    ("the facts are asked before the time range", S, TIME + FACTS, FACTS + TIME),
    ("a condition on facts is asked of a segment with no document inside", A, WITHIN, "        let _ = is;\n        Ok(Some((first, last)))"),
    ("a condition on facts leaves out the last document that is inside", A, "find(is).map(|last| (first, last)))", "find(is).map(|last| (first, last.max(first + 1) - 1)))"),
    ("a step asks the packs again at its check", ST, "        if at.has_packs() {\n            if let [Plan::Spans(q)]", "        if false {\n            if let [Plan::Spans(q)]"),
    ("the check of every step takes the query of the first", ST, "p.built[i].lock().unwrap_or_else(|e| e.into_inner()).take()", "p.built[0].lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|q| q.box_clone())"),
    ("6b-3: a seek of the live part can stop on a packed document", P, "        self.inner.seek(target);\n        self.settle()", "        self.inner.seek(target)"),
    ("6b-5: of several packs that fail, the error is the one of the last", A, "is_none_or(|(at, _)| i < at)", "is_none_or(|(at, _)| i > at)"),
    ("6b-6: a refusal inside a condition on facts comes back as a damaged pack", A, "        if let Some(e) = call.failed.lock().unwrap_or_else(|e| e.into_inner()).take() {", "        if let Some(e) = call.failed.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|_| false) {"),
    ("6b-7: two live documents that name one row are no error of a search", A, "                if live.has(row) {", "                if false {"),
    ("6b-8: no limit on the threads that a search asks for", A, "        .clamp(1, MAX_THREADS);", "        .clamp(1, 4096);"),
    ("6b-9: the first door of a delete by a filter asks no pack", D, "                self.joined(&At::new(&spans, &packs), &spans, &ts, tf)?;", "                let _ = &packs;\n                self.joined(&At::alone(&spans), &spans, &ts, tf)?;"),
    ("6b-11: the cost of a contract is of the live spans only", C, "map(|(f, _)| self.build(at, f))", "map(|(f, _)| self.build(&At::alone(spans), f))"),
]
TESTS = ["pack_lists_again", "pack_store_search_review", "pack_rule"]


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
               PACK_REVIEW_SEEDS="0..4")

    def run(what):
        r = subprocess.run(["cargo", "test", "--release", "--no-fail-fast", "-p", "magpiedb", "--features", "test-next-format", *what],
                           cwd=wt, env=env, capture_output=True, text=True, timeout=1500)
        out = r.stdout + r.stderr
        if "could not compile" in out:
            sys.exit("a build failed:\n" + "\n".join(l for l in out.splitlines() if l.startswith("error"))[:3000])
        return re.findall(r"^    ([\w:]+)$", out, re.M), r.returncode

    def tests():
        a, ra = run([x for t in TESTS for x in ("--test", t)] + ["--", "--test-threads=4"])
        b, rb = run(["--lib", "packs::", "--", "--test-threads=4"])
        fails = sorted(set(a + b))
        if (ra or rb) and not fails:
            fails = ["(the process of the tests ended)"]
        return fails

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
        now = src.replace(old, new)
        if n == 6:  # the error text moves to the front: its old place goes
            now = now.replace(TEXTS + ERROR, TEXTS)
        open(full, "w").write(now)
        try:
            fails = tests()
        except subprocess.TimeoutExpired:
            fails = ["(no end: the tests were stopped after 25 minutes)"]
        finally:
            open(full, "w").write(src)
        rows.append({"bug": n, "name": name, "file": path, "tests_that_fail": fails})
        print(json.dumps(rows[-1]), flush=True)
    out = os.path.join(here, "review", "pack-int3-planted.json")
    if len(sys.argv) > 2 and os.path.exists(out):
        rows += [r for r in json.load(open(out))["bugs"] if r["bug"] not in {x["bug"] for x in rows}]
    rows.sort(key=lambda r: r["bug"])
    json.dump({"commit": head, "tests": TESTS + ["--lib packs::"], "caught": sum(bool(r["tests_that_fail"]) for r in rows), "of": len(rows), "bugs": rows}, open(out, "w"), indent=1)


main()
