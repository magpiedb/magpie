#!/usr/bin/env python3
"""The planted bugs of stage 2 (packed index files, crates/core/src/packed.rs, D-s2-1 to D-s2-8).

Usage: [PLANT_ONLY=<bug>,...] plant.py <scratch checkout> <out.jsonl>

The scratch checkout holds the code of the branch (a worktree of its own, with its own target folder). For each bug:
change one place (the text must be there exactly as many times as said), run the tests, take the status from the
test command itself, put the file back. A bug is CAUGHT when a test failed (not when the build failed: that is an
error of the plant). A control run with no bug must pass first. Every cargo command: nice 15, 4 build jobs, 2 test
threads. Output: one JSON line per bug, and the failed tests by name.
"""
import json
import os
import re
import subprocess
import sys
import time

SCRATCH, OUT = sys.argv[1], sys.argv[2]
PK = "crates/core/src/packed.rs"
ST = "crates/core/src/store.rs"
LIB = "crates/core/src/lib.rs"

BUGS = [
    ("writer-block-edge", "the writer ends a block one byte early (blocks of 16,383 bytes)", PK,
     "            if self.block.len() == self.bsize {", "            if self.block.len() >= self.bsize - 1 {", 1),
    ("reader-block-edge", "the reader takes the block of the end of a read without the -1 (off by one at an edge)", PK,
     "let (first, last) = (r.start >> self.shift, (r.end - 1) >> self.shift);", "let (first, last) = (r.start >> self.shift, r.end >> self.shift);", 1),
    ("writer-flag-swap", "the writer marks a zstd block raw and a raw block zstd", PK,
     "let (kind, stored) = if zipped { (ZSTD, &self.zbuf[..]) } else { (RAW, &self.block[..]) };",
     "let (kind, stored) = if zipped { (RAW, &self.zbuf[..]) } else { (ZSTD, &self.block[..]) };", 1),
    ("reader-flag-swap", "the reader takes a raw block for a zstd block", PK,
     "                RAW if stored as usize == len => false,", "                RAW if stored as usize == len => true,", 1),
    ("no-crc-zstd", "the checksum of an unpacked zstd block is not checked", PK,
     "        if crc32fast::hash(&out) != e.crc {", "        if false && crc32fast::hash(&out) != e.crc {", 1),
    ("no-crc-raw", "the checksum of a raw block is not checked", PK,
     "            if crc32fast::hash(&run[at..at + e.stored as usize]) != e.crc {", "            if false && crc32fast::hash(&run[at..at + e.stored as usize]) != e.crc {", 1),
    ("raw-trusted-after-first-checks", "raw blocks are checked by the first reads only, then trusted (the first code: one bit per block)", PK,
     "            if crc32fast::hash(&run[at..at + e.stored as usize]) != e.crc {", "            if self.cache.raw_checked.load(Relaxed) < 3 && crc32fast::hash(&run[at..at + e.stored as usize]) != e.crc {", 1),
    ("no-tail-crc", "the checksum of the tail is not checked", PK,
     "        if crc32fast::hash(&tail[..40]) != u32_at(tail, 40) {", "        if false && crc32fast::hash(&tail[..40]) != u32_at(tail, 40) {", 1),
    ("no-table-crc", "the checksum of the table is not checked", PK,
     "        if crc32fast::hash(&table) != table_crc {", "        if false && crc32fast::hash(&table) != table_crc {", 1),
    ("no-head-magic", "the magic of the head is not checked", PK,
     "        if &head[..8] != HEAD_MAGIC ||", "        if false && &head[..8] != HEAD_MAGIC ||", 1),
    ("head-slice", "the first read of block 0 gives the bytes from the head on, not from the block on", PK,
     "        Ok(b.slice(from..to))", "        Ok(b.slice(0..to - from))", 1),
    ("cache-other-block", "the cache gives another block of the same file (key of block i / 2)", PK,
     "        let key = (self.id, i as u32);", "        let key = (self.id, (i / 2) as u32);", 1),
    ("cache-other-file", "the cache gives the block of another file (key without the file)", PK,
     "        let key = (self.id, i as u32);", "        let key = (0, i as u32);", 1),
    ("budget-not-charged", "the cache does not count the bytes of a block it keeps", PK,
     "        l.bytes += bytes.len();", "        l.bytes += 0;", 1),
    ("long-reads-kept", "a read longer than a quarter of the cache keeps its blocks", PK,
     "        len <= self.budget / 4", "        true", 1),
    ("closed-file-kept", "the blocks of a closed file stay in the cache", PK,
     "        self.cache.forget(self.id);", "        let _ = self.id;", 1),
    ("flush-ends-block", "a flush of the writer ends the block being filled", PK,
     "        self.check()?;\n        self.out.flush()", "        self.check()?;\n        self.seal()?;\n        self.out.flush()", 1),
    ("pays-rule-off", "a block is zstd even when zstd makes it longer", PK,
     ".is_ok_and(|n| n + PAYS < self.block.len());", ".is_ok_and(|n| n <= self.block.len() + 64);", 1),
    ("stale-reopen", "an open of a name gives the file opened before, whatever its length and tail", PK,
     "            if f.stored_len == n && f.tail[..] == tail[..] {", "            if true {", 1),
    ("raw-run-offset", "a read over raw blocks only starts one byte late", PK,
     "return Ok(run.slice(r.start - at(first)..r.end - at(first)));", "return Ok(run.slice(r.start + 1 - at(first)..r.end + 1 - at(first)));", 1),
    ("positions-not-packed", "the positions files are not packed", PK,
     'Some("idx" | "pos"))', 'Some("idx"))', 1),
    ("writer-bypasses", "the writer opens and makes its indexes without the packed folder (new segments, merges, replay)", ST,
     "Packed::new(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?.telling(commits, i), packed)",
     "IndexDir::open(dir).map_err(tantivy::TantivyError::from)?.telling(commits, i)", 2),
    ("tool-merge-bypasses", "internals::open_index (the merge of a tool) opens the folder without the packed folder", LIB,
     "let index = tantivy::Index::open(crate::packed::Packed::new(folder, &crate::packed::Cache::new(crate::packed::CACHE_BYTES)))?;",
     "let index = tantivy::Index::open(folder)?;", 1),
    ("disk-bytes-logical", "disk_bytes of open_on counts packed files by their logical length", ST,
     "self.dirs[i].inner.stored_len(f).ok()).map(|n| n as u64)", "self.dirs[i].inner.get_file_handle(f).ok()).map(|h| h.len() as u64)", 1),
    ("merge-reads-kept", "the reads of a merge thread keep their blocks in the cache", PK,
     'std::thread::current().name().is_some_and(|n| n.starts_with("merge_thread_"))', 'false && std::thread::current().name().is_some_and(|n| n.starts_with("merge_thread_"))', 1),
    ("no-last-block", "a thread does not keep the last block it unpacked and did not keep (a merge unpacks a block once per list)", PK,
     "        if !keep {\n            if let Some(b) = LAST.with(", "        if false {\n            if let Some(b) = LAST.with(", 1),
    ("one-last-block", "a thread keeps one last block for all files, not one per file (a merge reads two files in turn)", PK,
     "                l.retain(|(k, _)| k.0 != key.0);", "                l.clear();", 1),
    ("level-not-stored", "the writer stores level 0 in the tail, not its level", PK,
     "        tail.extend_from_slice(&self.level.to_le_bytes());", "        tail.extend_from_slice(&0i32.to_le_bytes());", 1),
    ("open-index-no-door", "internals::open_index asks no door (the first code)", LIB,
     "if let crate::door::Look::Empty = crate::door::look(root, false)? {", "if let crate::door::Look::Empty = crate::door::Look::Store {", 1),
    ("open-index-door-of-traces", "internals::open_index asks the door of the folder it is given, also of traces/ (not of the store folder)", LIB,
     "Some(up) if dir.file_name().is_some_and(|n| n == crate::store::TRACES_DIR) && up.join(crate::door::RECORD).exists() => up,", "Some(up) if dir.file_name().is_some_and(|n| n == crate::store::TRACES_DIR) && up.join(crate::door::RECORD).exists() => dir,", 1),
    ("schema-not-bumped", "the compatibility number stays 13: the door takes a store of schema 13 (plain files)", "crates/core/src/span.rs",
     "pub(crate) const SCHEMA_VERSION: u32 = 14;", "pub(crate) const SCHEMA_VERSION: u32 = 13;", 1),
    ("unpack-length-unchecked", "the length of an unpacked zstd block is not checked (the block checksum still is)", PK,
     "            Ok(n) if n == len && out.len() == len => {}", "            Ok(_) => {}", 1),
]

# PLANT_ONLY=<bug>,<bug>: only these (a second run after a change of the code they touch).
if os.environ.get("PLANT_ONLY"):
    only = os.environ["PLANT_ONLY"].split(",")
    BUGS = [b for b in BUGS if b[0] in only]
    assert len(BUGS) == len(only), "PLANT_ONLY names a bug that is not in the list"

ENV = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4",
           CARGO_TARGET_DIR=os.path.join(SCRATCH, "target"))
# Every step through the shared slot wrapper of the laptop (at most a few heavy jobs at once, started under a load limit).
SLOT = os.path.expanduser("~/magpie-work-notes/slot.sh")
ENV.update(MAGPIE_SLOTS="5", MAGPIE_LOADMAX="60")
TESTS = [SLOT, "nice", "-n", "15", "cargo", "test", "--release", "--no-fail-fast", "-p", "magpiedb", "--lib", "--test", "packed", "--test", "fixtures", "--", "--test-threads=2"]


LIMIT = 3600  # seconds for one build and run (with the wait for a slot); a planted bug that makes a loop never ends by itself


def run():
    t = time.time()
    p = subprocess.Popen(TESTS, cwd=SCRATCH, env=ENV, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        out, _ = p.communicate(timeout=LIMIT)
        rc = p.returncode
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, 15)  # the whole group of this run, and only it
        out, _ = p.communicate()
        rc = "timeout"
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)))
    built = "error[E" not in out and "could not compile" not in out
    return rc, failed, built, round(time.time() - t), out


rc, failed, built, secs, out = run()
if rc != 0:
    sys.stderr.write(out[-4000:])
    sys.exit(f"the control run (no bug) failed: rc={rc} failed={failed}")
with open(OUT, "w") as f:
    f.write(json.dumps({"bug": "control", "what": "no bug", "rc": rc, "seconds": secs}) + "\n")
caught = 0
for (bug, what, path, old, new, count) in BUGS:
    full = os.path.join(SCRATCH, path)
    text = open(full).read()
    if text.count(old) != count:
        sys.exit(f"{bug}: the text is there {text.count(old)} times, not {count}")
    open(full, "w").write(text.replace(old, new))
    try:
        rc, failed, built, secs, out = run()
    finally:
        open(full, "w").write(text)
    if not built:
        sys.stderr.write(out[-3000:])
        sys.exit(f"{bug}: the build failed: an error of the plant, not a catch")
    hit = rc != 0 and rc != "timeout" and bool(failed)
    caught += hit
    line = {"bug": bug, "what": what, "file": path, "caught": hit, "rc": rc, "failed_tests": failed, "seconds": secs}
    with open(OUT, "a") as f:
        f.write(json.dumps(line) + "\n")
    print(f"{bug}: {'CAUGHT' if hit else 'NOT CAUGHT'} rc={rc} {failed}", flush=True)
print(f"caught {caught} of {len(BUGS)}")
