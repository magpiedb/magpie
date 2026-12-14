//! What a search of words holds in memory (src/word.rs, D688): everything that grows with the query or with a list is
//! reserved in the budget of the store before it is made, and goes back. The allocator of this file counts what the
//! thread of the test makes while `watch` runs, in pieces of 1,000 bytes or more; one test runs at a time.
//!
//! WARM, on purpose: the dictionaries of a field, the cache of the packed blocks and the windows and cursors that lie
//! idle have rules of their own (`packed::Cache`, `word::DESKS`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};

use magpiedb::*;
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::query::EnableScoring;

struct Counting;

const LEAST: usize = 1_000;
thread_local!(static ON: Cell<bool> = const { Cell::new(false) });
/// The blocks that were made while `ON` and are there still (0: a free place), and their bytes.
static AT: [AtomicUsize; 8_192] = [const { AtomicUsize::new(0) }; 8_192];
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() && l.size() >= LEAST && ON.try_with(Cell::get).unwrap_or(false) {
            let free = AT.iter().find(|a| a.compare_exchange(0, p as usize, Relaxed, Relaxed).is_ok());
            assert!(free.is_some(), "more blocks than this test can follow");
            BLOCKS.fetch_add(1, Relaxed);
            PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.size() >= LEAST && BLOCKS.load(Relaxed) > 0 && AT.iter().any(|a| a.compare_exchange(p as usize, 0, Relaxed, Relaxed).is_ok()) {
            LIVE.fetch_sub(l.size(), Relaxed);
            BLOCKS.fetch_sub(1, Relaxed);
        }
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

static ONE: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `f`, counted: what it gives, and the most bytes that were there at one time.
fn watch<T>(f: impl FnOnce() -> T) -> (T, usize) {
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    ON.set(true);
    let out = f();
    ON.set(false);
    (out, PEAK.load(Relaxed))
}

fn open(tag: &str) -> (Store, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!("magpie-words-memory-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let opts = Options { pieces: false, commit_interval: None, durability: Durability::None, ..Default::default() };
    (Store::open(&d, opts).unwrap(), d)
}

fn word(w: impl Into<String>) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

/// The most bytes that were ever reserved in the store, and those of now.
fn reserved(st: &Store) -> [usize; 2] {
    ["high", "reserved"].map(|k| testing::ledger(st)["r"][k].as_u64().unwrap() as usize)
}

const ASKED: usize = 0;
const PASS: usize = 3;
const NO_ROOM: usize = 4;

/// A text of 3,000 words: what is known of each word is reserved before it is kept, also when the last word is nowhere.
/// With no room the query of before answers. And the windows and cursors that lie idle after it are small ones.
#[test]
fn thousands_of_words() {
    let _one = alone();
    let (st, d) = open("many");
    let text: String = (0..3_000).map(|i| format!("k{i:04} ")).collect();
    let mut a = Span::new("t", "a", "llm", 1);
    a.input = text.clone();
    st.write(vec![a, Span::new("t", "b", "llm", 2)]).unwrap();
    st.commit().unwrap();
    let s = internals::searcher(&internals::open_index(testing::live(&d)).unwrap()).unwrap();
    let weight = |f: &Filter| testing::query(&st, f).unwrap().weight(EnableScoring::disabled_from_searcher(&s)).unwrap();
    // The last word of the order in which they are asked is not there.
    let miss = weight(&word(format!("{text}zzz")));
    let (n, peak) = watch(|| miss.count(s.segment_reader(0)).unwrap());
    let [high, now] = reserved(&st);
    println!("a miss: {peak} bytes, {high} reserved");
    assert_eq!((n, now), (0, 0));
    assert!(peak > 500_000 && peak <= high, "{peak} bytes, {high} reserved");
    let all = weight(&word(text));
    let (scorer, peak) = watch(|| all.scorer(s.segment_reader(0), 1.0).unwrap());
    assert_eq!(scorer.doc(), 0);
    let [high, now] = reserved(&st);
    println!("a pass: {peak} bytes, {high} reserved, {now} held");
    assert!(peak > 3_000_000 && peak <= high && LIVE.load(Relaxed) <= now, "{peak} bytes, {high} reserved");
    watch(|| drop(scorer));
    assert_eq!(testing::state_used(&st), 0);
    let idle = LIVE.load(Relaxed);
    println!("idle: {idle} bytes");
    assert!(idle <= 640 * 1024 / 16, "one of 16 places, 0.6 MB in all: {idle}");
    // One byte of room: the query of before, and nothing of the pass.
    let before = testing::word_counts(&st);
    testing::state_budget(&st, 1);
    for (w, n) in [(&miss, 0), (&all, 1)] {
        assert_eq!(w.count(s.segment_reader(0)).unwrap(), n);
    }
    let after = testing::word_counts(&st);
    assert_eq!([ASKED, PASS, NO_ROOM].map(|i| after[i] - before[i]), [2, 0, 2], "{after:?}");
    assert_eq!(reserved(&st)[1], 0);
    drop((miss, all, s));
    st.close().unwrap();
    std::fs::remove_dir_all(d).unwrap();
}

/// Lists longer than a packed block: the read of one makes a copy of it. Each copy is reserved before it is made, for
/// one list alone, for two, and for 256 passes of one call, which together have more than a call may hold.
#[test]
fn long_lists() {
    let _one = alone();
    // A segment made by hand, with the words alone.
    let (store, path) = open("by-hand");
    store.close().unwrap();
    let lock = internals::writer_lock(&path).unwrap();
    let index = internals::open_index(testing::live(&path)).unwrap();
    let input = index.schema().get_field("input").unwrap();
    let mut writer: tantivy::IndexWriter = index.writer_with_num_threads(1, 80_000_000).unwrap();
    let docs = 240_000;
    for i in 0..docs {
        let mut doc = tantivy::TantivyDocument::new();
        if i % 2 == 0 {
            doc.add_text(input, format!("red blue k{}", (i / 2) % 256));
        }
        writer.add_document(doc).unwrap();
    }
    writer.commit().unwrap();
    writer.wait_merging_threads().unwrap();
    let s = internals::searcher(&index).unwrap();
    let seg = s.segment_reader(0);
    assert_eq!((s.segment_readers().len(), seg.max_doc()), (1, docs));
    let inv = seg.inverted_index(input).unwrap();
    let list = inv.terms().get("red").unwrap().unwrap().postings_range.len();
    assert!(list > 20_000, "{list}: more than one packed block");
    let (st, d) = open("asks");
    let weight = |f: &Filter| testing::query(&st, f).unwrap().weight(EnableScoring::disabled_from_searcher(&s)).unwrap();
    for (text, copies) in [("red", 1), ("red blue", 2)] {
        let w = weight(&word(text));
        drop(w.scorer(seg, 1.0).unwrap()); // an idle desk, the blocks
        let before = LIVE.load(Relaxed);
        let (scorer, peak) = watch(|| w.scorer(seg, 1.0).unwrap());
        let now = testing::state_used(&st);
        println!("{text}: {peak} bytes, {now} reserved");
        assert!(peak - before >= copies * list && peak - before <= now, "{text}: {peak} bytes, {now} reserved");
        drop(scorer);
        assert_eq!(testing::state_used(&st), 0);
    }
    let ors = (0..256).map(|i| word(format!("red blue k{i}"))).collect();
    let w = weight(&Filter { or: Some(ors), ..Default::default() });
    let before = testing::word_counts(&st);
    let mut scorer = w.scorer(seg, 1.0).unwrap();
    let after = testing::word_counts(&st);
    let (passes, refused, now) = (after[PASS] - before[PASS], after[NO_ROOM] - before[NO_ROOM], testing::state_used(&st));
    println!("256 passes: {passes} with room, {refused} with none, {now} reserved");
    assert!(passes + refused == 256 && passes > 50 && refused > 10);
    assert!(now >= passes as usize * 2 * list && now <= 16 << 20, "{now} reserved");
    assert_eq!(scorer.count_including_deleted(), docs / 2);
    drop((scorer, w));
    assert_eq!(testing::state_used(&st), 0);
    drop((inv, s, index, lock));
    st.close().unwrap();
    std::fs::remove_dir_all(path).unwrap();
    std::fs::remove_dir_all(d).unwrap();
}

/// A folder over the local files that gives an owned copy for each read, as the folder of S3 does, and that fails
/// once: 1: the next read of a whole column of `COLUMN` bytes, 2: the next read of a list.
#[derive(Clone, Debug)]
struct Owned(MmapDirectory, bool);

#[derive(Debug)]
struct OwnedFile(Arc<dyn FileHandle>, Option<&'static str>);

static FAIL: AtomicUsize = AtomicUsize::new(0);
static COLUMN: AtomicUsize = AtomicUsize::new(0);

impl tantivy::HasLen for OwnedFile {
    fn len(&self) -> usize {
        self.0.len()
    }
}

impl FileHandle for OwnedFile {
    fn read_bytes(&self, r: std::ops::Range<usize>) -> std::io::Result<OwnedBytes> {
        let what = match self.1 {
            Some("fast") if r.len() == COLUMN.load(Relaxed) => 1,
            Some("idx") => 2,
            _ => 3,
        };
        if FAIL.compare_exchange(what, 0, Relaxed, Relaxed).is_ok() {
            return Err(std::io::Error::other("a read that fails"));
        }
        Ok(OwnedBytes::new(self.0.read_bytes(r)?.as_slice().to_vec()))
    }
}

impl tantivy::Directory for Owned {
    fn get_file_handle(&self, p: &std::path::Path) -> std::result::Result<Arc<dyn FileHandle>, OpenReadError> {
        let kind = ["fast", "idx"].into_iter().find(|e| self.1 && p.extension().is_some_and(|x| x == *e));
        Ok(Arc::new(OwnedFile(self.0.get_file_handle(p)?, kind)))
    }
    fn delete(&self, p: &std::path::Path) -> std::result::Result<(), DeleteError> {
        self.0.delete(p)
    }
    fn exists(&self, p: &std::path::Path) -> std::result::Result<bool, OpenReadError> {
        self.0.exists(p)
    }
    fn open_write(&self, p: &std::path::Path) -> std::result::Result<WritePtr, OpenWriteError> {
        self.0.open_write(p)
    }
    fn atomic_read(&self, p: &std::path::Path) -> std::result::Result<Vec<u8>, OpenReadError> {
        self.0.atomic_read(p)
    }
    fn atomic_write(&self, p: &std::path::Path, b: &[u8]) -> std::io::Result<()> {
        self.0.atomic_write(p, b)
    }
    fn sync_directory(&self) -> std::io::Result<()> {
        self.0.sync_directory()
    }
    fn acquire_lock(&self, l: &Lock) -> std::result::Result<DirectoryLock, LockError> {
        self.0.acquire_lock(l)
    }
    fn watch(&self, c: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.0.watch(c)
    }
}

/// A read of the column of times or of a list that fails is the error of the search. Nothing stays reserved for it, the
/// next search is right, and the column stays open in the budget of the store only while it has the room.
#[test]
fn a_read_that_fails() {
    let _one = alone();
    let (st, d) = open("fails");
    let span = |i: i64| {
        let mut s = Span::new("t", format!("s{i}"), "llm", (i * 127) % 5_000);
        // Other words, so that the two lists are not in the first or the last block of the file: those are in the cache.
        s.input = (0..5).map(|j| format!("a{i}q{j} z{i}q{j} ")).collect();
        if i % 2 == 0 {
            s.input.push_str("blue red");
        }
        s
    };
    st.write((0..5_000).map(span)).unwrap();
    st.close().unwrap();
    let live = testing::live(&d);
    let s = internals::searcher(&internals::open_index(&live).unwrap()).unwrap();
    assert_eq!(s.segment_readers().len(), 1);
    let column = s.segment_reader(0).fast_fields().dynamic_column_handles("started_at").unwrap()[0].num_bytes().get_bytes() as usize;
    drop(s);
    COLUMN.store(column, Relaxed);
    let st = Store::open_on(Owned(MmapDirectory::open(&live).unwrap(), true), Owned(MmapDirectory::open(live.join("traces")).unwrap(), false)).unwrap();
    let f = Filter { from: Some(500), to: Some(1_500), ..word("blue red") };
    let mut kept = 0;
    for what in [1, 2] {
        FAIL.store(what, Relaxed);
        let e = st.count(&f).unwrap_err().to_string();
        assert!(e.contains("a read that fails") && FAIL.load(Relaxed) == 0, "{what}: {e}");
        kept = testing::state_used(&st);
        assert_eq!(kept > 0, what == 2, "only the column, when it was read");
    }
    assert!(kept > column && kept < 3 * column, "{kept} for a column of {column}");
    for budget in [0, kept - 1] {
        testing::state_budget(&st, budget);
        for _ in 0..2 {
            assert_eq!(st.count(&f).unwrap(), 500);
            assert_eq!(testing::state_used(&st), if budget == 0 { kept } else { 0 });
        }
    }
    drop(st);
    std::fs::remove_dir_all(d).unwrap();
}
