# Planted bugs of the range cache: each mutation is applied to the module in the scratch worktree, the contract tests
# run, and the expected tests must FAIL; then the module is restored and every test must pass.
# usage: python3 plant.py <stub|cargo>  (stub: rustc with a stand-in OwnedBytes; cargo: the real test build)
import subprocess, sys, json, os
MODE = sys.argv[1]
ROOT = '/tmp/t-ranges/plant'
MOD = ROOT + '/crates/core/src/disk_ranges.rs'
TEST = ROOT + '/crates/core/tests/disk_ranges.rs'
ORIG = open(MOD).read()
M = [
 ("M1 key: every open gets the same FileId (a name-only key)", "rule 1",
  "FileId(NEXT_FILE.fetch_add(1, Ordering::Relaxed))", "FileId(7)",
  ["files_are_told_apart_by_their_id"]),
 ("M2 PLANTED overlap served from the wrong range: the range that reaches the read's end, sliced from its own start", "rule 2",
  """        let (&s, slot) = files.get_mut(&file)?.done.range_mut(..=r.start).next_back()?;
        if slot.end < r.end {
            return None;
        }
        *tick += 1;
        slot.tick = *tick;
        Some((s, slot.bytes.clone()))""",
  """        let (&s, slot) = files.get_mut(&file)?.done.range_mut(..r.end).next_back()?;
        if slot.end < r.end {
            return None;
        }
        *tick += 1;
        slot.tick = *tick;
        Some((s.min(r.start), slot.bytes.clone()))""",
  ["overlapping_ranges_are_charged_alone_and_served_right"]),
 ("M3 one copy: a larger range does not displace the ranges inside it", "rule 3",
  "while let Some(k) = ranges.done.range(start..).next().filter(|(_, s)| s.end <= end).map(|(&k, _)| k) {",
  "while let Some(k) = None::<usize> {",
  ["a_larger_range_displaces_the_ranges_inside_it"]),
 ("M4 PLANTED a lease not charged: the range's bytes are given back when the read returns (only the entry cost stays)", "rule 4",
  "        self.insert(&mut st, file, id, r.start, r.end, bytes, charge);",
  "        let mut charge = charge;\n        let entry_only = charge.split(ENTRY_COST);\n        drop(charge);\n        self.insert(&mut st, file, id, r.start, r.end, bytes, entry_only);",
  ["every_allocation_is_charged_before_it_is_made", "overlapping_ranges_are_charged_alone_and_served_right", "a_read_that_does_not_fit_is_refused"]),
 ("M5 PLANTED eviction of a leased range: eviction does not ask whether a reader holds the range", "rule 5/6",
  "if slot.held() || (n == PICK && slot.tick >= pick[PICK - 1].0) {",
  "if n == PICK && slot.tick >= pick[PICK - 1].0 {",
  ["pressure_evicts_only_ranges_that_no_reader_holds", "every_allocation_is_charged_before_it_is_made", "a_read_that_does_not_fit_is_refused"]),
 ("M6 lease: a range taken out of the index (forget, clear, displaced, cache dropped) gives its charge back while a reader holds it", "rule 5",
  "        if Arc::strong_count(&bytes) > 1 {\n            lock(&self.retired).push(Retired { bytes, _charge: charge });\n        }",
  "        let _ = (bytes, charge);",
  ["a_lease_outlives_eviction_forget_clear_and_the_cache", "a_larger_range_displaces_the_ranges_inside_it"]),
 ("M7 eviction order: the most recently used range is evicted first", "rule 6",
  "            for &(_, f, s) in &pick[..n] {",
  "            for &(_, f, s) in pick[..n].iter().rev() {",
  ["pressure_evicts_only_ranges_that_no_reader_holds", "a_large_read_evicts_many_small_ranges_oldest_first"]),
 ("M8 refusal: a read that does not fit is made anyway, with no charge", "rule 7",
  "            return Err(self.refuse(st, n, range));\n        }\n    }",
  "            return Ok(self.budget.try_charge(0).expect(\"0 fits\"));\n        }\n    }",
  ["a_read_that_does_not_fit_is_refused"]),
 ("M9 refusal: a read larger than the whole budget evicts before it is refused", "rule 7",
  "        if n > self.budget.cap {\n            return Err(self.refuse(st, n, range));\n        }",
  "",
  ["a_read_that_does_not_fit_is_refused"]),
 ("M10 one builder: a read does not wait for a builder of the same range", "rule 8",
  "let building = st.files.get(&file).is_some_and(|f| f.pending.iter().any(|p| p.start <= r.start && r.end <= p.end));",
  "let building = false;",
  ["concurrent_misses_of_one_range_build_it_once"]),
 ("M11 failed filler: its range charge is never given back", "rule 8",
  "        fill(&mut sink)?;",
  "        if let Err(e) = fill(&mut sink) {\n            std::mem::forget(charge);\n            return Err(e);\n        }",
  ["a_failed_or_panicking_filler_leaves_nothing"]),
 ("M12 whole or nothing: a short fill is shown (its unwritten bytes as they are)", "rule 9",
  "        if sink.at != len {",
  "        if sink.at > len {",
  ["a_short_or_long_fill_is_an_error"]),
]
def build_and_run(tests):
    if MODE == 'stub':
        src = open(TEST).read()
        cut = src.index("// ---------------------------------------------------------------------------------------------------------------\n// The real reads of a store")
        open('/tmp/t-ranges/stub/p.rs','w').write(src[:cut].replace('#[path = "../src/disk_ranges.rs"]', '#[path = "%s"]' % MOD))
        b = subprocess.run(['rustc','--edition','2021','--test','-O','/tmp/t-ranges/stub/p.rs','--extern','tantivy=/tmp/t-ranges/stub/libtantivy.rlib','-o','/tmp/t-ranges/stub/p-bin'], capture_output=True, text=True)
        if b.returncode: return ('build failed', b.stderr[-3000:])
        cmd = ['nice','-n','15','/tmp/t-ranges/stub/p-bin','--test-threads=2'] + (['--exact'] + tests if tests else [])
    else:
        cmd = ['nice','-n','15','env','CARGO_BUILD_JOBS=4','SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk','CARGO_TARGET_DIR=/Users/anuragojha/.t3/worktrees/magpie/t3-a67c6fe2/target','cargo','test','--release','-p','magpiedb','--test','disk_ranges','--','--test-threads=2'] + (['--exact'] + tests if tests else [])
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, cwd=ROOT, timeout=900)
    except subprocess.TimeoutExpired:
        return ('timeout', '')
    return (r.returncode, r.stdout + r.stderr)
results = []
for name, rule, old, new, expect in M:
    assert ORIG.count(old) == 1, (name, ORIG.count(old))
    open(MOD,'w').write(ORIG.replace(old, new))
    rc, out = build_and_run(expect)
    failed = [l.split()[1] for l in out.splitlines() if l.startswith('test ') and l.rstrip().endswith('FAILED')]
    why = [l for l in out.splitlines() if 'panicked at' in l or l.startswith('assertion') or ': byte ' in l or 'left:' in l or 'right:' in l or 'above the charge' in l][:6]
    ok = rc not in (0,) and all(t in failed for t in expect)
    results.append({'mutation': name, 'rule': rule, 'expected_to_fail': expect, 'failed': failed, 'caught': ok, 'rc': str(rc), 'why': why})
    open('/tmp/t-ranges/plantlogs/%s-%s.log' % (MODE, name.split()[0]),'w').write(out)
    print(('CAUGHT ' if ok else 'MISSED ') + name, failed, flush=True)
open(MOD,'w').write(ORIG)
rc, out = build_and_run([])
passed = [l for l in out.splitlines() if l.startswith('test result')]
print('restored:', rc, passed, flush=True)
results.append({'restored': True, 'rc': str(rc), 'summary': passed})
json.dump(results, open('/tmp/t-ranges/plantlogs/%s.json' % MODE,'w'), indent=1)
