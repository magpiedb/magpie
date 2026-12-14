"""Puts one bug at a time into a COPY of the repo and runs the tests of the word pass: each bug must be seen.

    python3 results/word-pieces/planted.py <copy of the repo> [number ...]

The copy is changed and set back. Writes planted.jsonl next to this file: the last run of each bug."""
import json, os, pathlib, re, subprocess as sp, sys

WORD, QUERY, CUR, LOOK = 'crates/core/src/word.rs', 'crates/core/src/query.rs', 'crates/tantivy/src/postings/block_segment_postings.rs', 'crates/tantivy/src/termdict/fst_termdict/lookup.rs'
CORE = ['-p', 'magpiedb', '--lib', '--test', 'words', '--test', 'words_memory', '--', 'word::tests::', 'packed::tests::', 'the_pass_the_query', 'the_stores_of_before', 'texts_of_every_script',
        'a_nested_condition', 'scores_are', 'copies_and', 'thousands_of_words', 'long_lists', 'a_read_that_fails']
TANTIVY = ['-p', 'magpiedb-tantivy', '--lib', '--', 'open_again', 'lookup::tests']
BUGS = [
    ('a count of one word whose range holds the whole segment is the sum of its lists', WORD, 'if let ([side], None) = (sides, &within) {', 'if let ([side], None, (None, None)) = (sides, &within, self.q.range) {'),
    ('the column of times is asked for documents after the end of the segment', WORD, 'let end = self.times.col.num_docs().min(from + crate::edge::BLOCK);', 'let end = from + crate::edge::BLOCK;'),
    ('the input and the output never share a document', WORD, 'self.of[0] == 0 || self.of[1] == 0', 'true'),
    ('a word is left out when the sum of its two texts is every document', WORD, 'if of[0] < seg.max_doc() && of[1] < seg.max_doc() && ', 'if of[0] + of[1] < seg.max_doc() && '),
    ('the block after a gap in the times is passed over', WORD, 'Some(n) => (at + n) as DocId * crate::edge::BLOCK,', 'Some(n) => (at + n + 1) as DocId * crate::edge::BLOCK,'),
    ('a window is cut before the word of its last document', WORD, 'self.end = (last / 64 + 1) * 64;', 'self.end = (last / 64).max(self.start / 64 + 1) * 64;'),
    ('a document that only a long list has is lost', WORD, 'let mut x = if long.is_empty() { 0 } else { *a & !b };', 'let mut x = 0u64;'),
    ('a side with the document in both texts is counted by its lists', WORD, 'if count && long.is_empty() && s.sides[i].apart {', 'if count && long.is_empty() {'),
    ('the lists of a longer side do not go on to the window', WORD, '        seek(short, start);\n', ''),
    ('a jump inside the window keeps the documents before its target', WORD, '                self.desk.bits[w] &= u64::MAX << (target % 64);\n', ''),
    ('a jump behind the window forgets its target', WORD, '(self.word, self.left, self.floor, self.size) = (0, 0..0, target, SMALL as u32 * 64);', '(self.word, self.left, self.size) = (0, 0..0, SMALL as u32 * 64);'),
    ('a document that was found far away is given again', WORD, '        self.floor = target + 1;\n', '        self.floor = target;\n'),
    ('a look at one document far away does not ask its time', WORD, 'if self.within.as_ref().is_some_and(|w| w.each(target / 64 * 64, &[target], word) == 0) {', 'if self.within.as_ref().is_some_and(|w| w.each(target / 64 * 64, &[target], word) > 1) {'),
    ('a segment whose last time is in the range is inside as a whole', WORD, 'if times.all && times.first >= first && times.last <= last {', 'if times.all && times.last <= last {'),
    ('a document with no time is in a range', WORD, 'all: n == seg.max_doc() }', 'all: true }'),
    ('the words of texts with pointers are not asked', WORD, '            if slot % 2 == 0 || pointed[slot / 2] {\n                let inv', '            if slot % 2 == 0 {\n                let inv'),
    ('deleted spans are counted', WORD, 'Answer::Pass(mut pass) => pass.count_alive(alive) as u32,', 'Answer::Pass(mut pass) => { let _ = alive; pass.count_all() as u32 }'),
    ('the end of a range is inside', WORD, 'Some(to) => to.checked_sub(1)?,', 'Some(to) => to,'),
    ('a block of times that starts in the range is inside as a whole', WORD, 'if self.all && block.0 >= self.first && block.1 <= self.last {', 'if self.all && block.0 >= self.first {'),
    ('the documents of the block before stay in the answer of the column', WORD, '                self.there.clear();\n', ''),
    ('the windows grow over the ring of bits', WORD, 'self.size = (size * 4).min(WIDE as u32 * 64);', 'self.size = size * 4;'),
    ('a cursor keeps its place when its list goes to the next block', WORD, '            self.list.advance();\n            self.at = 0;\n', '            self.list.advance();\n'),
    ('an idle desk keeps the bytes of the lists', WORD, '            c.list.close();\n', '            c.at = 0;\n'),
    ('the windows of a pass are not reserved', WORD, 'self.room(std::mem::size_of::<Sheets>() + lists)', 'self.room(lists)'),
    ('the bytes of the lists are not reserved', WORD, 'crate::fast::CURSOR_BYTES + info.postings_range.len()', 'crate::fast::CURSOR_BYTES + 0 * info.postings_range.len()'),
    ('one list alone is not reserved', WORD, 'self.room(room_of(info))', 'self.room(0 * room_of(info))'),
    ('what is known of each word is not reserved', WORD, 'most * std::mem::size_of::<Side>()', '0 * most * std::mem::size_of::<Side>()'),
    ('an idle desk keeps the room that a search of many words needed', WORD, '        s.sides.shrink_to(LISTS);\n        s.lists.truncate(LISTS);\n        s.lists.shrink_to(LISTS);\n', ''),
    ('each word is compared with every word before it', WORD, '        once.sort_unstable_by_key(|i| &words[*i as usize]);\n        once.dedup_by_key(|i| &words[*i as usize]);\n', '        once.retain(|i| !words[..*i as usize].contains(&words[*i as usize]));\n'),
    ('a level with a nested condition is one pass too: its key goes last, and it has other scores', QUERY, '(flat && fl.text.is_some() && crate::word::on(&self.scan))', '(fl.text.is_some() && crate::word::on(&self.scan))'),
    ('with scores, a word that is there twice counts once', WORD, 'for w in &self.words {', 'for w in self.once.iter().map(|i| &self.words[*i as usize]) {'),
    ('the range of a level of words is lost', QUERY, 'words_of(words, std::mem::take(&mut keys), range)', 'words_of(words, std::mem::take(&mut keys), (range.0, None))'),
    ('a block that gets one more turn is not in the order any more', 'crates/core/src/packed.rs', '                    l.order.insert(l.tick, old);\n', ''),
    ('a cursor opened again keeps the frequencies of the list before', CUR, '        if self.freqs_were_read {', '        if false {'),
    ('a node of 32 letters is read as one with a table', LOOK, 'let table = if len > INDEXED { 256 } else { 0 };', 'let table = if len >= INDEXED { 256 } else { 0 };'),
    ('a node of 256 letters is read as one of 1', LOOK, '1 => (256, at - 2),', '1 => (1, at - 2),'),
]


def run(repo, n):
    what, name, old, new = BUGS[n]
    f = repo / name
    text = f.read_text()
    assert text.count(old) == 1, (n, what, text.count(old))
    f.write_text(text.replace(old, new))
    args = TANTIVY if name.startswith('crates/tantivy') else CORE
    try:
        # A core test that fails must not keep the next test file from running.
        p = sp.run(['nice', '-n', '12', 'cargo', 'test', '--release', '--no-fail-fast', *args, '--test-threads=4'], cwd=repo, capture_output=True, text=True, timeout=900)
        out, code = p.stdout + p.stderr, p.returncode
    except sp.TimeoutExpired:
        out, code = '', 'no end in 900 s'
    finally:
        f.write_text(text)
    assert 'could not compile' not in out and code in (0, 101, 'no end in 900 s'), (n, what, code, out[-3000:])
    failed = sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED', out, re.M)))
    return dict(bug=what, file=name, seen=code != 0, exit=code, failed=failed)


if __name__ == '__main__':
    repo = pathlib.Path(sys.argv[1])
    assert not (repo / '.git').exists(), 'a copy, not the repo'
    which = list(map(int, sys.argv[2:])) or range(len(BUGS))
    out = pathlib.Path(__file__).parent / 'planted.jsonl'
    rows = {r['bug']: r for r in map(json.loads, out.read_text().splitlines())} if out.exists() else {}
    for n in which:
        r = rows[BUGS[n][0]] = run(repo, n)
        print(n, json.dumps(r), flush=True)
        out.write_text(''.join(json.dumps(rows[b[0]]) + '\n' for b in BUGS if b[0] in rows))
    seen = sum(rows[b[0]]['seen'] for b in BUGS if b[0] in rows)
    print(f'{seen} of {len(BUGS)} seen')
    sys.exit(seen != len(BUGS))
