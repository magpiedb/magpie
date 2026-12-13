# planted bugs: each must make its test fail. Runs on the build machine in a scratch copy of the source.
import subprocess,sys,time
C='crates/core/src/'
T='crates/tantivy/src/'
core=lambda t: f'cargo test --release -p magpiedb {t}'
bp=core('--test bulk_pieces')
P=[
('room-not-asked',C+'bulk.rs','        let Some(limits) = self.limits.filter(|_| self.on()) else { return Ok(need) };','        let Some(limits) = self.limits.filter(|_| false) else { return Ok(need) };',core('--lib the_room_of_a_large')),
('stitches-not-counted',C+'span.rs','put(1, VALUE + x.packed_bytes());','put(1, VALUE);',core('--lib the_room_of')),
('recipe-not-counted',C+'span.rs','p.o.len() + runs + p.pointers.len()','p.o.len() + p.pointers.len()',core('--lib the_room_of')),
('w-not-in-limits',C+'store.rs','let pieces = if cut || next_piece > 0 { accounts.w().limit() } else { 0 };','let pieces = 0;',bp+' limits_of_the_product'),
('cut-texts-not-in-the-queue',C+'store.rs','            bytes += c.side_bytes();\n','',core('--lib the_queue_counts')),
('delete-without-before',C+'bulk.rs','self.born.lock().unwrap().get(&seg.segment_id()).is_some_and(|group| *group > self.groups)','false',bp),
('delete-not-queued',C+'bulk.rs','        if self.queue.is_empty() {\n            return self.delete_now(w, query);','        if true {\n            return self.delete_now(w, query);',bp),
('take-out-skipped',C+'bulk.rs','        if self.docs.is_empty() {\n            return 0;','        if true {\n            return 0;',bp),
('same-pieces-no-sure-byte',C+'cut.rs','else { return 0 };\n        self.pieces.partition_point(|&(to, _)| to <= sure && to < self.end)','else { return 0 };\n        let _ = sure;\n        self.pieces.partition_point(|&(to, _)| to <= common && to < self.end)',core('--lib a_text_after')),
('same-pieces-the-last-too',C+'cut.rs','to <= sure && to < self.end)','to <= sure)',core('--lib a_text_after')),
('common-one-more',C+'cut.rs','.take_while(|(x, y)| x == y).count()','.take_while(|(x, y)| x == y).count() + 1',core('--lib cut::')),
('ids-of-another-hour',C+'span.rs','e.filter(|(e, _)| e.hour == hour)','e.filter(|_| true)',bp),
('words-of-own-pieces-in-w',C+'plan/budget.rs','                mark[id as usize] = stamp;\n            }\n        }\n        words.clear();','            }\n        }\n        words.clear();',core('--lib plan::')),
('json-no-backslash',C+'json.rs',"| less(x ^ (ONES * b'\\\\' as u64), 1);",';',core('--lib json::')),
('packed-no-position',T+'tokenizer/tokenized_string.rs','for n in [t.offset_from, t.offset_to, t.position, t.position_length]','for n in [t.offset_from, t.offset_to, t.position_length, t.position]','cargo test --release -p magpiedb-tantivy --lib token'),
('whitespace-control-signs',T+'tokenizer/whitespace_tokenizer.rs','            if bytes[at].is_ascii_whitespace() {\n                return at;\n            }\n            break;','            return at.max(1);','cargo test -p magpiedb-tantivy --lib whitespace'),
('text-of-the-plan-starts-the-load',C+'store.rs','let held = doc.held_bytes() + cuts.iter().flatten().map(|c| c.text.len()).sum::<usize>();','let held = doc.held_bytes();',bp+' starts_where'),
('room-waits-for-nothing',C+'bulk.rs','            while *running + slots > all {\n                running = pool.running.1.wait(running).unwrap();\n            }\n        }\n        Ok(need)','            let _ = (&mut running, slots, all);\n        }\n        Ok(need)',core('--lib the_room_of_a_large')),
]
only=sys.argv[1:]
for name,f,a,b,cmd in P:
    if only and not any(o in name for o in only): continue
    s=open(f).read()
    if s.count(a)!=1: print(f'{name}: THE PLACE IS THERE {s.count(a)} TIMES',flush=True); continue
    open(f,'w').write(s.replace(a,b))
    try:
        t=time.time()
        out=''; failed=[]
        for c in cmd.split(' ; '):
            r=subprocess.run(c+' -- --test-threads=8 2>&1' if ' -- ' not in c else c+' 2>&1',shell=True,capture_output=True,text=True)
            out+=r.stdout
            failed+=[l.split()[1] for l in r.stdout.splitlines() if l.startswith('test ') and l.endswith('FAILED')]
            if 'error: could not compile' in r.stdout or 'error[' in r.stdout: failed=['DOES NOT COMPILE']; print(r.stdout[-1500:]); break
        print(f"{name}: {'seen by '+', '.join(failed) if failed else 'NOT SEEN'} ({time.time()-t:.0f} s)",flush=True)
    finally: open(f,'w').write(s)
