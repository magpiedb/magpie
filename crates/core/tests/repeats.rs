//! A text that starts with the text of an earlier document of its segment (the next step of a chat) is read from there
//! on only (ANU-140, D614; the copy of Tantivy, `postings/repeats.rs`). Here with the tokenizer of the store: the index
//! must have the same bytes as one that read every text in full, and a store gives the same answers.
//!
//! `tantivy::postings::COUNTS` counts for the whole process: these tests run one at a time (`ONE`).

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};

use magpiedb::*;
use tantivy::index::SegmentComponent;
use tantivy::postings::{Postings, COUNTS};
use tantivy::schema::IndexRecordOption::WithFreqsAndPositions;
use tantivy::{DocSet, Index, IndexWriter, TERMINATED};

static ONE: Mutex<()> = Mutex::new(());

fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<'a>(&mut self, from: &'a [String]) -> &'a str {
        &from[self.below(from.len())]
    }
}

/// Words, and what stands between them: every kind that the tokenizer treats in its own way.
fn parts() -> (Vec<String>, Vec<String>) {
    let mut words: Vec<String> = [
        "refund", "Refund", "nrefund", "n", "t", "u00e9t", "x1", "0042", "a",
        // composed, decomposed, a mark alone, the case rules of push_folded, the Kelvin sign (its lower case is the ASCII k)
        "caf\u{e9}", "cafe\u{301}", "\u{301}", "Stra\u{df}e", "\u{3a3}\u{3af}\u{3c3}\u{3c5}\u{3c6}\u{3bf}\u{3c2}", "\u{130}stanbul", "\u{212a}elvin", "5\u{212a}",
        // one word per character, then pairs: Thai, Khmer with and without a zero width space, Korean
        "\u{6771}\u{4eac}", "abc\u{6771}def", "\u{5185}", "\u{e20}\u{e32}\u{e29}\u{e32}\u{e44}\u{e17}\u{e22}", "\u{e13}",
        "\u{1781}\u{17d2}\u{1798}\u{17c2}\u{179a}\u{200b}\u{1797}\u{17b6}\u{179f}\u{17b6}", "\u{d55c}\u{ad6d}\u{c5b4}\u{b97c}", "\u{adf8}",
        // Hindi, Arabic, Hebrew with points
        "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}", "\u{627}\u{644}\u{639}\u{631}\u{628}\u{64a}\u{629}", "\u{5e9}\u{5c1}\u{5b8}\u{5dc}\u{5d5}\u{5b9}\u{5dd}",
    ]
    .map(String::from)
    .to_vec();
    words.extend((0..40).map(|i| format!("w{i}")));
    for bytes in [254, 255, 256, 257, 3000] {
        words.push("b".repeat(bytes));
        words.push(format!("{}\u{e9}", "c".repeat(bytes - 2)));
    }
    let between = [
        " ", " ", " ", "\n", "\nuser: ", ". ", "-", "_", "/", "\"", "\t", "\u{0}", "\u{7f}", "\\", "\\\\", "\\n", "\\\\n", "\\u", "\\u00e9", " \\t", "\\\\\\n",
        // not ASCII, and one word with what stands before or after it
        "", "\u{a0}", "\u{2014}", "\u{1f642}", "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", "\u{200b}", "\u{202e}", "\u{20e3}", "\u{feff}", "\u{301} ",
    ];
    (words, between.map(String::from).to_vec())
}

/// Texts of chats that take turns. A text is an earlier text of its chat and some more, or the same text again, or an
/// earlier text of any chat cut at any character (in the middle of a word too) with another end, or a new text. `size`:
/// the most words that come at a time.
fn chats(r: &mut Random, n: usize, size: usize) -> Vec<String> {
    let (words, between) = parts();
    let grow = |r: &mut Random, s: &mut String| {
        for _ in 0..r.below(size) + 1 {
            s.push_str(r.pick(&words));
            s.push_str(r.pick(&between));
        }
    };
    let mut open: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    while out.len() < n {
        let i = r.below(open.len().max(1));
        match r.below(100) {
            _ if open.is_empty() => open.push(String::new()),
            0..=5 => {
                let mut s = String::new();
                grow(r, &mut s);
                open.push(s);
            }
            6..=25 => {
                let mut at = r.below(open[i].len() + 1);
                while !open[i].is_char_boundary(at) {
                    at -= 1;
                }
                let mut s = open[i][..at].to_string();
                if r.chance(80) {
                    grow(r, &mut s);
                }
                open.push(s);
            }
            26..=30 => {} // the same text again
            _ => {
                // The old text can end with a word, and the next character decides if the word ends there.
                if r.chance(50) {
                    let w = r.pick(&words).to_string();
                    open[i].push_str(&w);
                }
                let s = open[i].clone();
                out.push(s);
                let b = r.pick(&between).to_string();
                open[i].push_str(&b);
                grow(r, &mut open[i]);
            }
        }
        out.push(open[i.min(open.len() - 1)].clone());
    }
    out
}

/// The documents of spans with these texts, in one segment: with the tokenizer as the store registers it
/// (`restartable`), or read in full.
fn index(texts: &[(String, String, String)], restartable: bool, memory: usize) -> Index {
    let schema = internals::store_schema();
    let docs = internals::SpanDocs::new(&schema).unwrap();
    let index = Index::create_in_ram(schema);
    match restartable {
        true => internals::register_tokenizer(&index),
        false => index.tokenizers().register(internals::TOKENIZER, internals::field_analyzer()),
    }
    let mut w: IndexWriter = index.writer_with_num_threads(1, memory).unwrap();
    for (i, (input, output, error)) in texts.iter().enumerate() {
        let mut s = Span::new(format!("t{}", i / 5), format!("s{i}"), "model_generation", 1000 + i as i64);
        (s.input, s.output) = (input.clone(), output.clone());
        s.error = (!error.is_empty()).then(|| error.clone());
        w.add_document(docs.doc(s).unwrap()).unwrap();
    }
    w.commit().unwrap();
    drop(w);
    assert_eq!(index.searchable_segment_ids().unwrap().len(), 1);
    index
}

fn assert_same(got: &Index, want: &Index, what: &str) {
    let seg = |i: &Index| magpiedb::internals::searcher(i).unwrap().segment_reader(0).clone();
    let (got, want) = (seg(got), seg(want));
    let bytes = |s: &tantivy::SegmentReader, c| s.open_read(c).unwrap().read_bytes().unwrap().as_slice().to_vec();
    let parts = [SegmentComponent::Terms, SegmentComponent::Postings, SegmentComponent::Positions, SegmentComponent::FieldNorms];
    if parts.iter().all(|c| bytes(&got, c.clone()) == bytes(&want, c.clone())) {
        return;
    }
    // Not the same: say where.
    for name in ["input", "output", "error"] {
        let field = want.schema().get_field(name).unwrap();
        let read = |s: &tantivy::SegmentReader| {
            let inv = s.inverted_index(field).unwrap();
            let mut terms = inv.terms().stream().unwrap();
            let mut out = std::collections::BTreeMap::new();
            while terms.advance() {
                let mut p = inv.read_postings_from_terminfo(terms.value(), WithFreqsAndPositions).unwrap();
                let mut docs = Vec::new();
                while p.doc() != TERMINATED {
                    let mut positions = Vec::new();
                    p.positions(&mut positions);
                    docs.push((p.doc(), p.term_freq(), positions));
                    p.advance();
                }
                out.insert(String::from_utf8_lossy(terms.key()).into_owned(), docs);
            }
            (inv.total_num_tokens().unwrap(), out)
        };
        let ((got_tokens, got), (want_tokens, want)) = (read(&got), read(&want));
        for (word, docs) in &want {
            let empty = Vec::new();
            let got = got.get(word).unwrap_or(&empty);
            if let Some(i) = (0..docs.len().max(got.len())).find(|i| got.get(*i) != docs.get(*i)) {
                panic!("{what}: {name}: {word:?}: got {:?}, want {:?}", got.get(i), docs.get(i));
            }
        }
        assert!(got.keys().eq(want.keys()), "{what}: {name}: more words");
        assert_eq!(got_tokens, want_tokens, "{what}: {name}: the number of words");
    }
    panic!("{what}: the same words and positions, but not the same bytes");
}

fn links() -> u64 {
    COUNTS.linked_docs.load(Relaxed)
}

/// The differential test: the same bytes, for random chats with every kind of text in every place.
#[test]
fn the_index_has_the_bytes_of_one_that_read_every_text_in_full() {
    let _one = one();
    let mut linked = 0;
    for seed in 1..=400u64 {
        let mut r = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        // Many short steps, and few long ones.
        let (n, size) = if seed % 4 == 0 { (60, 600) } else { (40 + r.below(300), 5 + r.below(60)) };
        let mut texts = [(); 3].map(|_| chats(&mut r, n, size)).map(|mut t| {
            t.truncate(n);
            t
        });
        // The three fields, and one text in two fields of a span: the texts of one field say nothing about another.
        let same = texts[0].clone();
        texts[1].iter_mut().zip(same).step_by(7).for_each(|(o, i)| *o = i);
        let [a, b, c] = texts;
        let spans: Vec<_> = a.into_iter().zip(b).zip(c).map(|((a, b), c)| (a, b, c)).collect();
        let want = index(&spans, false, 500 << 20);
        let before = links();
        let got = index(&spans, true, 500 << 20);
        linked += links() - before;
        assert_same(&got, &want, &format!("seed {seed}"));
    }
    assert!(linked > 20_000, "{linked} texts were read from an earlier one on");
}

/// The texts of more chats than the memory of the segment has room for: some are read in full again.
#[test]
fn the_texts_that_are_kept_have_a_limit() {
    let _one = one();
    let mut r = Random(77);
    let (words, _) = parts();
    let mut chats: Vec<String> = (0..60).map(|i| format!("chat {i} ")).collect();
    let mut spans = Vec::new();
    for step in 0..4 {
        for chat in &mut chats {
            for _ in 0..if step == 0 { 9_000 } else { 100 } {
                chat.push_str(&words[r.below(40)]);
                chat.push(' ');
            }
            spans.push((chat.clone(), String::new(), String::new()));
        }
    }
    let bytes: usize = chats.iter().map(String::len).sum();
    assert!((3_700_000..4_500_000).contains(&bytes), "{bytes}");
    let want = index(&spans, false, 500 << 20);
    // A sixteenth of the memory is for the texts (32 MiB at the most): all of them in the first run, three quarters in
    // the second. The chats take turns, and the next one is always the one that waited longest: some are found.
    for (memory, least, most) in [(500 << 20, 180, 180), (48 << 20, 40, 150)] {
        let before = links();
        let got = index(&spans, true, memory);
        let linked = links() - before;
        assert!((least..=most).contains(&linked), "{memory}: {linked} links");
        assert_same(&got, &want, &format!("memory {memory}"));
    }
}

/// The segment counts the texts that it keeps in its memory, and it stops to take words from earlier texts before the
/// words of its documents are many more than its memory: the writer of the posting lists holds them.
#[test]
fn the_memory_of_a_segment_counts_the_texts() {
    use tantivy::indexer::{AddOperation, SegmentWriter};
    let _one = one();
    let schema = internals::store_schema();
    let docs = internals::SpanDocs::new(&schema).unwrap();
    const MEMORY: usize = 20 << 20;
    // A writer that looks for earlier texts, and one that does not.
    let [mut w, mut plain] = [true, false].map(|restartable| {
        let index = Index::create_in_ram(schema.clone());
        match restartable {
            true => internals::register_tokenizer(&index),
            false => index.tokenizers().register(internals::TOKENIZER, internals::field_analyzer()),
        }
        SegmentWriter::for_segment(MEMORY, index.new_segment()).unwrap()
    });
    let add = |w: &mut SegmentWriter, text: &str| {
        let mut s = Span::new("t", "s", "model_generation", 1);
        s.input = text.into();
        w.add_document(AddOperation { opstamp: 0, document: docs.doc(s).unwrap() }).unwrap();
    };
    // One word, 500,000 times.
    let text = "a ".repeat(500_000);
    add(&mut w, &text);
    add(&mut plain, &text);
    let more = w.mem_usage() - plain.mem_usage();
    assert!((text.len()..text.len() / 2 * 3).contains(&more), "{more}");
    let before = links();
    for _ in 0..60 {
        add(&mut w, &text);
    }
    w.finalize().unwrap();
    let linked = links() - before;
    // 20 MiB of memory: 21 million words, so 42 of the 60 texts. The others are read in full.
    assert_eq!(linked, 42);
}

// ---------------------------------------------------------------- the store

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-repeats-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Chats of plain words: the spans of 12 chats with 8 steps each, in turns. Some words are private.
fn agent_runs(r: &mut Random) -> Vec<Span> {
    let mut chats: Vec<String> = (0..12).map(|c| format!("system: you are agent {} of a shop. {}\nuser: hello", c % 3, "be kind and short. ".repeat(20))).collect();
    let mut out = Vec::new();
    for step in 0..8usize {
        for (c, chat) in chats.iter_mut().enumerate() {
            let mut s = Span::new(format!("trace-{c}"), format!("span-{c}-{step}"), "model_generation", 1_700_000_000_000 + (step * 1000 + c) as i64);
            s.input = chat.clone();
            s.output = (0..r.below(80) + 5).map(|_| format!("w{}", r.below(30))).collect::<Vec<_>>().join(" ");
            if r.chance(20) {
                s.output.push_str(&format!(" write to person{}@example.com please", r.below(5)));
            }
            chat.push_str(["\nassistant: ", " ", "\\n", ". "][r.below(4)]);
            chat.push_str(&s.output);
            out.push(s);
        }
    }
    out
}

/// Phrases of 2 to 6 words from any place of the inputs, most of them over the end of an earlier step.
fn phrases(r: &mut Random, spans: &[Span]) -> Vec<String> {
    let mut out = Vec::new();
    while out.len() < 600 {
        let i = r.below(spans.len());
        let s = &spans[i];
        let words: Vec<&str> = s.input.split([' ', '\n']).filter(|w| !w.is_empty()).collect();
        // The end of the step before, in words.
        let cut = match i.checked_sub(12) {
            Some(before) => spans[before].input.split([' ', '\n']).filter(|w| !w.is_empty()).count(),
            None => r.below(words.len()),
        };
        let n = r.below(5) + 2;
        let from = if r.chance(80) { (cut + 2).saturating_sub(r.below(n + 2) + 1) } else { r.below(words.len()) };
        if from + n <= words.len() {
            out.push(words[from..from + n].join(" "));
        }
    }
    out
}

/// A store that wrote all spans in one commit (the steps of a chat are in one segment), and a store with a commit for
/// each span (no text has an earlier one in its segment): the same answers, also after a delete, a purge, a merge of
/// everything and a new open; with a mask policy too, and with pieces (a text whose start is in another span holds
/// less text of its own, so fewer texts start as one before them).
#[test]
fn a_store_gives_the_same_answers() {
    let _one = one();
    for (masked, pieces) in [(false, false), (true, false), (false, true)] {
        let mask = masked.then(|| MaskPolicy { rules: vec![MaskRule::builtin("email")], drop_attributes: vec![] });
        let opts = || Options { commit_interval: None, durability: Durability::None, mask: mask.clone(), pieces, ..Default::default() };
        let mut r = Random(if masked { 5 } else { 6 });
        let spans = agent_runs(&mut r);
        let phrases = phrases(&mut r, &spans);
        let (da, db) = (dir("a"), dir("b"));
        let (mut a, mut b) = (Store::open(&da, opts()).unwrap(), Store::open(&db, opts()).unwrap());
        let before = links();
        a.write(spans.clone()).unwrap();
        a.commit().unwrap();
        let linked = links() - before;
        assert!(linked >= if pieces { 40 } else { 80 }, "{linked} links for {} steps", spans.len());
        for s in &spans {
            b.write(vec![s.clone()]).unwrap();
            b.commit().unwrap();
        }
        assert_eq!(links() - before, linked, "one span per commit has no earlier text");
        let same = |a: &Store, b: &Store, when: &str| {
            let mut hits = 0;
            for text in phrases.iter().map(Text::phrase).chain([Text::words("person3"), Text::phrase("person3@example.com"), Text::words("example"), Text::Contains("rson".into())]) {
                let f = Filter { text: Some(text), ..Default::default() };
                let ids = |s: &Store| s.search(&f, Sort::Newest, 1000).unwrap().into_iter().map(|h| h.span_id).collect::<Vec<_>>();
                let (x, y) = (ids(a), ids(b));
                assert_eq!(x, y, "{when}: {f:?}");
                hits += x.len();
            }
            assert!(hits > 400, "{when}: {hits} hits");
            for c in 0..12 {
                assert_eq!(a.get_trace(&format!("trace-{c}")).unwrap(), b.get_trace(&format!("trace-{c}")).unwrap(), "{when}");
            }
            let private = a.count(&Filter { text: Some(Text::words("person1")), ..Default::default() }).unwrap();
            assert_eq!(private == 0, masked, "{when}: {private}");
        };
        same(&a, &b, "written");
        // A delete takes a chat whose text others share (the system prompt): the others keep their words.
        for s in [&a, &b] {
            for trace in ["trace-0", "trace-4", "trace-5"] {
                s.delete_trace(trace).unwrap();
            }
            s.commit().unwrap();
        }
        same(&a, &b, "deleted");
        for s in [&a, &b] {
            s.purge_deleted().unwrap();
        }
        same(&a, &b, "purged");
        for s in [a, b] {
            s.close().unwrap();
        }
        (a, b) = (Store::open(&da, opts()).unwrap(), Store::open(&db, opts()).unwrap());
        same(&a, &b, "opened again");
        for (s, d) in [(a, da), (b, db)] {
            s.close().unwrap();
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
