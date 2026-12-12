#!/usr/bin/env python3
"""Plants one bug at a time in the background build of the filter (D534, crates/core/src/store/known.rs) and runs the
tests that must catch it:

    python3 -I results/astra-trace-lookups/plant2.py <scratch worktree>

The worktree is changed and put back: never give the one you work in. SLOT=<command> puts a wrapper before each cargo.
The last line counts the bugs that no test found.
"""
import os
import pathlib
import subprocess
import sys

W = pathlib.Path(sys.argv[1]).resolve()
F = W / "crates/core/src/store/known.rs"
good = F.read_text()
WALK = "for seg in s.segment_readers() {\n        let inv = seg.inverted_index(field)?;\n        let mut stream"
P = [
    ("none", "", ""),
    ("join forgets the ids written during the build", "self.layers.extend(other.layers);", "drop(other.layers);"),
    ("join keeps the free places of the built filter", "self.free = other.free; // an insert goes to the last layer", ""),
    ("ids written during the build are not kept", "Self::Building(b) => &mut b.since,", "Self::Building(_) => return,"),
    ("the two filters have different hashes", "hash: bloom.hash.clone(), ", "hash: RandomState::new(), "),
    ("the rule never builds", "const IDS_PER_PROBE: u64 = 8;", "const IDS_PER_PROBE: u64 = 0;"),
    ("the rule builds at the first id", "const IDS_PER_PROBE: u64 = 8;", "const IDS_PER_PROBE: u64 = 1 << 40;"),
    ("the writer always reads the ids itself", "if terms <= inline_ids {", "if terms <= inline_ids.max(u64::MAX) {"),
    ("a stopped build or one with no room is a filter", "return Ok(None);", "return Ok(Some(bloom));"),
    ("the build walks the first segment only", WALK, WALK.replace("s.segment_readers()", "s.segment_readers().iter().take(1)")),
]
missed = 0
try:
    for name, a, b in P:
        assert name == "none" or good.count(a) == 1, (name, good.count(a))
        F.write_text(good.replace(a, b) if a else good)
        r = subprocess.run(
            os.environ.get("SLOT", "").split()
            + ["cargo", "test", "--release", "-p", "magpiedb", "--no-fail-fast", "--lib", "--test", "lookup_counts", "--test", "trace_numbers"]
            + ["--", "known::", "the_trace_number", "number", "every_id"],
            cwd=W, capture_output=True, text=True)
        failed = [l for l in r.stdout.splitlines() if l.startswith("test ") and l.endswith("FAILED")]
        ran = sum(int(l.split()[3]) + int(l.split()[5]) for l in r.stdout.splitlines() if l.startswith("test result:"))
        if not ran:
            sys.exit(f"{name}: nothing ran\n{r.stderr[-800:]}")
        if name == "none":
            assert not failed, failed
        else:
            missed += not failed
        print(f"{name}: {ran} tests ran, {len(failed)} failed", *failed, sep="\n   ", flush=True)
finally:
    F.write_text(good)
print(f"{len(P) - 1} bugs planted, {missed} not found")
