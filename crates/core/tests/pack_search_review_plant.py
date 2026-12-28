#!/usr/bin/env python3
"""Plants one bug at a time in the fixed search inside packs and says which tests fail (review/pack-search-fixes.md).

Run it in a scratch copy of the repo with a target folder of its own, never in the work tree (docs/agents/lessons.md):

    git worktree add /tmp/<you>/plant HEAD && cd /tmp/<you>/plant
    CARGO_TARGET_DIR=/tmp/<you>/target-plant python3 crates/core/tests/pack_search_review_plant.py out.json [numbers]

It runs the unit tests of the search and the two test files of the search, with fewer random questions than a
normal run (REVIEW_SEEDS and the others below), first on the unchanged copy: that run must pass. A bug is caught by
the test that it names here, or by another test, never by a failure of the build.
"""
import json, os, re, subprocess, sys

FILE = "crates/core/src/pack/search.rs"
BUGS = [
    # (what the bug is, the right text, the wrong text, a test that must fail)
    ("finding 1 again: a thread that the system refuses stops the count", "                if spawn(s, &job).is_err() {\n                    break;\n                }", '                spawn(s, &job).expect("a thread");', "a_count_goes_on_when_no_thread_can_be_made"),
    ("finding 2 again: a set of rows always has room", "        if self.left < self.set {", "        if false {", "f2_the_sets_of_a_long_question_are_under_the_limit"),
    ("finding 2 again: equal parts of a text are asked each", "if !parts.iter().any(|p: &Part| p.needs == needs) {", "if true {", "f2_equal_parts_of_a_text_are_asked_once"),
    ("finding 3 again: a kept state always has room", "            if held + s.bytes() <= states {", "            if true {", "f3_the_kept_states_of_a_frame_are_under_the_limit"),
    ("finding 7 again: the levels of a filter are not counted", "        f.check_depth().map_err(|e| match e {\n            crate::Error::InvalidQuery(s) => Error::Query(s),\n            other => Error::Query(other.to_string()),\n        })?;\n", "", "f7_the_levels_of_a_filter_have_the_limit_of_the_engine"),
    ("finding 8 again: the text of a level is read after its `and`", "    let texts = match &f.text {\n        Some(t) => parts(t)?,\n        None => vec![],\n    };\n    let mut all = vec![];", "    let mut all = vec![];\n    for c in &f.and {\n        level(c, &mut vec![])?;\n    }\n    let texts = match &f.text {\n        Some(t) => parts(t)?,\n        None => vec![],\n    };", "f8_the_words_of_two_refusals_are_the_words_of_the_engine"),
    ("finding 9 again: packs are taken after a pack failed", "            while !failed.load(Relaxed) {", "            while !failed.load(Relaxed) || true {", "f9_no_pack_is_asked_after_the_first_error"),
    ("finding 10 again: the threads of a count have no upper bound", "limits.threads.clamp(1, MAX_THREADS)", "limits.threads.max(1)", "f10_the_threads_of_a_count_have_an_upper_bound"),
    ("finding 11, plant P13 of the review: 63 long words in a row are refused as 64 are", "w[1].0 > w[0].0 + GAP)", "w[1].0 >= w[0].0 + GAP)", "borders_of_the_refusals"),
    ("finding 11, plant P14 of the review: a phrase of 4,096 positions is not refused", "if positions >= MAX_PHRASE_POSITIONS {", "if positions > MAX_PHRASE_POSITIONS {", "borders_of_the_refusals"),
    ("a leaf under an `or` counts as a leaf of the trunk", "let o = self.eval(c, &left, false, x)?;", "let o = self.eval(c, &left, trunk, x)?;", "random_questions_have_the_count_of_the_control"),
    ("a leaf under a `not` counts as a leaf of the trunk", "let o = self.eval(c, inside, false, x)?;", "let o = self.eval(c, inside, trunk, x)?;", "random_questions_have_the_count_of_the_control"),
    ("a part of the trunk that is not exact holds for every open row", "    let exact = s.sure == s.may;", "    let exact = s.sure == s.may || trunk;", "random_questions_have_the_count_of_the_control"),
    ("the kept sure rows of a part of the trunk are its MAY rows", "=> Kept::Sure(s.sure.clone()),", "=> Kept::Sure(s.may.clone()),", "random_questions_have_the_count_of_the_control"),
    ("a part whose sets had no room is not looked at in the text", "            Kept::Text => true,", "            Kept::Text => false,", "random_questions_have_the_count_of_the_control"),
    ("a chain whose `rare` has no room goes on with no rare row", "        false => {\n            x.room.give(commons.len());\n            return None;\n        }", "        false => None,", "random_questions_have_the_count_of_the_control"),
    ("the rare rows of the second chain are forgotten in a longer list", "a.rare.iter().chain(&b.rare).for_each(|r| rare.or(r));", "a.rare.iter().for_each(|r| rare.or(r));", "random_questions_have_the_count_of_the_control"),
    ("a kept state leaves out a first position that the next word can add to", "e.1 > 0 && e.0 + span > self.pos)", "e.1 > 0 && e.0 + span > self.pos + 1)", "random_questions_have_the_count_of_the_control"),
    ("a kept state forgets the parts that are found", "            m.found = s.found.has(j)\n", "            m.found = false\n", "random_questions_have_the_count_of_the_control"),
    ("a state that is taken up starts at position 0", "        self.reset();\n        self.pos = s.pos;\n", "        self.reset();\n", "random_questions_have_the_count_of_the_control"),
    ("a kept state does not count the words of its last position", "            m.finish(a.1);\n            if m.found {\n                s.found.set(j);", "            if m.found {\n                s.found.set(j);", "random_questions_have_the_count_of_the_control"),
    ("a row with no kept state reads the whole input of the earlier row", "let Some(start) = again.get(..r.keep as usize) else {", "let Some(start) = again.get(..) else {", "random_questions_have_the_count_of_the_control"),
    ("a row that shares nothing goes on from the state of the row before", "        if r.keep == 0 {\n            st.reset()\n        } else {", "        if r.keep == 0 && false {\n            st.reset()\n        } else if r.keep == 0 {\n        } else {", "random_questions_have_the_count_of_the_control"),
    ("the first positions of a state stay when it is made new", "            m.ring.fill((0, 0));\n", "", "random_questions_have_the_count_of_the_control"),
]
TESTS = ["pack_search", "pack_search_review"]

def run():
    env = dict(os.environ, REVIEW_SEEDS="0..8", REVIEW_BIG="1000..1001", REVIEW_ASK="300", REVIEW_CHANGES="300")
    unit = subprocess.run(["cargo", "test", "--release", "-p", "magpiedb", "--lib", "pack::search"], env=env, capture_output=True, text=True)
    files = subprocess.run(["cargo", "test", "--release", "--no-fail-fast", "-p", "magpiedb"] + [x for t in TESTS for x in ("--test", t)] + ["--", "--test-threads=4"], env=env, capture_output=True, text=True)
    out = unit.stdout + unit.stderr + files.stdout + files.stderr
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)))
    built = "error: could not compile" not in out and "error[E" not in out
    return failed, built, unit.returncode == 0 and files.returncode == 0

def main():
    out, only = sys.argv[1], [int(n) for n in sys.argv[2:]]
    failed, built, ok = run()
    if not ok:
        print("FAIL the unchanged copy does not pass:", failed, "built" if built else "NOT BUILT")
        return 1
    text = open(FILE).read()
    for n, (what, right, wrong, must) in enumerate(BUGS, 1):
        assert text.count(right) == 1, f"bug {n}: its place is there {text.count(right)} times"
    result = []
    for n, (what, right, wrong, must) in enumerate(BUGS, 1):
        if only and n not in only:
            continue
        open(FILE, "w").write(text.replace(right, wrong))
        try:
            failed, built, _ = run()
        finally:
            open(FILE, "w").write(text)
        names = [f.split("::")[-1] for f in failed]
        verdict = "NOT BUILT" if not built else "caught by its test" if must in names else "caught by another test" if failed else "NOT CAUGHT"
        result.append({"bug": n, "what": what, "its_test": must, "verdict": verdict, "failed": failed})
        print(n, verdict, what, failed, flush=True)
        json.dump(result, open(out, "w"), indent=1)
    bad = [r["bug"] for r in result if not r["verdict"].startswith("caught")]
    print(("OK" if not bad else "FAIL") + f" {len(result) - len(bad)} of {len(result)} caught; not caught: {bad}")
    return 0

if __name__ == "__main__":
    sys.exit(main())
