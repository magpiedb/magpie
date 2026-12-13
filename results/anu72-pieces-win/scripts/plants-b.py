# planted bugs of F-W-2: each must make its test fail. Runs on the build machine in a scratch copy of the source.
import subprocess,sys,time  # (nothing here needs the build machine: run it in a copy of the repository)
C='crates/core/src/'
core=lambda t: f'cargo test --release -p magpiedb {t}'
S=core('--lib seen::')
P=[
('any-repeat-cuts',C+'seen.rs','repeated >= REPEATED.max(len / REPEATED_PART)','repeated >= 256.max(len / REPEATED_PART)',S),
('no-part-of-the-text',C+'seen.rs','repeated >= REPEATED.max(len / REPEATED_PART)','repeated >= REPEATED',S),
('the-hour-is-not-in-the-key',C+'seen.rs','self.keys.hash_one((s.trace_id.as_str(), hour))','self.keys.hash_one(s.trace_id.as_str())',S),
('a-text-repeats-itself',C+'seen.rs','let other = e.who != me.who;','let other = found.is_some();',S),
('later-texts-of-the-write-not-asked',C+'seen.rs','(cuts == 1 || !enough(later().sum(), text.len()))','true',S),
('every-end-is-seen',C+'seen.rs','self.len() > 0 && before(self.at, text)','self.len() > 0 || before(self.at, text)',S),
('a-used-end-is-replaced',C+'seen.rs','if !same && !e.end.used() {','if !same {',S),
('an-end-is-never-marked-as-used',C+'seen.rs','End { len: end.len | USED, ..end }','end',S),
('the-first-number-is-forgotten',C+'seen.rs','at: was.unwrap_or_else(|| self.next()),','at: self.next(),',S),
('a-cut-text-is-forgotten',C+'seen.rs','|| was.is_some();',';',S),
('what-only-one-sees-is-taken-over',C+'seen.rs','its && !mine && at + end.len() == to {','its && !mine && false {',S),
('what-the-other-did-not-see-is-taken-over',C+'seen.rs','if mine && !its && self.has_end(before_it, end, b, at, &mut lost).is_some() ||','if',S),
('ends-of-another-hour-taken-over',C+'seen.rs','if here { m.pieces.len() } else { m.by_content }','m.pieces.len()',S),
('ids-of-another-hour-taken-over',C+'seen.rs','            if here {\n                (from, by_content)','            if true {\n                (from, by_content)',S),
('no-limit-of-the-bytes-hashed',C+'seen.rs',' || *lost + end.len() > b.len()','',S),
('sorts-count-the-same-write',C+'seen.rs','(second && e.write != me.write)','(second)',S),
('sorts-never',C+'seen.rs','new >= SORT_BYTES / 64 && again >= new / AGAIN_PART','false && again >= new / AGAIN_PART',S),
('one-sort',C+'seen.rs','self.keys.hash_one((s.kind.as_str(), s.name.as_str(), which)) as u8','0',S),
('the-memory-has-no-limit',C+'seen.rs','self.new.len() >= ENTRIES && !self.new.contains_key(&key)','false',S),
('the-memory-is-not-in-the-limits',C+'store.rs','accounts.w().limit() + if cut { SEEN_BYTES } else { 0 }','accounts.w().limit()',core('--test bulk_pieces limits_of_the_product')),
('an-end-inside-a-word',C+'cut.rs','text.is_char_boundary(p) && self.map.inside(p).is_none() &&','text.is_char_boundary(p) &&',S),
('an-end-after-a-backslash',C+'cut.rs',"text.as_bytes()[p - 1] != b'\\\\' && self.map.count(s, p) >= MIN_POSITIONS",'self.map.count(s, p) >= MIN_POSITIONS',core('--lib cut::')),
('an-end-with-too-few-words',C+'cut.rs'," && self.map.count(s, p) >= MIN_POSITIONS\n    }",'\n    }',core('--lib cut::')),
]
only=sys.argv[1:]
for name,f,a,b,cmd in P:
    if only and not any(o in name for o in only): continue
    s=open(f).read()
    if s.count(a)!=1: print(f'{name}: THE PLACE IS THERE {s.count(a)} TIMES',flush=True); continue
    open(f,'w').write(s.replace(a,b))
    try:
        t=time.time()
        failed=[]
        for c in cmd.split(' ; '):
            r=subprocess.run(c+(' -- --test-threads=8 2>&1'),shell=True,capture_output=True,text=True)
            failed+=[l.split()[1] for l in r.stdout.splitlines() if l.startswith('test ') and l.endswith('FAILED')]
            if 'error: could not compile' in r.stdout or 'error[' in r.stdout: failed=['DOES NOT COMPILE']; print(r.stdout[-1500:]); break
        print(f"{name}: {'seen by '+', '.join(failed) if failed else 'NOT SEEN'} ({time.time()-t:.0f} s)",flush=True)
    finally: open(f,'w').write(s)
