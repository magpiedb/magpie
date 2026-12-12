"""Run under slot.sh nice -n 10 in a private checkout. Only this run may build here.

Compile all fault branches once. A separate test process enables exactly one.
Restore only the bytes we changed, even when a test fails. Rebuild before reuse.
"""
import os
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[2]
os.chdir(root)
store = Path("crates/core/src/store.rs")
known = store.with_suffix("") / "known.rs"
names = {
    "numbers": ("--test", "trace_numbers"),
    "counts": ("--test", "lookup_counts"),
    "rate": ("--test", "trace_lookups"),
    "unit": ("--lib",),
}
growth = "every_id_returns_after_growth_and_a_cold_start"
recover = "repair_finds_an_orphan_on_spans_and_a_late_write_finds_the_repaired_summary"
small = "the_trace_number_lookups_are_counted"
rate = "new_ids_skip_at_least_nine_in_ten_probes_at_each_segment_count"
unit = "store::known::tests::"
# one edit per site, except where two faults use the same site
edits = [
    (store, "self.known.remember(trace_id);",
     'if !fault("forget-add") { self.known.remember(trace_id); }'),
    (known, "for seg in s.segment_readers() {",
     'for seg in s.segment_readers().iter().take(if fault("one-segment") { 1 } else { usize::MAX }) {'),
    (known, "bloom.hash.hash_one(stream.key()), MAX_BLOCKS",
     'bloom.hash.hash_one(stream.key()) ^ if fault("wrong-hash") { u64::MAX } else { 0 }, '
     'if std::env::var_os("MAGPIE_LOOKUP_TINY").is_some() { 1 } else { MAX_BLOCKS }'),
    (known, "*self = Self::Exact;\n                        return Ok(());",
     'println!("seed hit capacity"); *self = if fault("publish-prefix") { Self::Ready(bloom) } '
     'else { Self::Exact }; return Ok(());'),
    (known, "self.layers.iter().any(",
     'self.layers.iter().rev().take(if fault("last-layer") { 1 } else { usize::MAX }).any('),
    (store, "!found.contains_key(*id) && self.pending[*id].stale",
     '!found.contains_key(*id) && self.pending[*id].stale && !fault("no-orphans")'),
    (store, ".filter(|id| self.known.possible(id))",
     '.filter(|id| fault("all-positive") || self.known.possible(id))'),
    (known, "if b.used as u64 > 2 * docs {",
     'if fault("rescan") || (!fault("never-shrink") && b.used as u64 > 2 * docs) {'),
    (known, "if !b.contains(hash) && !b.insert(hash, MAX_BLOCKS) {",
     'if (fault("grow-on-repeat") || !b.contains(hash)) && !b.insert(hash, MAX_BLOCKS) && !fault("ignore-cap") {'),
    (store, "testing::add_count(32, probes);",
     'testing::add_count(32, if fault("hide-probes") { 0 } else { probes });'),
    (store, "testing::add_count(33, hits);",
     'testing::add_count(33, if fault("hide-hits") { 0 } else { hits });'),
]
cases = [
    ("forget-add", "numbers", growth),
    ("one-segment", "counts", small),
    ("publish-prefix", "numbers", growth),
    ("wrong-hash", "counts", small),
    ("last-layer", "unit", unit + "growth_keeps_every_bit_and_stops_at_the_budget"),
    ("no-orphans", "numbers", recover),
    ("all-positive", "rate", rate),
    ("rescan", "counts", small),
    ("never-shrink", "counts", small),
    ("grow-on-repeat", "unit", unit + "repeated_summaries_do_not_grow_the_filter"),
    ("ignore-cap", "unit", unit + "a_full_filter_falls_back_for_old_and_new_ids"),
    ("hide-probes", "counts", small),
    ("hide-hits", "counts", small),
]

def run(bug, group, test, tiny=False):
    env = dict(os.environ, MAGPIE_LOOKUP_PLANT=bug)
    env.pop("MAGPIE_LOOKUP_TINY", None)
    if tiny or bug == "publish-prefix":
        env["MAGPIE_LOOKUP_TINY"] = "1"
    cmd = ["cargo", "test", "--release", "-p", "magpiedb", *names[group], test, "--", "--exact", "--show-output"]
    p = subprocess.run(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(f"{bug or 'control'} rc={p.returncode} {' '.join(cmd)}", flush=True)
    print(p.stdout, flush=True)
    if "MAGPIE_LOOKUP_TINY" in env and "seed hit capacity" not in p.stdout:
        return False
    if bug:
        return p.returncode == 101 and f"test {test} ... FAILED" in p.stdout and "panicked at" in p.stdout
    return p.returncode == 0 and f"test {test} ... ok" in p.stdout

old = {path: path.read_text() for path in [known, store]}
new = old.copy()
for path, a, b in edits:
    assert new[path].count(a) == 1, a
    new[path] = new[path].replace(a, b)
for path in new:
    new[path] += '\nfn fault(name: &str) -> bool { std::env::var("MAGPIE_LOOKUP_PLANT").as_deref() == Ok(name) }\n'
assert Path(os.environ["CARGO_TARGET_DIR"]).resolve().is_relative_to(root)
subprocess.run(["git", "diff", "--exit-code", "HEAD", "--", *old], check=True)
try:
    for path in new:
        path.write_text(new[path])
    for group, test in dict.fromkeys((g, t) for _, g, t in cases):
        if not run("", group, test):
            sys.exit(f"control failed: {test}")
    if not run("", "numbers", growth, tiny=True):
        sys.exit("one-block control failed")
    caught = [(bug, test, run(bug, group, test)) for bug, group, test in cases]
    for bug, test, ok in caught:
        print("CAUGHT" if ok else "GAP", bug, test)
    if not all(ok for _, _, ok in caught):
        sys.exit("at least one fault lacks a witness")
finally:
    for path in new:
        if path.read_text() == new[path]:
            path.write_text(old[path])
    assert all(path.read_text() == old[path] for path in old)
