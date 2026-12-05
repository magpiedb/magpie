#!/usr/bin/env python3
"""Gate 6 step 4 (ANU-72): the streaming scan of pieces (crates/core/src/scan_stream.rs, owner_stream.rs,
store_stream.rs). Plants one bug at a time, runs the tests that the bug names, puts the files back. A bug is one or
more edits: each replaces `code` with `planted` in `file`. The unchanged code must pass every run first.

The first four are the bugs that the brief of the step names: a piece boundary off by one, a pointer resolved
twice, a stitch across a seam missed, the lease not charged. The others are one for each rule of the new code that
a test of `tests/gate6_scan.rs` (or the unit test of store_stream.rs) is there to hold. The runs of a bug are
tried in their order, and the first one that fails ends the bug (`caught_by`; `runs_that_passed_before`: the runs
that did not see it).

Usage: plant.py <repo> <out.jsonl>   (ONLY=1,3 for some of the bugs; CHECK=1: only see that every `code` is in its
file, once; NO_BASE=1: skip the run of the unchanged code)
Run it in ONE scratch copy of the checkout (`git worktree add --detach <dir> <commit>`): it edits the source.
Every cargo run goes through the shared slot wrapper of this Mac (`~/magpie-work-notes/slot.sh`), or the whole
run holds one slot (NO_SLOT=1), with `CARGO_TARGET_DIR` as the caller set it."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
# NO_SLOT=1: the caller holds one slot of the wrapper for the whole run (`slot.sh <script that calls this>`).
SLOT = ([] if os.environ.get("NO_SLOT") else [os.path.expanduser("~/magpie-work-notes/slot.sh")]) + ["nice", "-n", "15"]
TEST = SLOT + ["cargo", "test", "--release", "-p", "magpiedb"]
G6 = TEST + ["--test", "gate6_scan", "--"]
RUNS = {
    "unit": (TEST + ["--lib", "store_stream", "--", "--test-threads=2"], {}),
    "words": (G6 + ["the_words_of_a_text_in_parts"], {}),
    "matcher": (G6 + ["the_matcher_is_todays_query"], {}),
    # the first seeds only: a planted bug must show in a few stores (the whole run is 24 and 40 seeds)
    "written": (G6 + ["on_written_stores"], {"GATE6_SEEDS": "9"}),
    "hand": (G6 + ["on_stores_by_hand"], {"GATE6_SEEDS": "12"}),
    # the text of 6 MB (kind 4), the segment where every candidate matches (7), the pointers into 40 blocks (9)
    "budget": (G6 + ["the_streaming_scan_holds_the_budget"], {"GATE6_KINDS": "4,7,9"}),
    "kept": (G6 + ["a_scorer_keeps_its_matches_in_the_workspace"], {}),
    "pressure": (G6 + ["a_refused_reservation_is_a_slower_way_or_an_error"], {}),
    "turns": (G6 + ["scans_at_once_take_turns"], {}),
    "lost": (G6 + ["a_lost_owner_is_an_error_of_both_scans"], {}),
}
SCAN = "crates/core/src/scan_stream.rs"
OWNER = "crates/core/src/owner_stream.rs"
STORE = "crates/core/src/store_stream.rs"
STORES = ["hand", "written"]

BUGS = [
    (1, "a piece boundary off by one: a stretch of pieces of one owner is one piece too long (the next number is another owner's, or no piece)", STORES, [
        (OWNER, "                let mut upto = run.end.min(owner.first + owner.count);", "                let mut upto = run.end.min(owner.first + owner.count + 1);")]),
    (2, "a piece boundary off by one: the place of a pointer piece among the values of its owner is one too high", STORES, [
        (OWNER, "                self.owner_values(owner, (u64::from(owner.base) + (n - owner.first)) as usize, (upto - n) as usize, sink)?;",
         "                self.owner_values(owner, (u64::from(owner.base) + (n - owner.first)) as usize + 1, (upto - n) as usize, sink)?;")]),
    (3, "a pointer resolved twice: the first piece of each stretch of an owner in a block of the pool is given two times", STORES, [
        (OWNER, "                for place in from..from + n {\n                    if !near.value(which, place, sink)? {\n                        return Err(gone(place, near.texts[which].count));\n                    }\n                }\n                return Ok(());",
         "                for place in from..from + n {\n                    if !near.value(which, place, sink)? {\n                        return Err(gone(place, near.texts[which].count));\n                    }\n                }\n                near.value(which, from, sink)?;\n                return Ok(());")]),
    (4, "a stitch across a seam missed: each part of a text gets its words alone (a word over the end of a part is two words)", ["words", "hand"], [
        (SCAN, "            if self.buf.len() >= self.fill || self.buf.len() == self.buf.capacity() {\n                self.round(false, word)?;\n            }",
         "            if !self.buf.is_empty() && std::str::from_utf8(&self.buf).is_ok() {\n                self.round(true, word)?;\n            }")]),
    (5, "a stitch across a seam missed: the positions start again at each window (a phrase over the end of a window is not found)", ["words", "matcher", "hand"], [
        (SCAN, "                *base += out(&text[..p], usize::MAX, *stub, *base);", "                *base = out(&text[..p], usize::MAX, *stub, *base);")]),
    (6, "the lease not charged: a block of the document store is unpacked whole with only the bytes of its reader reserved", ["budget"], [
        (OWNER, "        let need = size.saturating_add(READER_BYTES);", "        let need = READER_BYTES + size.min(1);")]),
    (7, "the lease not charged: the zstd stream takes its window from the allocator with no reservation", ["unit"], [
        (STORE, "    if !mem.ws.take(total) {\n        mem.refused.store(true, Relaxed);\n        return std::ptr::null_mut();\n    }", "    let _ = &mem.refused;"),
        (STORE, "        mem.ws.give(total);\n        mem.held.fetch_sub(total, Relaxed);", "        mem.held.fetch_sub(total, Relaxed);")]),
    (8, "the lease not charged: the matches that a scorer keeps are not reserved", ["kept"], [
        (SCAN, "            while !self.lease.grow(new * 4) {\n                if !room() {\n                    return Err(no_room(\"the matches of a segment\", new * 4, &self.ws));\n                }\n            }", "            let _ = &room;")]),
    (9, "the end bytes of a text are left out", STORES, [
        (OWNER, "        own.end(which, sink)\n    }\n}", "        let _ = &own;\n        Ok(())\n    }\n}")]),
    (10, "today's answer is taken for a candidate too (a span whose own text matches is given two times)", STORES, [
        (SCAN, "            if t == c {\n                t = today.advance(); // the scan answers alone for a candidate\n            }", "")]),
    (11, "a dead document is a candidate (the scan reads a deleted span, and counts it)", ["written"], [
        (SCAN, "        self.alive.as_ref().is_none_or(|a| a.is_alive(doc))\n            && match self.every {", "        (self.alive.is_none() || true)\n            && match self.every {")]),
    (12, "the scorer of a segment skips a found document at a seek to it", STORES, [
        (SCAN, "                self.at += self.list[self.at..].partition_point(|d| *d < target);", "                self.at += self.list[self.at..].partition_point(|d| *d <= target);")]),
    (13, "a long word in work loses its position: nothing stands for it when its bytes are thrown away", ["words"], [
        (SCAN, "                            keep.push(STUB);\n                            next_stub = true;\n", "")]),
    (14, "a run of backslashes that waits is kept as one backslash (an even run becomes an odd one: the next word looks escaped)", ["words"], [
        (SCAN, "keep.extend_from_slice(&b\"\\\\\\\\\"[..if n == 0 { 0 } else { 2 - n % 2 }]);", "keep.extend_from_slice(&b\"\\\\\\\\\"[..if n == 0 { 0 } else { 1 }]);")]),
    (15, "the cut is after the last word also when the word touches the end of the window (a word that goes on is cut in two)", ["words", "hand"], [
        (SCAN, "                    Some((start, to, position)) if to == stripped => {", "                    Some((start, to, position)) if to == stripped && to == usize::MAX => {")]),
    (16, "a requirement that two words of one position meet counts two times", ["matcher"], [
        (SCAN, "            if !std::mem::replace(&mut self.marks[i as usize], true) {\n                self.hits.push(i);\n            }", "            self.hits.push(i);")]),
    (17, "`prefix` lets letters come before its first word (prefix(\"fund\") finds \"refund\")", ["matcher", "hand"], [
        (SCAN, "            before: inside == Some(true) && *pos == first && !closed(word),", "            before: inside.is_some() && *pos == first && !closed(word),")]),
    (18, "the document that turns the list of matches into bits is lost", ["budget"], [
        (SCAN, "                bits.insert(doc);\n                (self.list, self.bits) = (Vec::new(), Some(bits));", "                (self.list, self.bits) = (Vec::new(), Some(bits));")]),
    (19, "with no room for the map of a trace, the walk takes the owner with the SMALLEST start under the piece", ["pressure"], [
        (OWNER, "            if run.first <= n && best.is_none_or(|b| b.first < run.first) {", "            if run.first <= n && best.is_none_or(|b| b.first > run.first) {")]),
    (20, "a document read as a stream never starts again: a value before the place of the stream is not found", ["pressure"], [
        (OWNER, "        if all || self.stream.as_ref().is_none_or(|(_, _, passed)| passed[which] > idx) {", "        if all || self.stream.is_none() {")]),
    (21, "the list of blocks: the block of a document is the one AFTER the right one when the document is the last of its block", ["unit", "hand"], [
        (STORE, "                    if d + docs > u64::from(doc) {", "                    if d + docs > u64::from(doc) + 1 {")]),
    (22, "a value of the stored form: an object counts its entries once (keys and values are two values each)", ["unit"], [
        (STORE, "            ARRAY | OBJECT => todo = todo.checked_add(b.vint()?).ok_or_else(|| bad(\"has an array with too many values\"))?,", "            ARRAY | OBJECT => todo = todo.checked_add(b.vint()? / 2).ok_or_else(|| bad(\"has an array with too many values\"))?,"),
        (STORE, "        ARRAY | OBJECT => {\n            let n = b.vint()?;\n            skip_values(b, n)?;", "        ARRAY | OBJECT => {\n            let n = b.vint()? / 2;\n            skip_values(b, n)?;")]),
    (23, "a scan lets go of the scan lock before it lets go of its workspace (two scans hold blocks at once)", ["turns"], [
        (SCAN, "            let _turn = self.state.turn(); // ONE scan in work in the store; let go at the end of this run of texts", "            drop(self.state.turn());")]),
    (24, "the text of a span is read to its first match only (the sum of the texts read is not the reference's)", STORES, [
        (SCAN, "            match matcher.found {\n                true => Ok(()),\n                false =>", "            match matcher.found {\n                true => Err(Error::ReadOnly),\n                false =>"),
        (SCAN, "        })?;\n        if !matcher.found {\n            words.finish", "        })\n        .or_else(|e| if matcher.found { Ok(()) } else { Err(e) })?;\n        if !matcher.found {\n            words.finish")]),
    (25, "a stitch across a seam missed: the words before the last word of a window are made from the bytes before it alone (a pair of Thai or Korean loses the character it shares with the last pair). The first build had this bug", ["words", "matcher"], [
        (SCAN, "                        out(rest, position, stub, *base);", "                        out(&rest[..start], usize::MAX, stub, *base);")]),
    (27, "the pool has no size of its own: it keeps every block until the workspace is full (found on the real store `small`: 67 MB reserved for one count)", ["budget"], [
        (OWNER, "        while self.pool.iter().map(|h| h.bytes).sum::<usize>().saturating_add(size) > POOL_BYTES && self.drop_one() {}\n", "")]),
    (28, "the lease not charged: the bits that a scorer keeps are not reserved", ["kept"], [
        (SCAN, "                while !self.lease.grow(as_bits) {\n                    if !room() {\n                        return Err(no_room(\"the matches of a segment\", as_bits, &self.ws));\n                    }\n                }", "")]),
    (26, "a reservation that is refused does not ask the pool for room (a pool that is full makes a later reservation fail, in a workspace where a smaller one answers). The first build had this bug", ["pressure"], [
        (OWNER, "                Err(e) if is_no_room(&e) && self.drop_one() => continue,", "                Err(e) if is_no_room(&e) && self.drop_one() && false => continue,")]),
]


def read(path):
    with open(os.path.join(repo, path)) as f:
        return f.read()


def write(path, text):
    with open(os.path.join(repo, path), "w") as f:
        f.write(text)


def run(name):
    cmd, more = RUNS[name]
    p = subprocess.run(cmd, cwd=repo, env=dict(env, **more), capture_output=True, text=True)
    text = p.stdout + p.stderr
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    at = re.findall(r"panicked at ([^\n]+)\n([^\n]*)", text)
    built = "error: could not compile" not in text and "error[E" not in text
    return p.returncode, failed, [f"{a}: {b[:300]}" for a, b in at[:2]], built, text


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
bugs = [b for b in BUGS if not only or b[0] in only]
for n, _, _, edits in bugs:
    for path, code, _ in edits:
        assert read(path).count(code) == 1, f"bug {n}: its code is in {path} {read(path).count(code)} times"
if os.environ.get("CHECK"):
    print(f"{len(bugs)} bugs: every code is in its file once")
    sys.exit(0)
head = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
if not os.environ.get("NO_BASE"):
    for name in sorted({r for b in bugs for r in b[2]}):
        code, failed, _, built, text = run(name)
        assert code == 0 and built, f"the unchanged code fails the run {name}: {failed}\n{text[-3000:]}"
        print(f"the unchanged code passes the run {name}", flush=True)
with open(out, "a") as o:
    for n, what, runs, edits in bugs:
        before = {path: read(path) for path, _, _ in edits}
        try:
            for path, code, planted in edits:
                write(path, read(path).replace(code, planted, 1))
            caught_by, failed_at, not_built, passed = {}, [], [], []
            for name in runs:
                code, failed, at, built, text = run(name)
                if not built:
                    not_built.append(name)
                    break
                elif code != 0:
                    caught_by[name] = failed
                    failed_at += at
                    break  # the runs after the first one that catches are not run
                passed.append(name)
        finally:
            for path, text in before.items():
                write(path, text)
        row = {"step": "gate 6 step 4: the streaming scan", "n": n, "bug": what, "edits": [{"file": p, "code": c, "planted": q} for p, c, q in edits], "runs": runs,
               "caught": bool(caught_by) and not not_built, "caught_by": caught_by, "runs_that_passed_before": passed, "failed_at": failed_at[:3], "not_built": not_built, "code_at": head}
        o.write(json.dumps(row) + "\n")
        o.flush()
        print(f"bug {n}: {'CAUGHT by ' + ', '.join(caught_by) if row['caught'] else 'NOT CAUGHT' if not not_built else 'DID NOT BUILD in ' + ', '.join(not_built)}: {what}", flush=True)
