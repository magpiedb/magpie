"""Puts one bug at a time into a copy of the source: each must be seen by a check. python3 bugs.py [stores] [number ..]
python3 bugs.py fit   only looks if every bug still fits the source (light).
The check: `synth` (made-up stores, seeds 1 to [stores]), `unit`, `rules` (the parts of a text against the engine's own lines),
`craft` (files with right checksums and wrong numbers), `damage` (changed bits), both on tmp/small/{a,c}/0.pack, or `cases`
(the files of the second writer, writer.py). A bug is one change (file, old, new) or a list of them."""
import os, shutil, subprocess, sys, json
here = os.path.dirname(os.path.abspath(__file__)); copy = here + '/tmp/bugs'
TRAINED = "        if start.starts_with(&TRAINED) { return bad(\"the start text of a pack begins as a dictionary of zstd\") }\n"
CUT = "if !plain(rests[(r[a].2 + x - 1) as usize]) && !(r[i].1 == p.1 + p.3 as u64 && r[i].3 == 0) {"
BUGS = [
 # the text and the lists (gate 0)
 ('a shared start may end inside a word', 'runs.rs', "b[..n].iter().rposition(|c| plain(*c)).map_or(0, |i| i + 1)", "(0..=n).rev().find(|i| new.is_char_boundary(*i)).unwrap_or(0)"),
 ('a cut right after a backslash', 'rules.rs', "!b.is_ascii_alphanumeric() && b != b'\\\\'", "!b.is_ascii_alphanumeric()"),
 ('a row takes over a piece of text after its shared part', 'scan.rs', "partition_point(|c| *c < x)", "partition_point(|c| *c <= x)"),
 ('a phrase over the place of a cut is not seen in the text', 'scan.rs', "if up != NONE { found = self.joint(r, up, c, e) }", ""),
 ('a pair over the place of a cut is not in list 2', 'write.rs', "else { ends[node.parent as usize].clone() }", "else { vec![] }"),
 ('words on both sides of a word too long to index are a pair', 'write.rs', "if at != p { prev.iter_mut().for_each(Vec::clear) }", ""),
 ('three words with another word in the middle position are a key of list 3', 'write.rs', "if l > 0 && levels[l - 1].keys[*x as usize].1 != levels[l - 1].keys[*y as usize].0 { continue }", ""),
 ('the letters of an escape stay on the word (byte search)', 'scan.rs', "(h >= 2 && t[h - 2] == b'\\\\' && matches!(t[h - 1], b'b' | b'f' | b'n' | b'r' | b't')) || (h >= 6 && t[h - 6] == b'\\\\' && t[h - 5] == b'u')", "false"),
 ('letters whose small form is an ASCII letter are not thought of', 'runs.rs', "'ß' | 'ẞ' => 1, 'İ' => 2, '\\u{212A}' => 4, _ => 0", "_ => 0"),
 ('rows with the time of the last row of a page are lost', 'search.rs', "kept.retain(|x| x.0 >= w);", "kept.retain(|x| x.0 > w);"),
 ('copies with one id are one row', 'search.rs', "        all.sort_by(order);", "        all.sort_by(order);\n        all.dedup();"),
 ('a trace with packed and live rows counts twice', 'search.rs', "if self.mixed.contains(&n) { both.push((t, s, doc)) }", ""),
 ('dead rows count', 'search.rs', "let live = (have.count() != pack.rows() as u64).then_some(have);", "let live: Option<Bits> = None; let _ = have;"),
 ('the rows outside are not taken from a number of a list', 'search.rs', "if less[i] { n -= l.len() as u64 }", "if less[i] { }"),
 ('a popular block is all there is', 'search.rs', "if !sure.empty() && sure.count() == most.min(may.count())", "if !sure.empty()"),
 ('the rows of a second place in a run are lost', 'format.rs', "vput(ends, c as u64 * 2 + !l.is_empty() as u64);", "if c > 0 { l.truncate(1) }\n    vput(ends, c as u64 * 2 + !l.is_empty() as u64);"),
 ('a document takes the first copy of its id', 'build.rs', "c.iter().position(|x| x.1 == have)", "(!c.is_empty()).then_some(0).filter(|_| have.is_object())"),
 ('a word that is the first of its page is looked for in the page before', 'read.rs', "let k = self.word_firsts.partition_point(|f| f.as_slice() <= x.as_bytes());", "let k = self.word_firsts.partition_point(|f| f.as_slice() < x.as_bytes()).max(1);"),
 ('the numbers of several pairs add', 'search.rs', "if keys <= 1 { total = Some(n) }", "total = Some(n)"),
 ('a word that is not common is forgotten in a pair with a piece of a word', 'search.rs', "for rare in [&x.2, &y.2].into_iter().flatten() {", "for rare in [&x.2].into_iter().flatten() {"),
 ('a run is in the trace total when each text is in some row', 'search.rs', "if r.sure.any(at.start, at.end) || (runs", "if r.sure.any(at.start, at.end) || (r.may.any(at.start, at.end) && r.parts.len() > 1) || (runs"),
 ('a search in a set of rows stops one block of 64 rows too early', 'util.rs', "if w == last { return None }", "if w + 1 >= last { return None }"),
 ('the total of a cost that the writer adds is not expected', 'build.rs', "if s.cost.is_none() && (s.input_cost.is_some()", "if false && (s.input_cost.is_some()"),
 ('a row with no document only disappears', 'build.rs', "Some(c.remove(k).0)", "Some(c.remove(k).0).filter(|r| r % 50 != 7)"),
 # the four that the second review found and no check saw
 ('a row with no document is live when another row of its run has one', 'search.rs', "have.fill(x.row as usize, (x.row + x.len) as usize);", "have.fill(pack.run_rows(pack.run_of(x.row as usize)).start, pack.run_rows(pack.run_of((x.row + x.len) as usize - 1)).end);"),
 ('the two refusals of a long phrase are gone', 'rules.rs', "if positions >= MAX_PHRASE_POSITIONS { return Err(Error::InvalidQuery(\"a phrase of too many positions\".into())) }\n        if words.windows(2)", "if false && positions >= MAX_PHRASE_POSITIONS { return Err(Error::InvalidQuery(\"a phrase of too many positions\".into())) }\n        if false && words.windows(2)", 'rules'),
 ('the start of a frame is kept in 32 bits', 'read.rs', "let earliest = time.wrapping_add(zag(vget(&mut b)?));", "let earliest = time.wrapping_add(zag(vget(&mut b)?)) as i32 as i64;"),
 ('a popular block is found in another tree also right after a letter', 'write.rs', ".find(|a| *a == 0 || crate::rules::plain(t.as_bytes()[a - 1]))", ".next()"),
 # a second condition
 ('the end of a time range is in it', 'facts.rs', "t >= from && (t < to || f.to.is_none())", "t >= from && (t <= to || f.to.is_none())"),
 ('a pack is all inside when its first row is', 'facts.rs', "if !(inside(x.times.0) && inside(x.times.1)) {", "if !inside(x.times.0) {"),
 ('the number of a whole pack is used for a pack that is cut', 'search.rs', "match &q.inside[i] { Some(l) => out.minus(l), None => out = Bits::new(p.rows()) }", "out = Bits::new(p.rows());"),
 ('a run that is cut counts by its list alone', 'search.rs', "(runs && r.may.any(at.start, at.end) && whole())", "(runs && r.may.any(at.start, at.end))"),
 ('a row outside says that its text has no match', 'search.rs', "f.run(run, parsed.special, |x| pr.may.has(at.start + x), |x| ask[x],", "f.run(run, parsed.special, |x| ask[x], |x| ask[x],"),
 ('only the first text is looked for', 'search.rs', "for (f, pr) in finders.iter_mut().zip(&r.parts) {", "for (f, pr) in finders.iter_mut().zip(&r.parts).take(1) {"),
 ('a dead row is inside', 'facts.rs', "if let Some(l) = &x.live {", "if let Some(l) = x.live.as_ref().filter(|_| false) {"),
 ('the condition on the trace is forgotten for packed rows', 'facts.rs', "if let Some(t) = traces {", "if let Some(t) = traces.filter(|_| false) {"),
 ('not every row is every row', 'facts.rs', "None => b = Bits::new(x.pack.rows()) }", "None => {} }"),
 ('one of several conditions is met by every row, and that is forgotten', 'facts.rs', "_ => any = None }", "_ => {} }"),
 ('rows of two documents next to each other are copied without the last bits', 'util.rs', "if s > 0 && x >> (64 - s) != 0 { self.0[w + 1] |= x >> (64 - s) }", ""),
 ('a word that is not common is forgotten next to a common one (lists with rows)', 'search.rs', "                all.or(&rare);\n", ""),
 ('the rows of a longer list are told from every row of the run', 'read.rs', "let m = can.partition_point(|i| *i < r.start + m);", "let m = m.min(can.len());"),
 ('the first row of a second run of a trace shares with the run before', 'runs.rs', "(up[i], size) = ((None, 0), 0);", "size = 0;"),
 ('some runs have the trace number of the run before them', 'search.rs', "            out.mixed.extend(", "            for i in 1..nums.len() { if i % 7 == 3 { nums[i] = nums[i - 1] } }\n            out.mixed.extend("),
 # the text around a popular block
 ('the text around a block is the one of the first run only', 'write.rs', "for k in with.iter().filter(|_| enough) {", "for k in with.iter().take(1).filter(|_| enough) {"),
 ('the text around a block starts and ends inside a word', 'write.rs', "let sign = |c: &u8| crate::rules::plain(*c);", "let sign = |c: &u8| c.is_ascii();"),
 # the limits of the writer and of a lookup
 ('a common key that finds no room is lost (lists with rows)', 'read.rs', "            out.sure.or(&out.all);\n            out.rare.or(&out.all);\n            return Ok(());", "            return Ok(());"),
 ('a common key that finds no room is sure and no longer list hears of it', 'read.rs', "            out.rare.or(&out.all);\n            return Ok(());", "            return Ok(());"),
 ('a run has no limit of rows', 'runs.rs', " || i - from == MAX_RUN_ROWS)", ")"),
 ('a row larger than a frame is packed', 'runs.rs', " || trace.iter().any(|r| r.largest > (MAX_FRAME - FRAME_HEAD - ROW_HEAD) as u64)", ""),
 ('a pack has no limit of rows', 'build.rs', " || rows + n > crate::format::MAX_PACK_ROWS", "", 'unit'),
 # a word after the letters \n, which stands there twice
 ('a list may be longer than list 2', 'write.rs', "if nth == 2 { most = all } else if all > most { break }", "if nth == 2 { most = all }"),
 ('the lists that are left out are in the number of lists', 'write.rs', "vput(&mut head, levels.len() as u64);", "vput(&mut head, shape.depth as u64 - 1);"),
 ('a phrase with two words at one position is sure from one of them', 'search.rs', "if of.len() == needs.len() { sure = l.sure }", "if of.len() == part.needs.span() + 1 { sure = l.sure }"),
 # the format
 ('the plain bytes of a frame have no limit', 'read.rs', "upto(&mut b, MAX_FRAME, \"bytes in a frame\")?", "vget(&mut b)? as usize", 'cases'),
 ('the rows of a run have no limit', 'read.rs', "upto(&mut b, MAX_RUN_ROWS, \"rows in a run\")? as u32", "vget(&mut b)? as u32", 'cases'),
 ('the main tree of the directory is not tested', 'scan.rs', "if layout.main != main as usize {", "if false && layout.main != main as usize {", 'craft'),
 ('a text may be cut inside a character', 'scan.rs', "|| layout.nodes.iter().any(|n| !tails.is_char_boundary(t + n.to as usize))", "", 'cases'),
 ('a part that is not known is left out, whatever it says', 'format.rs', "&& p.flags & SKIP == 0 {", "&& false {", 'craft'),
 ('another place of the start text is not seen', 'format.rs', "if start_in != START_HERE {", "if false && start_in != START_HERE {", 'craft'),
 ('another tokenizer is not seen', 'format.rs', "if tokenizer != TOKENIZER {", "if false && tokenizer != TOKENIZER {", 'craft'),
 ('another schema is not seen', 'read.rs', "if !SCHEMAS.contains(&foot.schema) {", "if false {", 'craft'),
 ('the file of another pack is taken', 'read.rs', "if (foot.id, foot.generation) != (id, generation) {", "if false {", 'craft'),
 ('lists of an unknown kind are read', 'read.rs', "for _ in 0..if kind > 1 { 0 } else { n } {", "for _ in 0..n {", 'craft'),
 ('the common keys before a page are not counted again', 'read.rs', "if p.end.is_some_and(|e| e != w.next_common) {", "if false {", 'craft'),
 ('the plain bytes of a table have no limit', 'read.rs', "if p.plain > most as u64 ||", "if", 'cases'),
 ('the checksum of a block is not tested', 'read.rs', "if crc32fast::hash(z) != crc {", "if false && crc32fast::hash(z) != crc {", 'damage'),
 ('the checksum of a frame is not tested', 'read.rs', "if crc32fast::hash(z) != x.crc {", "if false && crc32fast::hash(z) != x.crc {", 'damage'),
 ('a start text that zstd cannot load is a panic', [('read.rs', TRAINED, ""), ('read.rs', "zstd::dict::DecoderDictionary::try_copy(&start)?", "zstd::dict::DecoderDictionary::copy(&start)")], 'craft'),
 # review 3. R1: the limits of the writer are those of the reader
 ('a word has at most 255 bytes, and the writer does not test it', [('format.rs', "pub const MAX_WORD: usize = 1023;", "pub const MAX_WORD: usize = 255;"), ('write.rs', "    within(per.iter().flat_map(|e| &e.keys).map(|w| w.len()).max().unwrap_or(0), MAX_WORD, \"bytes in a word\")?;\n", "")]),
 ('a word has at most 255 bytes, and the writer gives up', 'format.rs', "pub const MAX_WORD: usize = 1023;", "pub const MAX_WORD: usize = 255;"),
 ('the longest word does not fit (the unit test alone)', 'format.rs', "pub const MAX_WORD: usize = 1023;", "pub const MAX_WORD: usize = 381;", 'unit'),
 ('the bytes of a word have no limit', [('read.rs', "upto(&mut w.names, MAX_WORD, \"bytes in a word\")?", "vget(&mut w.names)? as usize"), ('read.rs', "same as usize + n > MAX_WORD", "false")], 'craft'),
 ('the popular blocks take more bytes than they may', 'write.rs', "if blocks.len() == MAX_BLOCKS || BLOCKS_HEAD + b.len() + one.len() > shape.blocks { continue }", "if blocks.len() == MAX_BLOCKS { continue }"),
 # R2: the schema of the store
 ('only the schema of this build is read', 'read.rs', "if !SCHEMAS.contains(&foot.schema) {", "if foot.schema != magpiedb::internals::SCHEMA_VERSION {", 'craft'),
 ('the schema of this build is not in the list', 'format.rs', "&[14, 15]", "&[13, 15]", 'unit'),
 # R3: bits of a later format
 ('an unknown flag of a part is not seen', 'format.rs', "if p.flags & !SKIP != 0 {", "if false {", 'craft'),
 ('an unknown bit of the mask of a frame is not seen', 'scan.rs', "if special & !crate::format::SPECIAL != 0 {", "if false {", 'craft'),
 # R4: rules that the reader did not test
 ('a shared part may end inside a word', 'scan.rs', CUT, "if false {", 'craft'),
 ('a whole text is shared, and the row goes on', 'scan.rs', " && r[i].3 == 0) {", ") {", 'craft'),
 ('the words of a page are in any order', 'read.rs', "if new <= old {", "if false {", 'cases'),
 ('the table names another first key', 'read.rs', "if wanted.is_empty() && to_first(&w, i) != Some(std::cmp::Ordering::Equal) {", "if false {", 'cases'),
 ('a page goes on after the first key of the next one', 'read.rs', " || to_first(&w, i + 1).is_some_and(|o| o.is_ge())", "", 'cases'),
 ('a page has no key', 'read.rs', "if !w.any || to_first", "if to_first", 'cases'),
 ('a longer key is there twice', 'read.rs', "if w.any && (d, e) == (0, 0) {", "if false {", 'cases'),
 ('a number may have bytes that say nothing', 'util.rs', "(i > 0 && *c == 0) || ", "", 'cases'),
 ('a number may have bits over 64', 'util.rs', " || (i == 9 && *c > 1)", "", 'cases'),
 ('a second zstd frame after the texts of a frame', 'read.rs', "            one_frame(z)?;\n", "", 'cases'),
 ('a second zstd frame after a packed part', 'read.rs', "    one_frame(z)?;\n    let b", "    let b", 'cases'),
 ('the footer names the parts in another order than the file', 'format.rs', "if p.at != next || p.len", "if p.len", 'cases'),
 ('a popular block ends inside a word', 'read.rs', "if !text.bytes().last().is_some_and(crate::rules::plain) {", "if false {", 'craft'),
 # R5: a start text that zstd made
 ('a start text that is a dictionary of zstd is read', 'read.rs', TRAINED, "", 'cases'),
 # a file after a purge
 ('a dead row keeps its text', 'purge.rs', "if !live(i) {", "if false {"),
 ('a live row takes text from a dead row', 'purge.rs', "            head.extend([0, 0]);\n", "            head.extend([0, 0]);\n            for n in path { has[n] = i as u32 }\n"),
 ('the times of a frame are those of its dead rows too', 'purge.rs', "for l in lines.iter().filter(|l| l.1 > 0) {", "for l in old.lines.iter().filter(|l| l.1 > 0) {"),
 ('the special characters of a purged frame are forgotten', 'purge.rs', "special(std::str::from_utf8(&tails)?) | special(std::str::from_utf8(&outs)?)", "0; let _ = special"),
 ('a purge writes the generation of before', 'purge.rs', "i as u64, 2, shape)", "i as u64, 1, shape)"),
 # the limits of the reader, each with a file of right numbers that is truly over it (writer.py)
 ('the runs of a frame have no limit', 'read.rs', "upto(&mut b, MAX_FRAME_RUNS, \"runs in a frame\")? as u32", "vget(&mut b)? as u32", 'cases'),
 ('the rows of a pack have no limit', 'format.rs', "if rows as usize > MAX_PACK_ROWS || runs > rows", "if runs > rows", 'cases'),
 ('the start text has no limit', 'read.rs', "load(&f, &foot, START, MAX_START)?", "load(&f, &foot, START, 1 << 40)?", 'cases'),
 ('the plain bytes of a page have no limit', 'read.rs', "upto(b, MAX_PAGE, \"bytes in a page\")?", "vget(b)? as usize", 'cases'),
 ('the lists have no limit', 'read.rs', "upto(&mut b, MAX_LISTS, \"lists\")?", "vget(&mut b)? as usize", 'cases'),
 ('the popular blocks have no limit', 'read.rs', "upto(&mut b, MAX_BLOCKS, \"popular blocks\")?", "vget(&mut b)? as usize", 'cases'),
 ('the footer has no limit', 'format.rs', "if n > MAX_FOOTER || n < HEAD", "if n < HEAD", 'cases'),
 ('an output may be cut inside a character', 'scan.rs', " || layout.rows.iter().any(|r| !outs.is_char_boundary(o + r.out.1 as usize))", "", 'cases'),
]
BUGS = [(b[0], b[1], *b[2:]) if isinstance(b[1], list) else (b[0], [b[1:4]], *b[4:]) for b in BUGS] # (name, changes, check)
if sys.argv[1:] == ['fit']:
    names = [b[0] for b in BUGS]; assert len(set(names)) == len(names)
    for b in BUGS:
        for f, old, _ in b[1]:
            c = open(f'{here}/src/{f}').read().count(old)
            if c != 1: print(f'does not fit ({c} times): {b[0]}: {f}')
    print(len(BUGS), 'bugs'); sys.exit()
if 'IN_A_SLOT' not in os.environ: # one heavy job from the first bug to the last
    slot = os.environ.get('SLOT', '')
    os.execvpe('nice', ['nice', '-n', '15', *([slot] if slot else []), sys.executable, *sys.argv], dict(os.environ, IN_A_SLOT='1', MAGPIE_SLOTS='5', MAGPIE_LOADMAX='16'))
n = sys.argv[1] if len(sys.argv) > 1 else '132'; only = [int(x) for x in sys.argv[2:]]
OUT = here + '/results/0c-bugs.json'; done = {b['bug']: b for b in json.load(open(OUT))} if os.path.exists(OUT) else {}
src = here + '/tmp/bugs-src'
shutil.rmtree(src, ignore_errors=True); shutil.copytree(here + '/src', src)
for b in BUGS: # every change must fit before the first build
    for f, old, _ in b[1]: c = open(f'{src}/{f}').read().count(old); assert c == 1, (b[0], c)
env = dict(os.environ, SDKROOT='/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk', CARGO_BUILD_JOBS='4', CARGO_NET_OFFLINE='true', CARGO_TARGET_DIR=here + '/tmp/target-bugs', TMPDIR=here + '/tmp/bugs', MAGPIE_GAP='0')
wait = ['bash', '-c', 'exec "$@"', 'run']; exe = here + '/tmp/target-bugs/release/gate0'
def heavy(*a):
    return subprocess.run(wait + [*a], cwd=copy, env=env, capture_output=True, text=True)
def run(*a):
    r = heavy(exe, *a); return r.returncode, r.stdout, r.stderr
for i, b in enumerate(BUGS):
    if only and i not in only: continue
    name, changes = b[:2]; check = b[2] if len(b) > 2 else 'synth'
    shutil.rmtree(copy, ignore_errors=True); shutil.copytree(src, copy + '/src')
    for x in ['Cargo.toml', 'Cargo.lock', 'build.rs']: shutil.copy(f'{here}/{x}', copy)
    for f, old, new in changes: s = open(f'{copy}/src/{f}').read(); open(f'{copy}/src/{f}', 'w').write(s.replace(old, new))
    c = heavy('cargo', 'build', '--release', '-q')
    if c.returncode: print(i, name, 'DOES NOT BUILD', c.stderr[-900:], flush=True); continue
    if check == 'synth':
        at, step, r = 1, 12, None
        while at <= int(n) and not (r and r['result'] == 'caught'): # a few stores, and more only when they see nothing
            code, out, _ = run('synth', str(at), str(step))
            last = [l for l in out.splitlines() if l.startswith('{')]
            failed = json.loads(last[-1])['failed'] if last else None  # no summary: the run itself broke, that proves nothing
            r = {'result': 'caught' if code and failed else 'NOT CAUGHT', 'stores_that_fail': failed, 'of': step, 'first_seed': at}
            at, step = at + step, 40
    elif check == 'unit':
        code, _, err = run('unit'); r = {'result': 'caught' if code and 'panicked at' in err else 'NOT CAUGHT'}
    elif check == 'cases':
        c = heavy(sys.executable, here + '/writer.py', 'cases', exe, copy + '/files'); last = [l for l in c.stdout.splitlines() if l.startswith('{')]
        wrong = json.loads(last[-1])['wrong'] if last else [] # no summary: the script itself broke, that proves nothing
        r = {'result': 'caught' if c.returncode == 1 and wrong else 'NOT CAUGHT', 'says': wrong}
    elif check == 'rules':
        code, out, err = run('rules', '1', '3000'); r = {'result': 'caught' if code == 1 and 'refused only by' in err else 'NOT CAUGHT', 'says': err.strip()[-90:]}
    else:
        says = []
        for k in ['a', 'c']:
            p = f'{here}/tmp/small/{k}/0.pack'
            code, out, err = run('craft', p, copy + '/files') if check == 'craft' else run('damage', p, '200')
            if code == 1: says += [l.split(':')[0] for l in out.splitlines() if not l.startswith('{')] or [err.strip()[-90:]]
        r = {'result': 'caught' if says else 'NOT CAUGHT', 'says': sorted(set(says))}
    done[name] = {'bug': name, 'check': check, **r}; print(i, json.dumps(done[name], ensure_ascii=False), flush=True)
    json.dump([done[b[0]] for b in BUGS if b[0] in done], open(OUT, 'w'), indent=1, ensure_ascii=False)
for d in [copy, src]: shutil.rmtree(d, ignore_errors=True)
print(sum(done[b[0]]['result'] == 'caught' for b in BUGS if b[0] in done), 'of', len(BUGS), 'caught')
