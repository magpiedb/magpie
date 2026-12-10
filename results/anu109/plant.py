# Planted bugs of step search (ANU-109): each changes one rule of crates/core/src/steps.rs; the tests of
# tests/steps.rs must fail for each. Run from the repo root: python3 results/anu109/plant.py <out.jsonl>. Restores the
# file from HEAD after each bug.
import json, subprocess, sys, re, hashlib
P = 'crates/core/src/steps.rs'
orig = subprocess.run(['git', 'show', 'HEAD:' + P], capture_output=True, text=True, check=True).stdout
assert open(P).read() == orig, 'steps.rs differs from HEAD: commit first'
BUGS = [
    ('control_unchanged', 'Rel::After => start >= astart,', 'Rel::After => start >= astart,'),
    ('ties_after', 'Rel::After => start >= astart,', 'Rel::After => start > astart,'),
    ('same_span_allowed', 'if span == aspan {', 'if span == aspan && false {'),
    ('no_distinct_plain_steps', 'self.t.rows[*k][self.bound[*k]].span == span)', 'self.t.rows[*k][self.bound[*k]].span == span && false)'),
    ('child_is_descendant', 'Rel::ChildOf => self.t.parents_of(span).contains(&aspan),', 'Rel::ChildOf => self.reaches(span, aspan)?,'),
    ('count_rows_not_spans', 'if !spans.contains(&span) && self.holds(i, ri)? {', 'if self.holds(i, ri)? {'),
    ('memo_ignores_blocked', 'if outer & !self.p.frontier_mask[i] == 0 {', 'if true {'),
    ('no_default_after', 'mine.push((Rel::After, k));', 'let _ = k;'),
    ('same_none_is_same', 'vals[*f] != NONE && vals[*f] == avals[*f]', 'vals[*f] == avals[*f]'),
    ('order_without_span_id', 'a.start.cmp(&b.start).then(a.span.cmp(&b.span))', 'a.start.cmp(&b.start)'),
    ('before_window_strict', 'rows.partition_point(|r| r.start <= at)', 'rows.partition_point(|r| r.start < at)'),
    ('descendant_one_hop', 'if self.seen[parent as usize] != mark {', 'if false {'),
    ('first_copy_parent_only', 'parents[num(child) as usize].push(num(parent));', 'if parents[num(child) as usize].is_empty() { parents[num(child) as usize].push(num(parent)); }'),
    ('narrow_count_min0', 'Some(r) if r.min.unwrap_or(0) >= 1 =>', 'Some(r) if r.min.unwrap_or(0) >= 0 =>'),
    ('narrow_linked_none', 'Some(r) if r.max == Some(0) && p.links[i].is_empty() =>', 'Some(r) if r.max == Some(0) =>'),
]
env = dict(__import__('os').environ, CARGO_BUILD_JOBS='4', SDKROOT='/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk')
out = open(sys.argv[1], 'w')
try:
    for name, old, new in BUGS:
        assert orig.count(old) == 1, (name, orig.count(old))
        open(P, 'w').write(orig.replace(old, new))
        r = subprocess.run(['nice', '-n', '15', 'cargo', 'test', '--release', '-p', 'magpiedb', '--test', 'steps', '--', '--test-threads=2'], capture_output=True, text=True, env=env)
        failed = re.findall(r'^test (\S+) \.\.\. FAILED', r.stdout, re.M)
        built = 'Running tests/steps.rs' in r.stderr
        rec = {'bug': name, 'exit': r.returncode, 'built': built, 'failed_tests': failed}
        out.write(json.dumps(rec) + '\n'); out.flush()
finally:
    open(P, 'w').write(orig)
assert hashlib.sha256(open(P).read().encode()).hexdigest() == hashlib.sha256(orig.encode()).hexdigest()
print('restored')
