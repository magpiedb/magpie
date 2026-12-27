#!/usr/bin/env python3
"""Plants one bug at a time in the pack module and says which tests fail (docs/pack-join-fixes.md, "Planted bugs").

Run it in a scratch copy of the repo with a target folder of its own, never in the work tree (docs/agents/lessons.md):

    git worktree add /tmp/<you>/plant HEAD && cd /tmp/<you>/plant
    CARGO_TARGET_DIR=/tmp/<you>/target-plant python3 crates/core/tests/pack_review_plant.py out.json [first bug] [last bug]

It runs the unit tests of the module and the four test files of the pack, with fewer random packs than a normal run
(REVIEW_SEEDS, REVIEW_CHANGES below), first on the unchanged copy: that run must pass. A bug is caught by the tests
that it names here, not by any failure.
"""
import json, os, re, subprocess, sys

P = "crates/core/src/pack/"
BUGS = [
    # (what the bug is, file, the right text, the wrong text, a test that must fail)
    ("the steps of RUNS are added with a sum that wraps (finding 1 again)", "format.rs",
     "let run = next.saturating_add(vget(runs)?);", "let run = next.wrapping_add(vget(runs)?);", "c1_runs_that_go_back_by_a_step_near_2_64"),
    ("a key may name one run twice", "format.rs", "    *next = run + 1;\n    Ok(run as usize)", "    *next = run;\n    Ok(run as usize)", "each_rule_of_the_format_has_a_file_that_breaks_it"),
    ("a longer key may stand twice in a page", "format.rs",
     '    if any && (d, e) == (0, 0) {\n        return bad("the keys of a pack are not in order");\n    }\n', "", "each_rule_of_the_format_has_a_file_that_breaks_it"),
    ("a dictionary id field of 1 or 2 bytes is taken (finding 2 again, for both sides)", "format.rs", "if z[4] & 3 != 0 {", "if z[4] & 3 == 3 {", "c2_a_dictionary_id_field_that_says_0"),
    ("a key in no run is taken (finding 3 again, for both sides)", "format.rs",
     '    if x >> 1 == 0 {\n        return bad("a key of a pack is in no run");\n    }\n', "", "c3_a_key_that_is_in_no_run"),
    ("the last key of a page may be after the first key of the next page", "format.rs",
     "if !self.any || self.to_first(self.page + 1).is_some_and(|o| o.is_ge()) {", "if !self.any {", "each_rule_of_the_format_has_a_file_that_breaks_it"),
    ("a page may have another number of common keys than the table of the next page says", "format.rs",
     "if self.list.pages.get(self.page + 1).is_some_and(|n| n.commons != self.next_common) {", "if false {", "each_rule_of_the_format_has_a_file_that_breaks_it"),
    ("the two parts of a key of list 3 or more need not follow each other", "format.rs",
     "if n > 2 && parts.get(key.0 as usize).map(|p| p.1) != parts.get(key.1 as usize).map(|p| p.0) {", "if false {", "the_check_finds_every_planted_bug"),
    ("the popular blocks may have more runs than the pack (no limit before the loop)", "format.rs",
     'let in_runs = upto(&mut b, runs, "runs of a block")? as u64;', "let in_runs = vget(&mut b)?;", ""),
    ("a list of repeated things keeps its repeats (finding 4 again)", "util.rs",
     "        self.v.sort_unstable();\n        self.v.dedup();\n        if self.v.len() > self.most / 2 {\n            (self.v, self.full, self.over) = (Vec::new(), 0, true);\n            return;",
     "        self.v.sort_unstable();\n        if self.v.len() > self.most / 2 {\n            (self.v, self.full, self.over) = (Vec::new(), 0, true);\n            return;", "e4_escaped_lines_do_not_take_memory_by_their_length"),
    ("the check keeps the keys of the position before over a gap of positions", "check.rs",
     "                                    if p != Some(a + 1) {\n                                        prev.iter_mut().for_each(Vec::clear);\n                                    }\n", "", "every_file_of_the_writer_is_read_by_the_reader"),
    ("the writer has no bound for the entries of one run", "write.rs",
     "(work.below, work.keys) = (Once::new(shape.room.run_entries), Once::new(shape.room.run_entries));", "(work.below, work.keys) = (Once::new(usize::MAX), Once::new(usize::MAX));", "e5_a_run_over_the_room_ends_the_lists"),
    ("the writer has no bound for the keys of all lists of one run", "write.rs",
     "over |= run_keys[r.run as usize] as usize > shape.room.run_keys;", "", "e5_a_run_over_the_room_ends_the_lists"),
    ("the writer marks every word of the rule as common (finding 5 again)", "write.rs",
     "full |= word_bytes + w.len() + COMMON_WORD > shape.room.common_words;", "full |= false;", "e5_the_writer_marks_no_more_common_keys_than_its_room"),
    ("the writer marks every longer key of the rule as common (finding 5 again)", "write.rs",
     "if common_keys >= shape.room.common_keys {", "if false {", "e5_the_writer_marks_no_more_common_keys_than_its_room"),
    ("a list never goes to the disk between two runs (bug 20 of the review)", "write.rs",
     "        if self.buf.len() + self.list.len() * std::mem::size_of::<Entry>() + self.key_bytes >= self.room || self.buf.len() >= 1 << 31 {", "        if self.buf.len() >= 1 << 31 {", "e5_a_list_goes_to_the_disk_when_its_room_is_full"),
    ("a list never goes to the disk in the middle of a run", "write.rs",
     "        if self.buf.len() + self.list.len() * std::mem::size_of::<Entry>() + self.key_bytes >= self.room.max(1 << 20) {", "        if false {", "e5_a_list_goes_to_the_disk_when_its_room_is_full"),
    ("finish writes over a file that is there", "write.rs",
     "std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;", "File::create(path)?;", "h_a_file_that_is_there_and_rows_that_are_missing"),
    ("the earliest start of a run is the one of its first row (bug 14 of the review)", "write.rs",
     "t.times = (t.times.0.min(started_at), t.times.1.max(started_at));", "t.times = (t.times.0, t.times.1.max(started_at));", "a_random_packs_come_back"),
    ("the check takes any number of common words", "check.rs", "if word_bytes > COMMON_WORDS {", "if false {", "e5_the_check_refuses_a_pack_over_its_room"),
    ("the check takes any number of common keys of the longer lists", "check.rs",
     "if self.levels.iter().map(|l| l.keys.len()).sum::<usize>() + level.keys.len() == COMMON_KEYS {", "if false {", "e5_the_check_refuses_a_pack_over_its_room"),
    ("the check takes any number of keys of one run", "check.rs", "if run_keys.len() > RUN_KEYS {", "if false {", "e5_the_check_refuses_a_pack_over_its_room"),
    ("the check reads a file of entries whole, however large", "check.rs", "if size <= BUCKET || to - from <= 1 {", "if true {", "e5_the_check_reads_the_entries_of_many_small_runs_in_parts"),
    ("the check splits a file of entries by a wrong run", "check.rs",
     "files[starts.partition_point(|s| *s as u64 <= run) - 1].1.write_all(&one)?;", "files[starts.partition_point(|s| (*s as u64) < run).min(starts.len() - 1)].1.write_all(&one)?;", "e5_the_check_reads_the_entries_of_many_small_runs_in_parts"),
    ("the check does not ask how many rows its source has", "check.rs",
     "Some((rows, _)) if rows != self.foot.rows =>", "Some((rows, _)) if rows != self.foot.rows && false =>", "h_a_file_that_is_there_and_rows_that_are_missing"),
    ("the check takes a common key of a longer list with a row too many (bug 26 of the review)", "check.rs",
     "                    if sums[n][0] != sums[n][1] {", "                    if n == 2 && sums[n][0] != sums[n][1] {", "i_only_a_longer_list_is_wrong"),
]
TESTS = ["pack_read", "pack_write", "pack_join", "pack_review"]

def run():
    env = dict(os.environ, REVIEW_SEEDS="0..300", REVIEW_CHANGES="4000")
    unit = subprocess.run(["cargo", "test", "--release", "-p", "magpiedb", "--lib", "pack::"], env=env, capture_output=True, text=True)
    files = subprocess.run(["cargo", "test", "--release", "--no-fail-fast", "-p", "magpiedb"] + [x for t in TESTS for x in ("--test", t)] + ["--", "--test-threads=4"], env=env, capture_output=True, text=True)
    out = unit.stdout + unit.stderr + files.stdout + files.stderr
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)))
    built = "error: could not compile" not in out and "error[E" not in out
    return failed, built, unit.returncode == 0 and files.returncode == 0

def main():
    out, first, last = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 1, int(sys.argv[3]) if len(sys.argv) > 3 else len(BUGS)
    failed, built, ok = run()
    if not ok:
        print("FAIL the unchanged copy does not pass:", failed, "built" if built else "NOT BUILT")
        return 1
    result = []
    for n, (what, file, right, wrong, must) in enumerate(BUGS, 1):
        if not first <= n <= last:
            continue
        text = open(P + file).read()
        assert text.count(right) == 1, f"bug {n}: its place is there {text.count(right)} times"
        open(P + file, "w").write(text.replace(right, wrong))
        try:
            failed, built, _ = run()
        finally:
            open(P + file, "w").write(text)
        verdict = "NOT BUILT" if not built else "caught by its test" if must in failed else "caught by another test" if failed else "NOT CAUGHT"
        result.append({"bug": n, "what": what, "file": file, "its_test": must, "verdict": verdict, "failed": failed})
        print(n, verdict, what, failed, flush=True)
        json.dump(result, open(out, "w"), indent=1)
    bad = [r["bug"] for r in result if not r["verdict"].startswith("caught")]
    print(("OK" if not bad else "FAIL") + f" {len(result) - len(bad)} of {len(result)} caught; not caught: {bad}")
    return 0

if __name__ == "__main__":
    sys.exit(main())
