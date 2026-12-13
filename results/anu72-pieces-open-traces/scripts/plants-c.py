# planted bugs of ANU-72 step C: each must make the test of its rule fail. Run it in a COPY of the repository (it changes
# the source and puts it back): python3 plants-c.py [part of a name ...]
import subprocess, sys, time
C = 'crates/core/src/'
core = lambda t: f'cargo test --release -p magpiedb {t}'
T, S, M, L = core('--lib plan::table::'), core('--lib seen::'), core('--lib merge::'), core('--lib load::tests::the_loads_take')
O, N, G = core('--test open_traces'), core('--test tenant_memory'), core('--lib store::tests::the_tables_of_a_cached')
P = [
# the compact table (D-C-1)
('a-lost-piece-is-found', C+'plan/table.rs', 'self.n() & (TARGET | GONE) == TARGET && self.len', 'self.n() & TARGET == TARGET && self.len', T),
('a-lost-piece-has-a-place', C+'plan/table.rs', 's.key() == key && !s.is(GONE));', 's.key() == key);', T),
('a-lost-text-has-its-hash', C+'plan/table.rs', 's.key() == first << 1 && !s.is(GONE))', 's.key() == first << 1)', T),
('an-identity-stays-at-the-old-piece', C+'plan/table.rs', 'self.slots.as_mut_slice()[i].set(n & !TARGET);', 'let _ = n;', T),
('a-piece-with-a-pointer-is-lost', C+'plan/table.rs', 'if pointed || found < stop', 'if found < stop', T),
('a-missing-piece-is-lost', C+'plan/table.rs', 'if pointed || found < stop.clamp(first, end) - first {', 'if pointed {', T),
('the-index-is-old-after-the-list-got-shorter', C+'plan/table.rs', '                self.index.clear();\n                self.fill();', '', T),
('the-index-keeps-a-lost-piece', C+'plan/table.rs', '                self.index.remove(spread(s.hash()), |x| *x == i as u32);', '', T),
('the-list-never-gets-shorter', C+'plan/table.rs', 'if self.gone as usize * 2 > self.slots.len() {', 'if false {', T),
('the-text-is-after-its-piece', C+'plan/table.rs', 'self.number() << 1 | !self.is(TEXT) as u64', 'self.number() << 1 | self.is(TEXT) as u64', T),
('a-load-finds-each-copy', C+'plan/table.rs', 'if !had {\n', 'if true {\n', T),
('two-owners-of-a-number', C+'plan/table.rs', 'self.slots.windows(2).all(|w| w[0].key() != w[1].key())', 'true', T + ' ; ' + core('--lib load') + ' ; ' + core('--test pointers')),
('the-index-of-a-load-is-not-paid', C+'plan/table.rs', 'if entries + texts > LINEAR { entries } else { 0 }', '0', T),
('room-grows-with-what-was-lost', C+'piece_memory.rs', 'let mut cap = if need <= self.made / 2 { self.made } else { grown_table(self.made, need) };\n        if let Err(e) = self.lease.grow(index_bytes', 'let mut cap = grown_table(self.made, need);\n        if let Err(e) = self.lease.grow(index_bytes', core('--lib piece_memory::')),
# the writer (D-C-2, D-C-3)
('the-facts-go-with-the-tables', C+'store.rs', '            c.facts.tables = None;\n            let w = weight', '            c.facts = Facts::default();\n            let w = weight', G + ' ; ' + O),
('the-weight-of-the-tables-stays', C+'store.rs', '            self.spans -= std::mem::replace(&mut c.weight, w) - w;', '            let _ = w;', G),
('every-load-is-paid', C+'load.rs', 'self.free || self.bytes.saturating_add_unsigned(cut) > 0', 'true', L + ' ; ' + O),
('no-load-is-paid', C+'load.rs', 'self.free || self.bytes.saturating_add_unsigned(cut) > 0', 'self.free', L + ' ; ' + O),
('a-load-with-no-debt', C+'load.rs', 'self.bytes = self.bytes.saturating_sub_unsigned(cost.saturating_sub(cut));', 'self.bytes = (self.bytes - cost.saturating_sub(cut) as i64).max(0);', L),
('the-purse-has-no-top', C+'load.rs', 'saturating_add_unsigned(text / SHARE).min(FULL)', 'saturating_add_unsigned(text / SHARE)', L),
('a-load-for-a-short-text', C+'store.rs', 'p.tables.is_none() && cut_text > 0 && !p.tried', 'p.tables.is_none() && !p.tried', O),
('no-load-without-a-first-piece', C+'store.rs', '&& !p.stale && on && !self.replaying', '&& !p.stale && on && self.next_piece > 0 && !self.replaying', O),
('a-refused-load-again-and-again', C+'store.rs', '        p.tried = true;\n', '', O),
# (Not here: the load that makes a dirty hour PLAIN. Without that line nothing changes: a text for a dirty hour is not
# planned, and the rebuild of the commit makes the hour PLAIN.)
('a-replaced-span-owns-after-a-load', C+'store.rs', 'if !parts.iter().all(|&(first, count)| tables.lose(hour, first, count)) {', 'if false && !parts.iter().all(|&(first, count)| tables.lose(hour, first, count)) {', O),
# the old versions in traces/ (D-C-4)
('old-versions-wait', C+'merge.rs', 'found.extend(old_versions(&order, cap, &found));', '', M),
('a-few-old-versions-do-not-wait', C+'merge.rs', 'if old <= order.iter().map(|s| s.docs).sum::<usize>().max(MIN_LEVEL_DOCS) {', 'if old <= 100 {', M),
('segments-with-few-old-versions-too', C+'merge.rs', 'waits(i) && order[i].dead && order[i].docs * 2 < order[i].max_doc', 'waits(i) && order[i].dead', M),
('segments-in-a-running-merge-too', C+'merge.rs', 'let waits = |i: usize| !order[i].held && !found', 'let waits = |i: usize| !found', M),
('segments-of-another-merge-too', C+'merge.rs', 'let waits = |i: usize| !order[i].held && !found.iter().any(|r| r.contains(&i));', 'let waits = |i: usize| !order[i].held;', M),
('no-cap-for-the-old-versions', C+'merge.rs', '(i == start || docs + order[i].docs <= cap)', 'true', M),
# the memory of the texts that were seen (D-C-5)
('each-store-for-itself', C+'seen.rs', 'self.account.limit() / self.stores.load(Relaxed).max(1) / (2 * SHARDS)', 'self.account.limit() / (2 * SHARDS)', S),
('a-store-keeps-what-it-had', C+'seen.rs', '                    true => self.new.free(),', '                    true => self.new.clear(),', S),
('no-floor', C+'seen.rs', 'if n >= FLOOR && n == self.new.capacity()', 'if n >= 3 && n == self.new.capacity()', S),
('the-memory-has-no-limit', C+'seen.rs', 'if n >= ENTRIES || 2 * self.new.bytes() > share || ', 'if ', S),
('a-quiet-store-counts-as-one-that-writes', C+'seen.rs', '            self.all_stores.stores.fetch_sub(1, Relaxed);\n', '', S),
('a-closed-store-keeps-its-share', C+'seen.rs', 'fn drop(&mut self) {\n        self.forget();', 'fn drop(&mut self) {', S),
('a-quiet-store-never-gives-back', C+'seen.rs', 'if minutes >= REST_MINUTES || (minutes', 'if (minutes', S + ' ; ' + N),
('a-minute-is-always-enough', C+'seen.rs', '(minutes > 0 && a.reserved() > a.limit() / 2)', '(minutes > 0)', S),
('a-quiet-store-keeps-its-tables', C+'store.rs', '            self.cache.forget_tables(|_, _| true);\n', '', N),
('the-writer-never-rests', C+'store.rs', 'rest = self.pieces.then(|| self.last_op + minute());', 'rest = None;', N),
('SEEN_BYTES-is-not-the-truth', C+'seen.rs', 'SHARDS * 2 * (26 << 14)', 'SHARDS * 2 * (25 << 14)', S),
]
only = sys.argv[1:]
for name, f, a, b, cmd in P:
    if only and not any(o in name for o in only):
        continue
    s = open(f).read()
    if s.count(a) != 1:
        print(f'{name}: THE PLACE IS THERE {s.count(a)} TIMES', flush=True)
        continue
    open(f, 'w').write(s.replace(a, b))
    try:
        t, failed = time.time(), []
        for c in cmd.split(' ; '):
            r = subprocess.run(c + ' -- --test-threads=2 2>&1', shell=True, capture_output=True, text=True, timeout=1800)
            failed += [l.split()[1] for l in r.stdout.splitlines() if l.startswith('test ') and l.endswith('FAILED')]
            if 'error: could not compile' in r.stdout or 'error[' in r.stdout:
                failed = ['DOES NOT COMPILE']
                print(r.stdout[-1500:])
                break
            if failed:
                break
        print(f"{name}: {'seen by ' + ', '.join(failed) if failed else 'NOT SEEN'} ({time.time() - t:.0f} s)", flush=True)
    finally:
        open(f, 'w').write(s)
