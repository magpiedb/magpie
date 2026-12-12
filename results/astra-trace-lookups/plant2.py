#!/usr/bin/env python3
"""Plants one bug at a time in the filter and its build (D531 to D534, crates/core/src/store/known.rs and its call in
crates/core/src/store.rs) and runs the tests that must catch it:

    python3 -I results/astra-trace-lookups/plant2.py <scratch worktree>

The worktree is changed and put back: never give the one you work in. SLOT=<command> puts a wrapper before each cargo.
The last line counts the bugs that no test found.
"""
import os
import pathlib
import subprocess
import sys

W = pathlib.Path(sys.argv[1]).resolve()
KNOWN = "crates/core/src/store/known.rs"
STORE = "crates/core/src/store.rs"
good = {f: (W / f).read_text() for f in (KNOWN, STORE)}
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
    ("a stopped build or one with no room is a filter", "max_blocks) || (seen % 4096 == 0 && stop.load(Relaxed)) {\n                return Ok(None);", "max_blocks) || (seen % 4096 == 0 && stop.load(Relaxed)) {\n                return Ok(Some(bloom));"),
    ("the build walks the first segment only", WALK, WALK.replace("s.segment_readers()", "s.segment_readers().iter().take(1)")),
    ("a build that failed leaves the ids since then as the filter", "Ok(None) | Err(mpsc::TryRecvError::Disconnected) => *self = Self::Exact,", "Ok(None) | Err(mpsc::TryRecvError::Disconnected) => *self = Self::Ready(std::mem::take(&mut b.since)),"),
    ("a dropped build does not wait for its thread", "let _ = t.join(); // a panic", "drop(t); // a panic"),
    ("an orphan is looked for only when the filter knows it", "let orphans: Vec<&str> = unknown.iter()", "let orphans: Vec<&str> = possible.iter()"),
    ("no id of a new summary is remembered", "self.known.remember(trace_id);", ""),
]
missed = 0
try:
    for name, a, b in P:
        at = [f for f in good if a and a in good[f]]
        assert name == "none" or len(at) == 1 and good[at[0]].count(a) == 1, (name, at)
        for f in good:
            (W / f).write_text(good[f].replace(a, b) if f in at else good[f])
        r = subprocess.run(
            os.environ.get("SLOT", "").split()
            + ["cargo", "test", "--release", "-p", "magpiedb", "--no-fail-fast", "--lib", "--test", "lookup_counts", "--test", "trace_numbers"]
            + ["--", "known::", "the_trace_number", "number", "every_id", "repair_"],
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
    for f in good:
        (W / f).write_text(good[f])
print(f"{len(P) - 1} bugs planted, {missed} not found")
