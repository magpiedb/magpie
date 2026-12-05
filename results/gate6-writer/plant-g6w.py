#!/usr/bin/env python3
"""Gate 6, step 2 (D-g6w-1 to D-g6w-6, F-g6-writer): the planted bugs of the writer's byte budget, and the bugs of the
faster plan (D170) and of the kept texts (gate 3c) planted again on the code of gate 6 (plan.rs changed: its stages,
`trial` makes the document's part, `BatchWords` moved to plan/budget.rs). One bug at a time: plant, run the tests the
bug names in order until one fails, put the files back. The unchanged code must pass every run first, and again at
the end. Every cargo run goes through the shared slot wrapper (`~/magpie-work-notes/slot.sh`).

Usage: plant-g6w.py <repo> <out.json>   (ONLY=g1,d3 for some bugs)   Run it in a scratch copy of the checkout:
it edits the source."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
env.pop("MODEL_SEED", None)
# Each run takes a heavy-job slot; with NO_SLOT=1 the whole campaign already holds one (it runs one cargo at a time).
SLOT = (["nice", "-n", "15"] if os.environ.get("NO_SLOT") else [os.path.expanduser("~/magpie-work-notes/slot.sh"), "nice", "-n", "15"])
BASE = SLOT + ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {
    "unit": BASE + ["--lib", "--", "plan::", "piece_memory::", "--test-threads=2"],
    "alloc": BASE + ["--test", "gate6_alloc", "--", "--test-threads=2"],
    "writer": BASE + ["--test", "gate6_writer", "--", "--test-threads=2"],
    "pointers": BASE + ["--test", "pointers", "--", "--test-threads=2"],
    "model": BASE + ["--test", "model", "--", "model_cut", "--test-threads=2"],
}
PM = "crates/core/src/piece_memory.rs"
PLAN = "crates/core/src/plan.rs"
BUDGET = "crates/core/src/plan/budget.rs"
STORE = "crates/core/src/store.rs"
PLANS = ["unit", "pointers", "writer", "model"]
MEMORY = ["alloc", "unit", "writer"]

BUGS = [
    # --- gate 6: the budget ---------------------------------------------------------------------------------------
    ("g1", "growth not charged: a BVec grows with no charge (the destination is not reserved)", MEMORY, [
        (PM, "        if let Err(e) = self.lease.grow(vec_bytes::<T>(cap), why) {\n            if cap == need {",
         "        if let Err(e) = self.lease.grow(0, why) {\n            if cap == need {"),
        (PM, "        new.append(&mut self.vec);\n        self.vec = new; // the old buffer is freed here\n        self.lease.shrink(old);",
         "        new.append(&mut self.vec);\n        self.vec = new; // the old buffer is freed here\n        self.lease.shrink(old.min(self.lease.bytes()));")]),
    ("g2", "a release twice: a lease that shrinks gives the bytes back twice", MEMORY, [
        (PM, "        self.account.give_back(less);\n        self.bytes -= less;", "        self.account.give_back(less);\n        self.account.give_back(less.min(self.account.reserved()));\n        self.bytes -= less;")]),
    ("g3", "a refusal above keeps a half charge below: the sublimit keeps the bytes the parent refused", MEMORY, [
        (PM, "                if let Err(e) = p.admit(bytes, why) {\n                    self.take_back(bytes);",
         "                if let Err(e) = p.admit(bytes, why) {")]),
    ("g4", "the charge goes back before the buffer is freed (the lease drops first)", MEMORY, [
        (PM, "        let old = vec_bytes::<T>(self.vec.capacity());\n", "        let old = vec_bytes::<T>(self.vec.capacity());\n        let early = old.min(self.lease.bytes());\n        self.lease.shrink(early);\n"),
        (PM, "        new.append(&mut self.vec);\n        self.vec = new; // the old buffer is freed here\n        self.lease.shrink(old);",
         "        new.append(&mut self.vec);\n        self.vec = new; // the old buffer is freed here\n        self.lease.shrink(old - early);")]),
    ("g5", "a map made again is charged for its new room only after it is made", MEMORY, [
        (PM, "    fn remake(&mut self, cap: usize) {\n        let mut new = HashMap::with_capacity_and_hasher(cap, self.map.hasher().clone());",
         "    fn remake(&mut self, cap: usize) {\n        self.lease.shrink(map_bytes::<K, V>(cap));\n        let mut new = HashMap::with_capacity_and_hasher(cap, self.map.hasher().clone());\n        self.lease.late(map_bytes::<K, V>(cap));")]),
    ("g6", "W of a text is not charged (its string is made with no reservation)", MEMORY, [
        (PLAN, "            lease.grow(pm::block(w.1 + w.0 - 1), Why::Plan)?;", "            lease.grow(0, Why::Plan)?;")]),
    ("g7", "the stitches are charged for the seams found before the table changed in a plan, not for every pair that can be one", MEMORY, [
        (PLAN, "            lease.grow(pm::vec_bytes::<Token>(tokens).saturating_add(bytes), Why::Plan)?;", "            lease.grow(pm::vec_bytes::<Token>(tokens / 4).saturating_add(bytes / 4), Why::Plan)?;")]),
    ("g8", "a new word of the cache is not charged for its id in the hash table", MEMORY, [
        (BUDGET, "                    find.room(1, Why::Words, |&x| {", "                    find.room(1, Why::Test, |&x| {"),
        (PM, "    pub fn room(&mut self, more: usize, why: Why, hash: impl Fn(&T) -> u64) -> Result<(), Refused> {\n        if self.table.capacity() - self.table.len() >= more {",
         "    pub fn room(&mut self, more: usize, why: Why, hash: impl Fn(&T) -> u64) -> Result<(), Refused> {\n        if why == Why::Test {\n            if self.table.capacity() == self.table.len() {\n                let cap = grown(self.made, self.table.len() + 1);\n                let mut new = hashbrown::HashTable::with_capacity(cap);\n                for x in self.table.drain() {\n                    let h = hash(&x);\n                    new.insert_unique(h, x, |_| unreachable!());\n                }\n                self.table = new;\n                self.made = cap;\n            }\n            return Ok(());\n        }\n        if self.table.capacity() - self.table.len() >= more {")]),
    ("g9", "the analyzer is charged for a fixed base only, not for the words of its largest piece", MEMORY, [
        (BUDGET, "        let tool = TOOL_BASE.saturating_add(bytes.len().saturating_mul(TOOL_PER_BYTE));", "        let tool = TOOL_BASE;")]),
    ("g10", "an own-text fallback keeps the cache of the text: its records stay under numbers the text did not take", PLANS, [
        (PLAN, "            Err(_) => {\n                bw.empty();\n                bw.budget().count(2, 1);", "            Err(_) => {\n                bw.budget().count(2, 1);")]),
    ("g11", "a table with no room learns anyway past its room (no stop place), so its maps grow uncharged", PLANS + ["alloc"], [
        (PLAN, "            tables.stop = tables.stop.or(first_own);", "            let _ = first_own;"),
        (PM, "    pub fn insert(&mut self, k: K, v: V, why: Why) -> Result<Option<V>, Refused> {\n        if self.map.capacity() == self.map.len() && !self.map.contains_key(&k) {\n            self.room(1, why)?;\n        }",
         "    pub fn insert(&mut self, k: K, v: V, why: Why) -> Result<Option<V>, Refused> {\n        if self.map.capacity() == self.map.len() && !self.map.contains_key(&k) && self.room(1, why).is_err() {\n            return Ok(self.map.insert(k, v));\n        }")]),
    ("g12", "a trial with no room for its words is kept with no words (W and the stitches of the kept text are lost)", PLANS, [
        (PLAN, "            Err(_) => {\n                bw.budget().count(5, 1);\n                return None;\n            }",
         "            Err(_) => {\n                bw.budget().count(5, 1);\n                bw.empty();\n                lease.set(0, Why::Keep).expect(\"back\");\n                prep = Some(Words { w: None, preview: None });\n            }")]),
    ("g13", "an error inside apply keeps the word cache of its batch (F69's limits: the code before)", ["writer"], [
        (STORE, "                            // Gate 6 (F69): the caches of the batch go with the error, not with the store.\n                            self.batch_words.empty();\n",
         "                            // Gate 6 (F69): the caches of the batch go with the error, not with the store.\n")]),
    ("g14", "the published tables of a load are not charged to W (attach gives the window back first)", ["writer", "pointers"], [
        (PLAN, "        let need = self.charged();\n        if window.bytes() < need {", "        let need = self.charged();\n        window.shrink(window.bytes());\n        if window.bytes() < need {")]),
    ("g14b", "the published tables of a load are never charged to W: their maps keep the leases of the load (unmetered), and the window goes back", ["writer", "pointers"], [
        (PLAN, "            let mine = window.split(m.bytes());\n            *m = mine; // the old lease drops: its bytes go back to the unmetered account",
         "            let mine = window.split(m.bytes());\n            drop(mine); // planted: the map keeps its unmetered lease")]),
    ("c12b", "the seams of a trial: two pointers that follow each other are glued whatever the table says (a kept text loses the stitch where one text of its owner ends and the next begins)", ["writer", "unit", "pointers"], [
        (PLAN, "            || (!own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued));",
         "            || (!own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1);")]),
    ("g15", "eviction for room takes a trace that a pending write holds (its cached facts go in the middle of a commit)", ["writer", "pointers", "model"], [
        (STORE, "        let may = |id: &String, c: &Cached| c.facts.tables.is_some() && !pending.contains_key(id);",
         "        let may = |_: &String, _: &Cached| { let _ = pending; true };")]),
    ("g16", "the word cache keeps a record of a piece that was refused halfway (its words so far)", PLANS, [
        (BUDGET, "            let m = &mut mark.as_mut_slice()[id as usize];\n            if *m != *stamp {\n                *m = *stamp;\n                words.room(1, Why::Words)?;",
         "            let m = &mut mark.as_mut_slice()[id as usize];\n            if *m != *stamp {\n                *m = *stamp;\n                if words.room(1, Why::Words).is_err() {\n                    break;\n                }")]),
    # --- D170 (the faster plan) again on the code of gate 6 --------------------------------------------------------
    ("d1", "D170 bug 1 again: the words of a piece keep only its first STITCH positions for the stitches", PLANS, [
        (BUDGET, "            if pos < STITCH || pos + STITCH >= positions {", "            if pos < STITCH {")]),
    ("d2", "D170 bug 2 again: the last STITCH positions of a piece are one too few", PLANS, [
        (BUDGET, "            if pos < STITCH || pos + STITCH >= positions {", "            if pos < STITCH || pos + STITCH > positions {")]),
    ("d3", "D170 bug 3 again: the own words get no mark (W has the words of the own pieces too)", PLANS, [
        (PLAN, "                bw.mark(id, mark);\n", "                let _ = (id, mark);\n")]),
    ("d4", "D170 bug 4 again: the same piece again in one text is taken by its identity alone", PLANS, [
        (PLAN, "                if bytes(j as usize) == bytes(i) {", "                if true {")]),
    ("d5", "D170 bug 5 again: a stitch takes words only from the piece after the seam", PLANS, [
        (PLAN, "    for k in [i - 1, i] {", "    for k in [i] {")]),
    ("d6", "D170 bug 6 again: the positions of a piece are the position after it in the text, not its count", PLANS, [
        (PLAN, "cut.pieces[i].1 - first_pos(cut, i))?;", "cut.pieces[i].1)?;")]),
    ("d7", "D170 bug 7 again: the mark of W is not new (the second pass takes the marks of the first)", PLANS, [
        (PLAN, "        let mark = bw.next_stamp();", "        let mark = if pass == 0 { bw.next_stamp() } else { bw.next_stamp() - 1 };")]),
    ("d8", "D170 bug 8 again: a word met twice in a piece is counted twice in its record (no stamp per piece)", PLANS, [
        (BUDGET, "            if *m != *stamp {\n                *m = *stamp;\n                words.room(1, Why::Words)?;", "            if true {\n                *m = *stamp;\n                words.room(1, Why::Words)?;")]),
    # --- gate 3c (texts kept) again on the code of gate 6 (plan.rs: the trial makes the document's part) -------------
    ("c1", "3c bug 1 again: a text is kept when only its entries agree: no hash of the text", PLANS, [
        (PLAN, "    if old.1 == 0 || table.texts.get(&old.0) != Some(&cut.hash) {", "    if old.1 == 0 || !table.texts.contains_key(&old.0) {")]),
    ("c5a", "3c bug 5a again: a kept text gets only its numbers, not its values again", PLANS, [
        (PLAN, "    planned.counts.seams = seams;\n    planned\n}", "    planned.counts.seams = seams;\n    Planned { values: planned.values.iter().map(|_| None).collect(), ..planned }\n}")]),
    ("c5b", "3c bug 5b again: a kept text gets no W and no stitches", PLANS, [
        (PLAN, "    planned.counts.seams = seams;\n    planned\n}", "    planned.counts.seams = seams;\n    Planned { words: None, stitches: None, ..planned }\n}")]),
    ("c8", "3c bug 8 again: the old text in memory is not compared", PLANS, [
        (PLAN, "        if batch == here.batch && here.texts.get(item as usize).and_then(|t| t[which as usize].as_deref()) != Some(cut.text.as_str()) {",
         "        if false && batch == here.batch && here.texts.get(item as usize).and_then(|t| t[which as usize].as_deref()) != Some(cut.text.as_str()) {")]),
    ("c12", "the seams of a trial: a pair of pointers is glued whatever the table says (the read-only seams of the trial)", PLANS, [
        (PLAN, "            || (!own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued));",
         "            || (!own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1);")]),
]


def run(name):
    """-> ([failed tests] or None when the run passed, why)."""
    p = subprocess.Popen(RUNS[name], cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=5400)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the processes of this run only
        p.communicate()
        return ["(the run did not end in 90 minutes: a test hangs)"], []
    if "error: could not compile" in text or "error[E" in text:
        return None, text[-3000:]
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    if p.returncode != 0 and not failed:
        failed = [f"(exit {p.returncode}: {text[-300:]!r})"]
    why = [f"{at}: {msg[:240]}" for at, msg in re.findall(r"panicked at (\S+):\n(.{0,300})", text)]
    return (failed or None), why


only = [x for x in os.environ.get("ONLY", "").split(",") if x]
# A run stopped in the middle of a bug (a time limit) leaves it planted: the copy goes back to its commit first.
subprocess.run(["git", "checkout", "--", "."], cwd=repo, check=True)
code_at = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
base_runs = [x for x in os.environ.get("BASE_RUNS", "").split(",") if x] or list(RUNS)
if not os.environ.get("SKIP_BASE"):
    for name in base_runs:
        base, err = run(name)
        assert base is None and not isinstance(err, str), f"the unchanged code does not pass {name}: {base} {err}"
    print("unchanged: pass", flush=True)
rows = json.load(open(out)) if os.path.exists(out) else []
done = {r["n"] for r in rows}
for n, bug, runs, edits in BUGS:
    if (only and n not in only) or n in done:
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    caught_by, why = {}, []
    try:
        for file, src in after.items():
            open(os.path.join(repo, file), "w").write(src)
        for name in runs:
            failed, w = run(name)
            assert failed is not None or not isinstance(w, str), f"bug {n} does not compile:\n{w}"
            if failed:
                caught_by[name] = failed
                why += w
                break  # caught: the later runs are not needed for the score
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    rows.append({"step": "gate 6 writer budget", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "runs": runs,
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why[:6], "code_at": code_at})
    print(n, bug, f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
# The files put back: the scratch copy is its commit again (the suites ran on that commit).
left = subprocess.run(["git", "status", "--porcelain"], cwd=repo, capture_output=True, text=True).stdout.strip()
assert not left, f"the files were not put back: {left}"
print("put back: the scratch copy is its commit again")
