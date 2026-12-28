//! The tests of the changes of Magpie (CHANGES-FROM-TANTIVY.md). The published Tantivy 0.27.0 is the reference: it
//! builds the same documents into one segment and reads each text in full, and the files of our segment must have the
//! same bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{
    Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr,
};
use tantivy::indexer::{NoMergePolicy, SingleSegmentIndexWriter, UserOperation};
use tantivy::postings::{Postings, COUNTS};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocSet, Index, IndexReader, IndexWriter, ReloadPolicy, Searcher, Term, TERMINATED};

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
            use $tantivy::{
                Index, IndexSettings, IndexSortByField, IndexWriter, Order, SegmentReader, TantivyDocument,
            };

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

            /// A load with `memory` bytes and no commit until its end: each segment that the writer ended, with its
            /// number of documents, in the order of the documents. (Only two of the three engines run it.)
            #[allow(dead_code)]
            pub fn load(texts: &[String], memory: usize) -> Vec<(u32, super::Files)> {
                let index = index(false);
                let mut writer: IndexWriter = index.writer_with_num_threads(1, memory).unwrap();
                writer.set_merge_policy(Box::new(NoMergePolicy));
                for (n, text) in texts.iter().enumerate() {
                    writer.add_document(document(&index.schema(), n, text)).unwrap();
                }
                writer.commit().unwrap();
                let searcher = index.reader().unwrap().searcher();
                let mut segments: Vec<&SegmentReader> = searcher.segment_readers().iter().collect();
                segments.sort_by_key(|s| s.fast_fields().u64("order").unwrap().first(0));
                segments.into_iter().map(|s| (s.max_doc(), segment_files(s))).collect()
            }

            pub fn files(index: &Index) -> super::Files {
                let searcher = index.reader().unwrap().searcher();
                assert_eq!(searcher.segment_readers().len(), 1);
                segment_files(searcher.segment_reader(0))
            }

            fn segment_files(segment: &SegmentReader) -> super::Files {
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

/// The table of the terms starts small, and says the size that Tantivy gives it from the start (change 17): the segments
/// of a load end at the same documents, with the same bytes.
#[test]
fn a_load_ends_its_segments_where_tantivy_ends_them() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut random = Random(3);
    // Most words are new ones, so the table grows over its first slots many times.
    let mut new = 0;
    let texts: Vec<String> = (0..12_000)
        .map(|_| {
            let words = (0..random.next(40)).map(|i| {
                new += usize::from(i % 4 != 0);
                format!("w{}", if i % 4 == 0 { random.next(300) } else { 1_000 + new })
            });
            words.collect::<Vec<_>>().join(" ")
        })
        .collect();
    let (got, want) = (in_full::load(&texts, 15_000_000), published::load(&texts, 15_000_000));
    let sizes = |s: &[(u32, Files)]| s.iter().map(|(docs, _)| *docs).collect::<Vec<_>>();
    assert_eq!(sizes(&got), sizes(&want));
    assert!(want.len() >= 3, "{:?}", sizes(&want));
    assert!(got == want, "the segments of the load do not have the same bytes");
}

// ---------------------------------------------------------------- the list of managed files (change 9)

const LIST: &str = ".managed.json";
/// The files that every segment has.
const PARTS: [&str; 6] = ["fast", "fieldnorm", "idx", "pos", "store", "term"];

/// What `Watched` saw and does.
#[derive(Debug, Default)]
struct Seen {
    /// Each write of a file by its name, and `sync` for a flush of the folder.
    ops: Vec<String>,
    /// Every step (a write of the list or of `meta.json`, a new file) copies the folder as it is after it: what a
    /// process that is killed there leaves.
    copies: Option<(PathBuf, Vec<String>)>,
    /// The write with this name fails, and every later one, or only this one (`once`).
    fail_from: Option<String>,
    /// The bytes of each read of a `.term` file.
    term_reads: Vec<std::ops::Range<usize>>,
    once: bool,
    failing: bool,
    /// Each file that was opened for reading, and its bytes for as long as somebody holds a part of them.
    opened: Vec<(String, Weak<[u8]>)>,
}

/// A folder on disk that says what is written in which order.
#[derive(Clone, Debug)]
struct Watched {
    inner: MmapDirectory,
    root: PathBuf,
    seen: Arc<Mutex<Seen>>,
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for name in names(from) {
        std::fs::copy(from.join(&name), to.join(&name)).unwrap();
    }
}

/// The files of a folder, without the locks and the temporary files of Tantivy.
fn names(folder: &Path) -> BTreeSet<String> {
    let names = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
    names.filter(|n| n == LIST || !n.starts_with('.')).collect()
}

fn list(folder: &Path) -> BTreeSet<String> {
    serde_json::from_slice(&std::fs::read(folder.join(LIST)).unwrap()).unwrap()
}

impl Watched {
    fn new(root: &Path) -> Watched {
        let inner = MmapDirectory::open(root).unwrap();
        Watched { inner, root: root.to_path_buf(), seen: Arc::default() }
    }

    fn step<T>(&self, name: String, write: impl FnOnce() -> T) -> io::Result<T> {
        let mut seen = self.seen.lock().unwrap();
        seen.failing |= seen.fail_from.as_ref().is_some_and(|f| name.ends_with(f.as_str()));
        if seen.failing {
            if seen.once {
                (seen.failing, seen.fail_from) = (false, None);
            }
            return Err(io::Error::other("no room (test)"));
        }
        let done = write();
        // A name is on the list, on the disk, before its file is made.
        if name.split('.').next().unwrap().len() == 32 {
            assert!(list(&self.root).contains(&name), "{name} is made before it is on the list");
        }
        if let Some((to, steps)) = &mut seen.copies {
            copy_folder(&self.root, &to.join(steps.len().to_string()));
            steps.push(name.clone());
        }
        seen.ops.push(name);
        Ok(done)
    }

    fn take_ops(&self) -> Vec<String> {
        std::mem::take(&mut self.seen.lock().unwrap().ops)
    }
}

#[derive(Debug)]
struct WatchedTerms(Arc<dyn FileHandle>, Arc<Mutex<Seen>>);

impl tantivy::HasLen for WatchedTerms {
    fn len(&self) -> usize {
        self.0.len()
    }
}

impl FileHandle for WatchedTerms {
    fn read_bytes(&self, range: std::ops::Range<usize>) -> io::Result<tantivy::directory::OwnedBytes> {
        self.1.lock().unwrap().term_reads.push(range.clone());
        self.0.read_bytes(range)
    }
}

impl Directory for Watched {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let bytes: Arc<[u8]> = Arc::from(&self.inner.open_read(path)?.read_bytes().unwrap()[..]);
        self.seen.lock().unwrap().opened.push((path.display().to_string(), Arc::downgrade(&bytes)));
        let file: Arc<dyn FileHandle> = Arc::new(OwnedBytes::new(bytes));
        Ok(if path.extension().is_some_and(|e| e == "term") { Arc::new(WatchedTerms(file, self.seen.clone())) } else { file })
    }
    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        self.inner.delete(path)
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(path)
    }
    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        self.step(path.display().to_string(), || self.inner.open_write(path))
            .map_err(|e| OpenWriteError::wrap_io_error(e, path.to_path_buf()))?
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.inner.atomic_read(path)
    }
    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        self.step(path.display().to_string(), || self.inner.atomic_write(path, data))?
    }
    fn sync_directory(&self) -> io::Result<()> {
        self.step("sync".into(), || self.inner.sync_directory())?
    }
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.inner.acquire_lock(lock)
    }
    fn watch(&self, callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.inner.watch(callback)
    }
}

/// An index with one text field and one fast field, in a folder that is watched.
fn watched_index(root: &Path, sorted: bool) -> (Watched, Index) {
    let mut schema = tantivy::schema::Schema::builder();
    schema.add_text_field("text", tantivy::schema::TEXT | tantivy::schema::STORED);
    schema.add_u64_field("order", tantivy::schema::FAST);
    let folder = Watched::new(root);
    let settings = tantivy::IndexSettings {
        sort_by_field: sorted.then(|| tantivy::IndexSortByField { field: "order".into(), order: tantivy::Order::Desc }),
        docstore_compression: tantivy::store::Compressor::None, // the published crate is built without lz4
        ..Default::default()
    };
    let index = Index::create(folder.clone(), schema.build(), settings).unwrap();
    (folder, index)
}

fn numbered(index: &Index, n: u64) -> tantivy::TantivyDocument {
    let field = |name| index.schema().get_field(name).unwrap();
    tantivy::doc!(field("text") => format!("all n{n}"), field("order") => n)
}

fn one_writer(index: &Index) -> IndexWriter {
    let writer: IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
    writer.set_merge_policy(Box::new(NoMergePolicy));
    writer
}

fn docs(index: &Index) -> u64 {
    index.reader().unwrap().searcher().num_docs()
}

/// The writes of a new segment: the order of the writes of the list and of the new files of each segment.
fn check_new_segment(ops: &[String], temp: bool, what: &str) {
    let mut parts = BTreeMap::<&str, usize>::new();
    let first = ops.iter().position(|o| o.ends_with(".fieldnorm")).unwrap();
    let segment = &ops[first][..32];
    assert_eq!(ops[first - 1], LIST, "{what}: {ops:?}");
    for op in ops.iter().filter(|o| o.starts_with(segment)) {
        *parts.entry(op[32..].trim_start_matches('.')).or_default() += 1;
    }
    let mut want: BTreeMap<&str, usize> = PARTS.iter().map(|p| (*p, 1)).collect();
    if temp {
        want.insert("store.temp", 1);
    }
    assert_eq!(parts, want, "{what}: {ops:?}");
    let last = ops.iter().rposition(|o| o.starts_with(segment)).unwrap();
    let writes = ops[first - 1..last].iter().filter(|o| *o == LIST).count();
    assert_eq!(writes, 1 + usize::from(temp), "{what}: the writes of the list for one segment: {ops:?}");
}

/// One write of the list for the six files of a new segment: from the index writer, from a writer of one segment, and
/// from a merge. The temporary store of a sorted segment and a file of deletes have a write of their own.
#[test]
fn a_new_segment_writes_the_list_of_files_once() {
    for sorted in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (folder, index) = watched_index(dir.path(), sorted);
        // The first list of all: the name of the list itself is flushed.
        assert_eq!(folder.take_ops()[..3], ["sync", LIST, "sync"]);
        let mut writer = one_writer(&index);
        for n in 0..3 {
            writer.add_document(numbered(&index, n)).unwrap();
            writer.commit().unwrap();
            check_new_segment(&folder.take_ops(), sorted, "commit");
        }
        assert!(index.validate_checksum().unwrap().is_empty());
        let ids = index.searchable_segment_ids().unwrap();
        writer.merge(&ids).wait().unwrap();
        check_new_segment(&folder.take_ops(), false, "merge");
        writer.delete_term(Term::from_field_text(index.schema().get_field("text").unwrap(), "n1"));
        writer.commit().unwrap();
        let ops = folder.take_ops();
        let del = ops.iter().position(|o| o.ends_with(".del")).unwrap();
        assert_eq!(ops[del - 1], LIST, "{ops:?}");
        writer.garbage_collect_files().wait().unwrap();
        writer.wait_merging_threads().unwrap();
        assert_eq!(docs(&index), 2);
        // Every name on the list is a file of the one segment that is left.
        let mut on_disk = names(dir.path());
        on_disk.remove(LIST);
        assert_eq!(list(dir.path()), on_disk);
        assert_eq!(on_disk.len(), PARTS.len() + 2, "{on_disk:?}"); // and the deletes, and meta.json
        assert!(index.validate_checksum().unwrap().is_empty());
    }
    let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_, index) = watched_index(other.path(), false);
    let folder = Watched::new(dir.path());
    let builder = Index::builder().schema(index.schema());
    let mut writer: SingleSegmentIndexWriter = builder.single_segment_index_writer(folder.clone(), 15_000_000).unwrap();
    writer.add_document(numbered(&index, 0)).unwrap();
    writer.finalize().unwrap();
    check_new_segment(&folder.take_ops(), false, "one segment");
}

/// The numbers of the documents that a searcher sees.
fn seen_by(searcher: &Searcher) -> BTreeSet<u64> {
    let numbers = |s: &tantivy::SegmentReader| -> Vec<u64> {
        let order = s.fast_fields().u64("order").unwrap();
        s.doc_ids_alive().map(|doc| order.first(doc).unwrap()).collect()
    };
    searcher.segment_readers().iter().flat_map(numbers).collect()
}

/// `reload_changed` opens a segment that is new or has new deletes, and no other. `reload` opens all of them.
#[test]
fn a_reload_opens_only_what_is_new() {
    for changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (folder, index) = watched_index(dir.path(), false);
        let mut writer = one_writer(&index);
        let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into().unwrap();
        // The segments that a reload opens.
        let opened = || folder.seen.lock().unwrap().opened.clone();
        let reload = || {
            let before = opened().len();
            if changed { reader.reload_changed() } else { reader.reload() }.unwrap();
            opened()[before..].iter().filter(|(name, _)| name.ends_with(".term")).count()
        };
        let mut want = BTreeSet::new();
        for commit in 0..9 {
            for n in commit * 3..commit * 3 + 3 {
                writer.add_document(numbered(&index, n)).unwrap();
                want.insert(n);
            }
            writer.commit().unwrap();
            assert_eq!(reload(), if changed { 1 } else { commit as usize + 1 }, "commit {commit}");
            assert_eq!(seen_by(&reader.searcher()), want);
        }
        assert_eq!(reload(), if changed { 0 } else { 9 }, "nothing new");

        // Two deletes in one segment, one after the other. The searcher from before them does not see them.
        let before = reader.searcher();
        let all = want.clone();
        for n in [4, 5] {
            writer.delete_term(Term::from_field_text(index.schema().get_field("text").unwrap(), &format!("n{n}")));
            writer.commit().unwrap();
            assert_eq!(reload(), if changed { 1 } else { 9 }, "the delete of {n}");
            want.remove(&n);
            assert_eq!(seen_by(&reader.searcher()), want);
        }
        assert_eq!(seen_by(&before), all);
        drop(before);

        // The segments of a merge go: their files leave the folder, and nobody holds them open.
        let old = opened();
        assert_eq!(old.iter().filter(|(name, file)| name.ends_with(".term") && file.strong_count() > 0).count(), 9);
        writer.merge(&index.searchable_segment_ids().unwrap()).wait().unwrap();
        assert_eq!(reload(), 1, "a merge");
        assert_eq!(seen_by(&reader.searcher()), want);
        writer.garbage_collect_files().wait().unwrap();
        writer.wait_merging_threads().unwrap();
        for (name, file) in &old {
            assert_eq!(file.strong_count(), 0, "{name} is open after the merge");
        }
        assert_eq!(names(dir.path()).len(), PARTS.len() + 2, "{:?}", names(dir.path())); // and the two lists
    }
}

/// Opens an index that a stop left, writes to it, and checks that nothing of the unfinished segment stays: no file,
/// no name on the list.
fn goes_on(root: &Path, want: std::ops::RangeInclusive<u64>, what: &str) {
    let index = Index::open_in_dir(root).unwrap();
    let before = docs(&index);
    assert!(want.contains(&before), "{what}: {before} documents");
    assert!(index.validate_checksum().unwrap().is_empty(), "{what}");
    let mut writer = one_writer(&index);
    writer.add_document(numbered(&index, 100)).unwrap();
    writer.commit().unwrap();
    writer.garbage_collect_files().wait().unwrap();
    writer.wait_merging_threads().unwrap();
    assert_eq!(docs(&index), before + 1, "{what}");
    let ids = index.searchable_segment_ids().unwrap();
    let files = |id: &tantivy::index::SegmentId| PARTS.map(|p| format!("{}.{p}", id.uuid_string()));
    let mut living: BTreeSet<String> = ids.iter().flat_map(files).collect();
    living.insert("meta.json".into());
    assert_eq!(list(root), living, "{what}: the list");
    living.insert(LIST.into());
    assert_eq!(names(root), living, "{what}: the files");
    assert!(index.validate_checksum().unwrap().is_empty(), "{what}");
}

/// The published Tantivy opens a copy of such an index too, and its next commit takes the rest away.
fn published_goes_on(root: &Path, what: &str) {
    use tantivy_published::directory::{Directory, RamDirectory};
    let folder = RamDirectory::create();
    let files = names(root);
    for name in &files {
        folder.atomic_write(Path::new(name), &std::fs::read(root.join(name)).unwrap()).unwrap();
    }
    let index = tantivy_published::Index::open(folder.clone()).unwrap();
    assert!((1..=2).contains(&index.reader().unwrap().searcher().num_docs()), "{what}");
    let mut writer: tantivy_published::IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
    writer.commit().unwrap();
    writer.wait_merging_threads().unwrap();
    let living: Vec<String> = index.searchable_segment_ids().unwrap().iter().map(|id| id.uuid_string()).collect();
    for name in files.iter().filter(|n| n.len() > 32 && !living.iter().any(|id| n.starts_with(id))) {
        assert!(!folder.exists(Path::new(name)).unwrap(), "{what}: {name}");
    }
}

/// A process that stops at any step of a commit and of a merge: with the names of a segment on the list and none, some
/// or all of its files made. The index opens at one of its commits, and the next commit takes the rest away. The
/// published Tantivy opens it too.
#[test]
fn an_index_opens_after_a_stop_at_each_step_of_a_new_segment() {
    let (dir, copies) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (folder, index) = watched_index(dir.path(), false);
    let mut writer = one_writer(&index);
    writer.add_document(numbered(&index, 0)).unwrap();
    writer.commit().unwrap();
    folder.seen.lock().unwrap().copies = Some((copies.path().to_path_buf(), Vec::new()));
    writer.add_document(numbered(&index, 1)).unwrap();
    writer.commit().unwrap();
    writer.merge(&index.searchable_segment_ids().unwrap()).wait().unwrap();
    writer.wait_merging_threads().unwrap();
    let (_, steps) = folder.seen.lock().unwrap().copies.take().unwrap();
    // Copies with 0 to 6 files of a segment that `meta.json` does not name, and all six names on the list.
    let mut unfinished = BTreeMap::<usize, usize>::new();
    for (at, step) in steps.iter().enumerate() {
        let root = copies.path().join(at.to_string());
        let meta = std::fs::read_to_string(root.join("meta.json")).unwrap().replace('-', "");
        let mut open = BTreeMap::<String, usize>::new();
        for name in list(&root).into_iter().filter(|n| n != "meta.json" && !meta.contains(&n[..32])) {
            *open.entry(name[..32].to_string()).or_default() += usize::from(root.join(&name).exists());
        }
        // The segments that a merge replaced are not new ones: they are whole.
        for files in open.into_values() {
            *unfinished.entry(files).or_default() += 1;
        }
        let what = format!("a stop after step {at}, {step}");
        published_goes_on(&root, &what);
        goes_on(&root, 1..=2, &what);
    }
    assert_eq!(unfinished.keys().copied().collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6], "{steps:?}");
}

/// A disk that refuses a write, the list or a file of a new segment, once or from there on: the commit fails, no file
/// is made whose name is not on the list on the disk, and the next open goes on from the commit before.
#[test]
fn a_new_segment_that_cannot_be_written_leaves_nothing() {
    for (part, once) in [LIST].into_iter().chain(PARTS).flat_map(|p| [(p, false), (p, true)]) {
        let what = format!("{part}, once: {once}");
        let dir = tempfile::tempdir().unwrap();
        let (folder, index) = watched_index(dir.path(), false);
        let mut writer = one_writer(&index);
        writer.add_document(numbered(&index, 0)).unwrap();
        writer.commit().unwrap();
        {
            let mut seen = folder.seen.lock().unwrap();
            (seen.fail_from, seen.once) = (Some(part.to_string()), once);
        }
        let failed = writer.add_document(numbered(&index, 1)).is_err() | writer.commit().is_err();
        assert!(failed, "{what}");
        assert!(folder.seen.lock().unwrap().failing != once, "{what}");
        drop(writer);
        goes_on(dir.path(), 1..=1, &what);
    }
}

/// Blocks that the readers of all segments share (`SharedBlocks`): never more bytes than the limit, but always the last
/// block; a commit keeps those of the segments that stay, and a merge lets go of those of the segments that went. The
/// bytes that `Searcher::store_reader` gives of a document are in the block: they hold its text.
#[test]
fn the_blocks_of_all_segments_have_one_limit() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut schema = tantivy::schema::Schema::builder();
    let text = schema.add_text_field("text", tantivy::schema::STORED);
    let mut index = Index::create_in_ram(schema.build());
    index.settings_mut().docstore_blocksize = 1_000;
    let mut writer: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
    writer.set_merge_policy(Box::new(NoMergePolicy));
    // Documents of about 700 bytes, two in a block of about 1,400; the 41st has 50,000.
    let mut write = |docs: std::ops::Range<usize>| {
        for i in docs {
            writer.add_document(tantivy::doc!(text => format!("{i:06} ").repeat(if i == 40 { 7_000 } else { 100 }))).unwrap();
        }
        writer.commit().unwrap();
    };
    write(0..20);
    write(20..40);
    let blocks = tantivy::store::SharedBlocks::new(10_000);
    let reader = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).doc_store_blocks(blocks.clone()).try_into().unwrap();
    let unpacked = || tantivy::store::UNPACKED[0].load(Ordering::Relaxed);
    // How many blocks a read of these documents of every segment unpacks; each answer is looked at.
    let read = |docs: std::ops::Range<u32>| {
        let (s, before) = (reader.searcher(), unpacked());
        let mut ords: Vec<u32> = (0..s.segment_readers().len() as u32).collect();
        ords.sort_by_key(|ord| std::cmp::Reverse(s.segment_reader(*ord).max_doc())); // the big document last
        for ord in ords {
            for doc in docs.clone().filter(|d| *d < s.segment_reader(ord).max_doc()) {
                let of = s.doc::<tantivy::TantivyDocument>(tantivy::DocAddress::new(ord, doc)).unwrap();
                let of = tantivy::schema::Value::as_str(&of.get_first(text).unwrap()).unwrap().to_string();
                let number: usize = of[..6].parse().unwrap();
                let bytes = s.store_reader(ord).get_document_bytes(doc).unwrap();
                assert!(bytes.as_slice().ends_with(of.as_bytes()));
                assert_eq!((number % 20, of.len()), (doc as usize, if number == 40 { 49_000 } else { 700 }));
            }
        }
        unpacked() - before
    };
    assert_eq!((read(0..4), read(0..4)), (4, 0), "two blocks of each segment, and the second time none");
    assert!(blocks.bytes() > 4 * 1_400 && blocks.bytes() <= 10_000);
    assert_eq!((read(0..20), read(0..20)), (18, 20), "more than the limit: the oldest went, also before they came again");
    assert!(blocks.bytes() <= 10_000);
    assert_eq!(read(0..4), 4);
    write(40..41);
    reader.reload().unwrap();
    assert_eq!(read(1..4), 0, "a commit takes no block of a segment that stays");
    assert_eq!((read(0..1), blocks.bytes() > 49_000), (1, true), "one block that is larger than the limit");
    assert_eq!(read(0..1), 3, "it is the last of three segments: it stays alone, and goes when the next one comes");
    let old = index.searchable_segment_ids().unwrap();
    writer.merge(&old).wait().unwrap();
    reader.reload().unwrap();
    assert_eq!((reader.searcher().segment_readers().len(), blocks.bytes()), (1, 0), "no block of a segment that is gone");
}

/// A worker that meets a full disk ends, and the caller gets the error of the disk, whoever sees it first: an add after
/// the worker has ended, the commit, or the end of the writer. (Before, only the commit said why. The others said that a
/// worker thread had an error, and Magpie did not see that the disk was full.)
#[test]
fn a_worker_that_fails_says_why_in_every_order() {
    for first in ["add", "run", "commit", "end"] {
        let dir = tempfile::tempdir().unwrap();
        let (folder, index) = watched_index(dir.path(), false);
        let mut writer = one_writer(&index);
        folder.seen.lock().unwrap().fail_from = Some(PARTS[0].to_string());
        writer.add_document(numbered(&index, 0)).unwrap();
        // The adds go into a queue until the worker has ended.
        let refused = |add: &dyn Fn() -> tantivy::Result<u64>| {
            let until = Instant::now() + Duration::from_secs(60);
            loop {
                if let Err(e) = add() {
                    return e;
                }
                assert!(Instant::now() < until, "{first}: the worker did not end");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let error = match first {
            "add" => refused(&|| writer.add_document(numbered(&index, 1))),
            "run" => refused(&|| writer.run([UserOperation::Add(numbered(&index, 1))])),
            "commit" => writer.commit().unwrap_err(),
            _ => writer.wait_merging_threads().unwrap_err(),
        };
        assert!(error.to_string().contains("no room (test)"), "{first}: {error}");
    }
}

/// `n` words that no other field has.
fn words_of(field: Field, n: u64) -> String {
    let word = |n: u64| format!("w{:x}", (n + field.field_id() as u64 * 10_000).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    (0..n).map(word).collect::<Vec<_>>().join(" ")
}

/// Everything of the list of a field: each word with its entry, and each document of it with the count and the positions.
fn list_of(seg: &tantivy::SegmentReader, field: Field) -> Vec<(Vec<u8>, tantivy::postings::TermInfo, Vec<(u32, u32, Vec<u32>)>)> {
    let list = seg.inverted_index(field).unwrap();
    let (mut out, mut stream) = (Vec::new(), list.terms().stream().unwrap());
    while stream.advance() {
        let mut found = list.read_postings_from_terminfo(stream.value(), IndexRecordOption::WithFreqsAndPositions).unwrap();
        let mut docs = Vec::new();
        while found.doc() != TERMINATED {
            let mut at = Vec::new();
            found.positions(&mut at);
            docs.push((found.doc(), found.term_freq(), at));
            found.advance();
        }
        out.push((stream.key().to_vec(), stream.value().clone(), docs));
    }
    out
}

/// `open_inverted_indexes`: dictionaries that are neighbours are read with one read, one behind a large gap is left
/// alone, and each has the words and the lists that it has when it is opened by itself.
#[test]
fn neighbour_dictionaries_are_read_with_one_read() {
    use tantivy::schema::{TextFieldIndexing, TextOptions, TEXT};
    let root = tempfile::tempdir().unwrap();
    let mut schema = tantivy::schema::Schema::builder();
    // `b` keeps only the documents of a word: the lists of `a` and `b` are read in two ways.
    let basic = TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("default").set_index_option(IndexRecordOption::Basic));
    // In the order of the file. `tiny` is a gap of less than 5%, `big` is not.
    let fields = [("a", TEXT), ("tiny", TEXT), ("b", basic), ("big", TEXT), ("c", TEXT)].map(|(name, how)| schema.add_text_field(name, how));
    let unused = schema.add_text_field("unused", TEXT);
    let [a, tiny, b, big, c] = fields;
    let folder = Watched::new(root.path());
    let index = Index::create(folder.clone(), schema.build(), tantivy::IndexSettings { docstore_compression: tantivy::store::Compressor::None, ..Default::default() }).unwrap();
    let mut writer = one_writer(&index);
    let mut doc = tantivy::TantivyDocument::default();
    for (field, words) in [(a, 2000), (tiny, 3), (b, 1500), (big, 3000), (c, 1000)] {
        doc.add_text(field, words_of(field, words));
    }
    writer.add_document(doc).unwrap();
    // A word in more documents than a block of a list has (128), with another count in each.
    for n in 1..=300 {
        writer.add_document(tantivy::doc!(a => "often ".repeat(1 + n % 3), b => "often ".repeat(1 + n % 3))).unwrap();
    }
    writer.commit().unwrap();
    let take = || std::mem::take(&mut folder.seen.lock().unwrap().term_reads);
    // Each by itself: one read for each.
    let alone = index.reader().unwrap().searcher();
    take();
    let want = fields.map(|f| list_of(alone.segment_reader(0), f));
    assert_eq!(want.each_ref().map(Vec::len), [2001, 3, 1501, 3000, 1000]);
    let often = |list: &Vec<(Vec<u8>, _, Vec<(u32, u32, Vec<u32>)>)>| list.iter().find(|w| w.0 == b"often").unwrap().2.clone();
    assert_eq!((often(&want[0]).len(), often(&want[0])[1].clone()), (300, (2, 3, vec![0, 1, 2])));
    assert_eq!((often(&want[2]).len(), often(&want[2])[1].clone()), (300, (2, 1, vec![])));
    let one_by_one = take();
    assert_eq!(one_by_one.len(), 5, "{one_by_one:?}");
    // Together, in any order, with a field that has no word and one named twice.
    let together = index.reader().unwrap().searcher();
    let seg = together.segment_reader(0);
    take();
    seg.open_inverted_indexes(&[c, unused, b, a, b]).unwrap();
    assert_eq!(take(), [one_by_one[0].start..one_by_one[2].end], "a and b with one read, c not yet");
    assert!([list_of(seg, a), list_of(seg, b)] == [want[0].clone(), want[2].clone()], "a list that was opened with its neighbour is another one");
    assert!(take().is_empty());
    seg.open_inverted_indexes(&[a, b, c]).unwrap();
    assert!(take().is_empty(), "a and b are open, and c has no neighbour to be read with");
    assert!(list_of(seg, c) == want[4]);
    assert_eq!(take(), [one_by_one[4].clone()]);
    assert!([list_of(seg, tiny), list_of(seg, big)] == [want[1].clone(), want[3].clone()]);
    assert!(list_of(seg, unused).is_empty());
}

/// The bytes between the dictionaries of one read are counted together: two gaps that are each under 5% of them, and over
/// it in sum, end the read before the second one.
#[test]
fn many_small_gaps_do_not_add_up_in_one_read() {
    let root = tempfile::tempdir().unwrap();
    let mut schema = tantivy::schema::Schema::builder();
    let fields = ["a", "gap1", "b", "gap2", "c"].map(|name| schema.add_text_field(name, tantivy::schema::TEXT));
    let folder = Watched::new(root.path());
    let index = Index::create(folder.clone(), schema.build(), tantivy::IndexSettings { docstore_compression: tantivy::store::Compressor::None, ..Default::default() }).unwrap();
    let mut writer = one_writer(&index);
    let mut doc = tantivy::TantivyDocument::default();
    for (field, words) in fields.into_iter().zip([2000, 150, 2000, 200, 2000]) {
        doc.add_text(field, words_of(field, words));
    }
    writer.add_document(doc).unwrap();
    writer.commit().unwrap();
    let take = || std::mem::take(&mut folder.seen.lock().unwrap().term_reads);
    let alone = index.reader().unwrap().searcher();
    take();
    fields.iter().for_each(|f| assert!(!list_of(alone.segment_reader(0), *f).is_empty()));
    let at = take();
    let [a, gap1, b, gap2, c] = [0, 1, 2, 3, 4].map(|i| at[i].len());
    assert!(gap1 * 20 < a + b && gap2 * 20 < a + b + c && (gap1 + gap2) * 20 > a + b + c, "the sizes of this test: {at:?}");
    let together = index.reader().unwrap().searcher();
    take();
    together.segment_reader(0).open_inverted_indexes(&[fields[0], fields[2], fields[4]]).unwrap();
    assert_eq!(take(), [at[0].start..at[2].end]);
}

/// Two merges of one segment: the second to end is not taken (Tantivy does not look if a segment is in a merge when
/// `IndexWriter::merge` is called). When it has ended, the folder holds the files of the segment of the first one
/// only: not the new segment of the merge that lost, and not the old segment, which that merge kept alive while the
/// first one collected the garbage. Tantivy 0.27 left both until the next commit.
#[test]
fn a_merge_that_lost_leaves_no_file() {
    let segment_files = |folder: &Path| -> BTreeSet<String> {
        let names = names(folder).into_iter().filter(|n| n.split('.').next().is_some_and(|stem| stem.len() == 32));
        names.map(|n| n[..32].to_string()).collect()
    };
    let mut both_ran = 0;
    for round in 0..40 {
        let root = tempfile::tempdir().unwrap();
        let mut schema = tantivy::schema::Schema::builder();
        let text = schema.add_text_field("text", tantivy::schema::TEXT | tantivy::schema::STORED);
        let index = Index::create(MmapDirectory::open(root.path()).unwrap(), schema.build(), tantivy::IndexSettings::default()).unwrap();
        let mut writer = one_writer(&index);
        for n in 0..3_000 {
            writer.add_document(tantivy::doc!(text => format!("made-up n{n} {}", "word ".repeat(100)))).unwrap();
        }
        writer.commit().unwrap();
        writer.delete_term(Term::from_field_text(text, "n7"));
        writer.commit().unwrap();
        let old = index.searchable_segment_ids().unwrap();
        assert_eq!(old.len(), 1);
        let (first, second) = (writer.merge(&old), writer.merge(&old));
        // While both run, or after the first has ended: asked between two steps, never a wrong "no".
        let lost_seen = writer.lost_merges().wait().unwrap();
        let results = [first.wait(), second.wait()];
        let taken: Vec<_> = results.iter().flatten().flatten().map(|meta| meta.id().uuid_string()).collect();
        assert_eq!(taken.len(), 1, "round {round}: one merge is taken: {results:?}");
        let lost = results.iter().find_map(|r| r.as_ref().err()).unwrap().to_string();
        assert!(!writer.lost_merges().wait().unwrap(), "round {round}: both merges have ended");
        let listed: BTreeSet<String> = index.searchable_segment_ids().unwrap().iter().map(|id| id.uuid_string()).collect();
        assert_eq!(listed, taken.iter().cloned().collect());
        assert_eq!(segment_files(root.path()), listed, "round {round}: files of a segment that the list does not name ({lost})");
        // The second merge started (its segment was still in the list): it ran next to the first, and lost.
        both_ran += usize::from(lost.contains("could not be found in the SegmentManager"));
        let _ = lost_seen;
        drop(writer);
    }
    assert!(both_ran >= 10, "the two merges ran next to each other in {both_ran} of 40 rounds only");
}
