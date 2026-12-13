//! The tests of the changes of Magpie (CHANGES-FROM-TANTIVY.md). The published Tantivy 0.27.0 is the reference: it
//! builds the same documents into one segment and reads each text in full, and the files of our segment must have the
//! same bytes.

use std::sync::atomic::Ordering;
use std::sync::Mutex;

use tantivy::indexer::NoMergePolicy;
use tantivy::postings::{Postings, COUNTS};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocSet, Index, IndexWriter, Term, TERMINATED};

/// `COUNTS` is of the process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

/// The four files of the inverted index of a segment.
type Files = Vec<(&'static str, Vec<u8>)>;

/// The same code for both crates.
macro_rules! engine {
    ($name:ident, $tantivy:ident, $register:expr) => {
        mod $name {
            use $tantivy::index::{SegmentComponent, SegmentId};
            use $tantivy::indexer::NoMergePolicy;
            use $tantivy::schema::{
                IndexRecordOption, JsonObjectOptions, Schema, TextFieldIndexing, TextOptions, FAST,
            };
            use $tantivy::tokenizer::{
                LowerCaser, RemoveLongFilter, SimpleTokenizer, TextAnalyzer, TokenizerManager,
            };
            use $tantivy::{Index, IndexSettings, IndexSortByField, IndexWriter, Order, TantivyDocument};

            /// A field of every kind that a merge tells apart, all with the words of one text.
            fn schema() -> Schema {
                let mut schema = Schema::builder();
                let options = |record, fieldnorms| {
                    TextFieldIndexing::default()
                        .set_tokenizer("words")
                        .set_index_option(record)
                        .set_fieldnorms(fieldnorms)
                };
                use IndexRecordOption::*;
                for (name, record, fieldnorms) in [
                    ("positions", WithFreqsAndPositions, false),
                    ("positions_norms", WithFreqsAndPositions, true),
                    ("freqs", WithFreqs, true),
                    ("basic", Basic, false),
                ] {
                    schema.add_text_field(
                        name,
                        TextOptions::default().set_indexing_options(options(record, fieldnorms)),
                    );
                }
                schema.add_json_field(
                    "json",
                    JsonObjectOptions::default().set_indexing_options(
                        options(WithFreqsAndPositions, false).set_tokenizer("default"),
                    ),
                );
                schema.add_u64_field("order", FAST);
                schema.build()
            }

            /// `sorted`: the segment puts the last document first.
            pub fn index(sorted: bool) -> Index {
                let settings = IndexSettings {
                    sort_by_field: sorted.then(|| IndexSortByField {
                        field: "order".to_string(),
                        order: Order::Desc,
                    }),
                    ..Default::default()
                };
                let index = Index::builder().schema(schema()).settings(settings);
                let mut index = index.create_in_ram().unwrap();
                let manager = TokenizerManager::default();
                let words = TextAnalyzer::builder(SimpleTokenizer::default())
                    .filter(RemoveLongFilter::limit(40))
                    .filter(LowerCaser)
                    .build();
                let register: fn(&TokenizerManager, TextAnalyzer) = $register;
                register(&manager, words);
                index.set_tokenizers(manager);
                index
            }

            pub fn document(schema: &Schema, n: usize, text: &str) -> TantivyDocument {
                let mut doc = TantivyDocument::default();
                for name in ["positions", "positions_norms", "freqs", "basic"] {
                    doc.add_text(schema.get_field(name).unwrap(), text);
                }
                let short = text.char_indices().map(|(i, _)| i).nth(60);
                let short = &text[..short.unwrap_or(text.len())];
                let json = serde_json::json!({"text": short, "n": n % 7, "other": {"text": "a b a"}});
                let object = serde_json::from_value(json).unwrap();
                doc.add_object(schema.get_field("json").unwrap(), object);
                doc.add_u64(schema.get_field("order").unwrap(), n as u64);
                doc
            }

            /// One segment for each list of texts, then one merge of all of them.
            pub fn build(segments: &[&[String]], sorted: bool) -> Index {
                let index = index(sorted);
                let mut writer: IndexWriter =
                    index.writer_with_num_threads(1, 200_000_000).unwrap();
                writer.set_merge_policy(Box::new(NoMergePolicy));
                let mut ids: Vec<SegmentId> = Vec::new();
                let mut n = 0;
                for texts in segments {
                    for text in *texts {
                        writer.add_document(document(&index.schema(), n, text)).unwrap();
                        n += 1;
                    }
                    writer.commit().unwrap();
                    for id in index.searchable_segment_ids().unwrap() {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
                if ids.len() > 1 {
                    writer.merge(&ids).wait().unwrap();
                }
                writer.wait_merging_threads().unwrap();
                index
            }

            pub fn files(index: &Index) -> super::Files {
                let searcher = index.reader().unwrap().searcher();
                assert_eq!(searcher.segment_readers().len(), 1);
                let segment = searcher.segment_reader(0);
                [
                    ("words", SegmentComponent::Terms),
                    ("documents", SegmentComponent::Postings),
                    ("positions", SegmentComponent::Positions),
                    ("lengths", SegmentComponent::FieldNorms),
                ]
                .into_iter()
                .map(|(name, part)| {
                    let file = segment.open_read(part).unwrap();
                    (name, file.read_bytes().unwrap().as_slice().to_vec())
                })
                .collect()
            }
        }
    };
}

engine!(ours, tantivy, |manager, words| manager
    .register_restartable("words", words));
engine!(in_full, tantivy, |manager, words| manager
    .register("words", words));
engine!(published, tantivy_published, |manager, words| manager
    .register("words", words));

fn assert_same_files(got: &Index, want: &tantivy_published::Index, what: &str) {
    for ((name, got), (_, want)) in ours::files(got).into_iter().zip(published::files(want)) {
        assert!(got == want, "{what}: the file of the {name} is not the same");
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % below
    }
}

/// `n` texts of very different lengths: "often" is in each of them some times, "once" one time, the rest are words of a
/// small vocabulary.
fn texts(random: &mut Random, n: usize) -> Vec<String> {
    (0..n)
        .map(|_| {
            let mut text = String::from("once");
            let most = [3, 40, 200][random.next(3)];
            for _ in 0..random.next(5) {
                text.push_str(" often");
                for _ in 0..random.next(most) {
                    text.push_str(&format!(" w{}", random.next(300)));
                }
            }
            text
        })
        .collect()
}

/// A merge of segments with no deletes writes the bytes of one segment with all the documents. The seams are at every
/// place of a block of 128 documents that can go wrong, and at many places of a block of positions.
#[test]
fn a_merge_of_whole_segments_writes_the_bytes_of_one_segment() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut random = Random(1);
    let sizes = [1, 2, 127, 128, 129, 255, 256, 257];
    let mut cases: Vec<Vec<usize>> = Vec::new();
    for a in sizes {
        for b in sizes {
            cases.push(vec![a, b]);
        }
    }
    cases.extend([vec![128, 128, 128], vec![1; 12], vec![300, 5, 700, 1], vec![64, 64, 64, 1]]);
    let before = COUNTS.copied_positions.load(Ordering::Relaxed);
    for sizes in cases {
        let all = texts(&mut random, sizes.iter().sum());
        let mut rest = &all[..];
        let segments: Vec<&[String]> = sizes
            .iter()
            .map(|&size| {
                let (segment, after) = rest.split_at(size);
                rest = after;
                segment
            })
            .collect();
        let merged = in_full::build(&segments, false);
        assert_same_files(&merged, &published::build(&[&all], false), &format!("{sizes:?}"));
    }
    let copied = COUNTS.copied_positions.load(Ordering::Relaxed) - before;
    assert!(copied > 10_000, "a merge copies finished blocks: {copied}");
}

/// Every word of a field: its documents, how often it is there, its positions.
type Word = (Vec<u8>, Vec<(u32, u32, Vec<u32>)>);

fn read(index: &Index, field: Field) -> Vec<Word> {
    let searcher = index.reader().unwrap().searcher();
    let segment = searcher.segment_reader(0);
    let inverted = segment.inverted_index(field).unwrap();
    let mut terms = inverted.terms().stream().unwrap();
    let mut out = Vec::new();
    while terms.advance() {
        let mut postings = inverted
            .read_postings_from_terminfo(terms.value(), IndexRecordOption::WithFreqsAndPositions)
            .unwrap();
        let mut docs = Vec::new();
        while postings.doc() != TERMINATED {
            let mut positions = Vec::new();
            postings.positions(&mut positions);
            docs.push((postings.doc(), postings.term_freq(), positions));
            postings.advance();
        }
        out.push((terms.key().to_vec(), docs));
    }
    out
}

/// Segments with deletes between segments without: the ids move by the documents that are left.
#[test]
fn a_merge_with_some_deletes_has_the_documents_that_are_left() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut random = Random(2);
    let mut all = texts(&mut random, 700);
    for (n, text) in all.iter_mut().enumerate() {
        // Documents 0 to 199 and 500 to 699 are two segments with deletes, 200 to 499 one without.
        if n % 3 == 0 && !(200..500).contains(&n) {
            text.push_str(" goes");
        }
    }
    let index = in_full::index(false);
    let schema = index.schema();
    let field = schema.get_field("positions").unwrap();
    let mut writer: IndexWriter = index.writer_with_num_threads(1, 200_000_000).unwrap();
    writer.set_merge_policy(Box::new(NoMergePolicy));
    let mut ids = Vec::new();
    for texts in [&all[..200], &all[200..500], &all[500..]] {
        for (n, text) in texts.iter().enumerate() {
            writer.add_document(in_full::document(&schema, n, text)).unwrap();
        }
        writer.commit().unwrap();
        for id in index.searchable_segment_ids().unwrap() {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    writer.delete_term(Term::from_field_text(field, "goes"));
    writer.commit().unwrap();
    writer.merge(&ids).wait().unwrap();
    writer.wait_merging_threads().unwrap();
    let left: Vec<String> = all.iter().filter(|t| !t.contains("goes")).cloned().collect();
    let want = in_full::build(&[&left], false);
    for name in ["positions", "positions_norms", "freqs", "basic"] {
        let field = schema.get_field(name).unwrap();
        assert!(read(&index, field) == read(&want, field), "{name}");
    }
}

/// Chats: each text is the text before it in its chat and some more; chats take turns, some share their beginning.
fn chats(random: &mut Random, n: usize) -> Vec<String> {
    let marks = [" ", "\n", ". ", "\nuser: ", "-", "é ", " 東京 ", "…", "", "\\n", "\u{301} "];
    let more = |random: &mut Random, text: &mut String, words: usize| {
        for _ in 0..words {
            let word = match random.next(60) {
                0 => "x".repeat(30 + random.next(20)), // the limit of the filter is 40
                1 => "École".to_string(),
                2 => "K".to_string(), // the Kelvin sign: lower case is the ASCII k
                _ => format!("w{}", random.next(500)),
            };
            text.push_str(&word);
            text.push_str(marks[random.next(marks.len())]);
        }
    };
    let mut open: Vec<String> = Vec::new();
    let mut out = Vec::new();
    while out.len() < n {
        if open.is_empty() || random.next(8) == 0 {
            let mut text = String::new();
            if !open.is_empty() && random.next(2) == 0 {
                // the beginning of another chat, cut anywhere
                let other = &open[random.next(open.len())];
                let mut at = random.next(other.len() + 1);
                while !other.is_char_boundary(at) {
                    at -= 1;
                }
                text.push_str(&other[..at]);
            }
            let words = random.next(300);
            more(random, &mut text, words);
            open.push(text);
        } else {
            let chat = random.next(open.len());
            if random.next(20) != 0 {
                // else: the same text again
                let words = random.next(120);
                more(random, &mut open[chat], words);
            }
        }
        let text = open.last().unwrap().clone();
        out.push(text);
        let chat = random.next(open.len());
        out.push(open[chat].clone());
    }
    out
}

/// A text that starts with the text of an earlier document is read from there on, and the segment has the same bytes.
#[test]
fn texts_that_repeat_give_the_bytes_of_texts_that_are_read_in_full() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let count = || COUNTS.linked_docs.load(Ordering::Relaxed);
    for seed in 0..10 {
        let mut random = Random(100 + seed);
        let texts = chats(&mut random, 60 + 30 * seed as usize);
        let before = count();
        let want = published::build(&[&texts], false);
        assert_same_files(&in_full::build(&[&texts], false), &want, &format!("seed {seed}, in full"));
        assert_eq!(count(), before, "a tokenizer that did not promise to be restartable");
        let got = ours::build(&[&texts], false);
        assert!(count() - before > 20, "seed {seed}: {} links", count() - before);
        assert_same_files(&got, &want, &format!("seed {seed}"));
    }
}

/// The order of the documents changes at the end: no text is taken from an earlier document.
#[test]
fn a_sorted_segment_has_no_links() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let texts = chats(&mut Random(7), 80);
    let before = COUNTS.linked_docs.load(Ordering::Relaxed);
    assert_same_files(&ours::build(&[&texts], true), &published::build(&[&texts], true), "sorted");
    assert_eq!(COUNTS.linked_docs.load(Ordering::Relaxed), before);
}
