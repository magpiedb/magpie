#!/usr/bin/env python3
"""ANU-80 (a cheaper record of the write log: the bytes of a record in blocks of at most 1 MiB, `wal::Bytes`).
Plants one bug at a time, runs the tests, puts the file back. A bug is one or more edits: each replaces `code` with
`planted` in `file`. The unchanged code must pass first, and again at the end.
Usage: plant.py <repo> <out.jsonl>   (ONLY=3,5 for some of the bugs)
Nothing else may build in the checkout while it runs. About 1.5 minutes for each bug. To stop it: an interrupt
(kill -INT) to the Python process; it then puts the file back."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH", "MAGPIE_TESTING_RECORD_BLOCK"]:
    env.pop(name, None)
RUNS = [
    ("unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "wal::"]),
    ("record_memory", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "record_memory"]),
    ("references", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "references"]),
    # In a build with the test feature `test-record-blocks`, two seeds in five have blocks of 64 or 700 bytes
    # (`record_block` in tests/model.rs): seed 1 has 64, seed 3 has 700. One seed each (MODEL_SEED), not the 32 of
    # `model_small`: on a busy disk the whole test took 4 minutes for each bug. (Bugs 1 to 3 were run with the whole
    # `model_small` before that, in a build where the size worked without the feature; their rows say so.)
    ("model_seed_1", ["cargo", "test", "--release", "-p", "magpiedb", "--features", "test-record-blocks", "--test", "model", "model_small"], {"MODEL_SEED": "1"}),
    ("model_seed_3", ["cargo", "test", "--release", "-p", "magpiedb", "--features", "test-record-blocks", "--test", "model", "model_small"], {"MODEL_SEED": "3"}),
]
WAL, STORE = "crates/core/src/wal.rs", "crates/core/src/store.rs"
SEAL = "                let full = std::mem::replace(&mut self.last, Vec::with_capacity(self.block));"
CAPACITY = "                let capacity = (self.last.capacity() * 2).max(self.last.len() + take).min(self.block);"

BUGS = [
    ("the fix taken out: a record is one buffer that grows by doubling (a block has no size limit)", [
        (WAL, "        let block = match testing::record_block() {\n            0 => BLOCK,", "        let block = match testing::record_block() {\n            0 => usize::MAX,")]),
    ("a block after the first one starts empty and grows by doubling: it is copied as it grows", [
        (WAL, SEAL, "                let full = std::mem::take(&mut self.last);")]),
    ("the first block grows past the block size", [
        (WAL, CAPACITY, "                let capacity = (self.last.capacity() * 2).max(self.last.len() + take);")]),
    ("a record of a few bytes asks for a whole block at once", [
        (WAL, "        Bytes { full: Vec::new(), last: Vec::new(), len: 0, block }", "        Bytes { full: Vec::new(), last: Vec::with_capacity(block.min(BLOCK)), len: 0, block }")]),
    ("a byte is lost at the edge of two blocks", [
        (WAL, "            bytes = &bytes[take..];", "            bytes = &bytes[(take + usize::from(!self.full.is_empty())).min(bytes.len())..];")]),
    ("the append writes the first block of a record only", [
        (WAL, "                buf.blocks().try_for_each(|block| (&*self.file).write_all(block))", "                buf.blocks().take(1).try_for_each(|block| (&*self.file).write_all(block))")]),
    ("the append writes the last block first", [
        (WAL, "                buf.blocks().try_for_each(|block| (&*self.file).write_all(block))", "                buf.blocks().rev().try_for_each(|block| (&*self.file).write_all(block))"),
        (WAL, "    fn blocks(&self) -> impl Iterator<Item = &[u8]> {", "    fn blocks(&self) -> impl DoubleEndedIterator<Item = &[u8]> {")]),
    ("the place of the next record counts the last block of this record only", [
        (WAL, "            self.current_len += buf.len() as u64;", "            self.current_len += buf.blocks().last().map_or(0, <[u8]>::len) as u64;")]),
    ("the checksum of a span that lies over the edge of two blocks leaves out its bytes in the later blocks", [
        (WAL, "        for (i, bytes) in self.blocks().enumerate().skip(block) {", "        for (i, bytes) in self.blocks().enumerate().skip(block).take(1) {")]),
    ("the checksum starts at the place of the mark in every block, not only in the block of the mark", [
        (WAL, "            hasher.update(&bytes[if i == block { at } else { 0 }..]);", "            hasher.update(&bytes[at.min(bytes.len())..]);")]),
    ("the header (the length, the checksum, the number) is written into the last block of a record", [
        (WAL, "        &mut self.full.first_mut().unwrap_or(&mut self.last)[..HEADER]", "        let n = HEADER.min(self.last.len());\n        &mut self.last[..n]")]),
    ("the length in the header is the length of the last block", [
        (WAL, "        let (len, crc) = (record_len(buf.len() - HEADER)?, buf.crc_from((0, HEADER)));",
         "        let (len, crc) = (record_len(buf.blocks().last().map_or(0, <[u8]>::len).max(HEADER) - HEADER)?, buf.crc_from((0, HEADER)));")]),
    ("the place of a span in its record counts from the start of its block", [
        (WAL, "                    let (at, mark) = (buf.len(), buf.mark());", "                    let (at, mark) = (buf.mark().1, buf.mark());")]),
    ("the test switch of the block size does nothing (so the model test has no record of many blocks)", [
        (WAL, "            n => n.max(HEADER), // the header of a record is in its first block", "            _ => BLOCK,")]),
    # The review of ANU-80 (findings 1 and 4).
    ("the size of the blocks is set in an ordinary build too (the gate of the test feature taken out)", [
        (STORE, "        if RECORD_BLOCK_SWITCH {\n            RECORD_BLOCK.get()", "        if true {\n            RECORD_BLOCK.get()")]),
    ("`testing::FAIL_APPEND` writes half of the first block only (the hook before the review): no test of an append that fails after whole blocks", [
        (WAL, "                let res = whole.iter().try_for_each(|block| (&*self.file).write_all(block)).and_then(|()| (&*self.file).write_all(&last[..last.len() / 2]));",
         "                let res = (&*self.file).write_all(&blocks[0][..blocks[0].len() / 2]);\n                let _ = (last, whole);")]),
]


def run():
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd, *more in RUNS:
        p = subprocess.Popen(cmd, cwd=repo, env=dict(env, **(more[0] if more else {})), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
        try:
            text, _ = p.communicate(timeout=900)
        except KeyboardInterrupt:
            os.killpg(p.pid, signal.SIGKILL)
            raise
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)  # this run and its test process only
            p.communicate()
            res[name] = ["(the run did not end in 15 minutes: a test hangs)"]
            continue
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        assert (p.returncode == 0) == (not failed), f"{name}: exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
head = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
base, err = run()
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = []
for n, (bug, edits) in enumerate(BUGS, 1):
    if only and n not in only:
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    try:
        for file, src in after.items():
            open(os.path.join(repo, file), "w").write(src)
        res, err = run()
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "ANU-80", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed], "code_at": head + " and the working tree"})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(row) + "\n" for row in rows)
again, _ = run()
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
