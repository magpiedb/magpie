#!/usr/bin/env python3
"""Plants one bug at a time in the code of pack gate 7 and says which tests fail (docs/agent-pack-lists.md).

Run it in a scratch copy of the repo with a target folder of its own, never in the work tree (docs/agents/lessons.md):

    git worktree add /tmp/<you>/plant HEAD && cd /tmp/<you>/plant
    CARGO_TARGET_DIR=/tmp/<you>/target-plant python3 crates/core/tests/pack_lists_plant.py out.json [numbers]

It runs the two test files of the gate with the test format, with fewer random worlds than a normal run
(PACK_LISTS_SEEDS), first on the unchanged copy: that run must pass. A bug is caught by a test that fails, never by
a failure of the build.
"""
import json, os, re, subprocess, sys

ASK = "crates/core/src/packs/ask.rs"
ACCOUNT = "crates/core/src/packs/account.rs"
PACKS = "crates/core/src/packs.rs"
QUERY = "crates/core/src/query.rs"
SEARCH = "crates/core/src/pack/search.rs"
DELETE = "crates/core/src/store/delete.rs"
LIB = "crates/core/src/lib.rs"
BUGS = [
    # (what the bug is, the file, the right text, the wrong text)
    ("a row at the time of the cursor counts as a row after it", ASK, "if cursor.is_some_and(|c| r >= c) {", "if cursor.is_some_and(|c| r > c) {"),
    ("a frame whose best row is as good as the worst kept row is not opened", ASK, "heap.peek().is_some_and(|w| best < w.0)", "heap.peek().is_some_and(|w| best <= w.0)"),
    ("the groups stop at a pack whose best row is as good as the worst kept row", ASK, "if kept.len() >= limit && order[at].0 < kept[limit - 1] {", "if kept.len() >= limit && order[at].0 <= kept[limit - 1] {"),
    ("a pack of a group whose best row is as good as the worst kept row is left out", ASK, "if kept.len() >= limit && best < kept[limit - 1] {", "if kept.len() >= limit && best <= kept[limit - 1] {"),
    ("a pack whose last row is at the time of the cursor is not asked", ASK, "order.retain(|x| cursor.is_none_or(|c| x.1 <= c));", "order.retain(|x| cursor.is_none_or(|c| x.1 < c));"),
    ("a frame whose last row is at the time of the cursor is not opened", ASK, "if cursor.is_some_and(|c| worst > c) {", "if cursor.is_some_and(|c| worst >= c) {"),
    ("the frames of a pack go from new to old also for the oldest rows", ASK, "                if newest { (x.latest, x.earliest, f) } else { (!x.earliest, !x.latest, f) }", "                (x.latest, x.earliest, f)"),
    ("a count is never refused by the work limit", ASK, "        if need > self.call.scan {", "        if false {"),
    ("a list over the work limit gives the rows that it has", ASK, "            if over || used > self.call.scan {", "            if false {"),
    ("every row of a pack counts as dead", ASK, "        dead.minus(&live);\n        Ok(dead)", "        Ok(dead)"),
    ("the rows that the frames of the second round found are forgotten", ASK, "            rows.into_iter().for_each(|r| into.set(r as usize));", "            drop((rows, into));"),
    ("the answer of a pack is cut before its last live rows", ASK, "Bits(rows.0[..self.rows.div_ceil(64).min(rows.0.len())].to_vec())", "Bits(rows.0[..(self.rows / 64).min(rows.0.len())].to_vec())"),
    ("the wide part of the account is the whole limit", ACCOUNT, "let room = self.limit.load(Relaxed).saturating_sub(self.floor.load(Relaxed));", "let room = self.limit.load(Relaxed);"),
    ("bytes of the wide part are never given back", ACCOUNT, "        a.give(&a.wide, less);\n        self.wide -= less;", "        self.wide -= less;"),
    ("a reader that was paid from the floor is kept after the lane", PACKS, "            let keep = !lease.of_floor();", "            let keep = true;"),
    ("the open of a pack reserves nothing", PACKS, "        Ok(read.saturating_add(made).saturating_add(end.len() + (64 << 10)))", "        Ok((read + made) * 0)"),
    ("a replay of a delete that ran keeps the work limit of its open", DELETE, "let scan = std::mem::replace(&mut self.view.pack_scan, u64::MAX);", "let scan = self.view.pack_scan;"),
    ("a refusal of the work limit comes out as an error of the index", LIB, ".or_else(|| packs::limit_error(&e))", ""),
    ("a list of spans forgets the rows of the packs", QUERY, "                cands.extend(packed);\n", ""),
    ("the packs are asked for the other end of the list", QUERY, "joined.rows.top(c.newest, c.limit,", "joined.rows.top(!c.newest, c.limit,"),
    ("one part of a text reads any number of pages of the longer lists", SEARCH, "                    if x.work.pages - pages >= PART_PAGES {", "                    if false {"),
    ("a call that needs exactly the work limit is refused", ASK, "        if need > self.call.scan {", "        if need >= self.call.scan {"),
    ("a word that a part has twice is read for each place", SEARCH, "if let Some(first) = (!n.before && !n.after).then(|| read.get(&*n.word)).flatten() {", "if let Some(first) = None::<&Option<usize>> {"),
    ("the lists of the second round are kept with no bound", ASK, "            if self.call.kept.fetch_add(bytes, Relaxed) + bytes <= most {\n                kept = account().take(bytes).map(|lease| (asked, lease));\n            }", "            kept = Some((asked, Lease::default()));"),
]
TESTS = ["pack_lists", "pack_lists_memory"]

def run():
    env = dict(os.environ, PACK_LISTS_SEEDS="0..2")
    cmd = ["cargo", "test", "--release", "--no-fail-fast", "-p", "magpiedb", "--features", "test-next-format"] + [x for t in TESTS for x in ("--test", t)] + ["--", "--test-threads=4"]
    files = subprocess.run(cmd, env=env, capture_output=True, text=True)
    out = files.stdout + files.stderr
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)))
    built = "error: could not compile" not in out and "error[E" not in out
    return failed, built, files.returncode == 0

def main():
    out, only = sys.argv[1], [int(n) for n in sys.argv[2:]]
    for n, (what, file, right, wrong) in enumerate(BUGS, 1):
        assert open(file).read().count(right) == 1, f"bug {n}: its text is {open(file).read().count(right)} times in {file}"
    failed, built, ok = run()
    if not ok:
        print("FAIL the unchanged copy does not pass:", failed, "built" if built else "NOT BUILT")
        return 1
    results = []
    for n, (what, file, right, wrong) in enumerate(BUGS, 1):
        if only and n not in only:
            continue
        text = open(file).read()
        open(file, "w").write(text.replace(right, wrong))
        try:
            failed, built, _ = run()
        finally:
            open(file, "w").write(text)
        results.append({"n": n, "bug": what, "file": file, "built": built, "failed": failed, "caught": built and bool(failed)})
        print(n, "CAUGHT" if built and failed else ("NOT BUILT" if not built else "NOT CAUGHT"), what, failed, flush=True)
        json.dump(results, open(out, "w"), indent=1)
    return 0

if __name__ == "__main__":
    sys.exit(main())
