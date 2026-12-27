//! B3 of the reviews of gates 4 and 4b (the re-review of `66a4ba7`, MAJOR 2): the check "a text of this segment has
//! a recipe" on a COLD segment (no kept columns yet: a new open, a new segment, a part dropped from the reader state)
//! read the columnar's directory and opened the recipe column before any charge: 2 reads of the `.fast` file with a
//! fuel of 1 and nothing paid. Here a Directory of a test counts the reads of `.fast` files AT the file, on a store
//! opened again for each measure (cold): with no charge of the directory in the fuel log, no `.fast` file is read.
//! And the answers stay those of pieces off (Adaptive, cold, any fuel).

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};

use magpiedb::testing::Narrow;
use magpiedb::*;
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr};

/// The reads of the span folder's `.fast` files while `ON`, and their bytes (only the stores of the first test are
/// opened through the counting Directory).
static ON: AtomicBool = AtomicBool::new(false);
static READS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

/// The names of the files that were read, in the order of the reads.
type Names = Arc<Mutex<Vec<String>>>;

/// A folder whose `.fast` files are counted (`count`: the span folder only; the traces folder is not), and that writes
/// the name of a file down at each read when it has a list.
#[derive(Clone, Debug)]
struct Counted(MmapDirectory, bool, Option<Names>);

#[derive(Debug)]
struct CountedFile {
    inner: Arc<dyn FileHandle>,
    fast: bool,
    name: Option<(Names, String)>,
}

impl tantivy::HasLen for CountedFile {
    fn len(&self) -> usize {
        self.inner.len()
    }
}

impl FileHandle for CountedFile {
    fn read_bytes(&self, r: std::ops::Range<usize>) -> std::io::Result<OwnedBytes> {
        if self.fast && ON.load(Relaxed) {
            READS.fetch_add(1, Relaxed);
            BYTES.fetch_add(r.len(), Relaxed);
        }
        if let Some((names, name)) = &self.name {
            names.lock().unwrap().push(name.clone());
        }
        self.inner.read_bytes(r)
    }
}

impl tantivy::Directory for Counted {
    fn get_file_handle(&self, p: &std::path::Path) -> std::result::Result<Arc<dyn FileHandle>, OpenReadError> {
        let name = self.2.as_ref().map(|names| (names.clone(), p.display().to_string()));
        Ok(Arc::new(CountedFile { inner: self.0.get_file_handle(p)?, fast: self.1 && p.extension().is_some_and(|x| x == "fast"), name }))
    }
    fn acquire_lock(&self, l: &Lock) -> std::result::Result<DirectoryLock, LockError> {
        self.0.acquire_lock(l)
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
    fn watch(&self, c: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.0.watch(c)
    }
}

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-cold-reads-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The store opened again through the counting Directory: every segment is cold.
fn cold(d: &std::path::Path) -> Result<Store> {
    let open = |p: std::path::PathBuf, count: bool| Counted(MmapDirectory::open(p).expect("a folder of the store"), count, None);
    Store::open_on(open(magpiedb::testing::live(&magpiedb::testing::live(&d)), true), open(magpiedb::testing::live(&d).join("traces"), false))
}

/// One count of `f` on a cold open of `d`: (its result, the reads of `.fast` files, their bytes, the charges).
fn measured(d: &std::path::Path, f: &Filter, policy: Narrow, fuel: u64) -> Result<(Result<u64>, usize, usize, Vec<(String, u64)>)> {
    let st = cold(d)?;
    testing::narrow(&st, policy);
    testing::narrow_fuel(&st, fuel);
    testing::log_fuel(&st, true);
    READS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    ON.store(true, Relaxed);
    let got = st.count(f);
    ON.store(false, Relaxed);
    let log = testing::fuel_log(&st);
    st.close()?;
    Ok((got, READS.load(Relaxed), BYTES.load(Relaxed), log))
}

#[test]
fn a_cold_recipe_check_reads_nothing_before_its_charge() -> Result<()> {
    let dirs = [dir("on"), dir("off")];
    let opts = Options { pieces: false, commit_interval: None, durability: Durability::None, ..Default::default() };
    // The re-review's store: a seed of trace `plain` with pieces off; then, with pieces on, a chat whose second call
    // points to the first, and a short span of `plain` written whole: one segment with both.
    for d in &dirs {
        let st = Store::open(d, opts.clone())?;
        st.write(vec![Span::new("plain", "seed", "gen", 0)])?;
        st.commit()?;
        st.close()?;
    }
    let history: String = (0..600).map(|i| format!("chatword{i} ")).collect();
    let mut a = Span::new("chat", "c0", "gen", 1_000);
    a.input = history.clone();
    let mut b = Span::new("chat", "c1", "gen", 1_001);
    b.input = format!("{history}new words");
    let mut c = Span::new("plain", "long", "gen", 1_002);
    c.input = "alpha beta".into();
    for (d, pieces) in dirs.iter().zip([true, false]) {
        let st = Store::open(d, Options { pieces, ..opts.clone() })?;
        st.write(vec![a.clone(), b.clone(), c.clone()])?;
        st.commit()?;
        if pieces {
            assert!(testing::pieces_of(&st)?.iter().any(|p| p.span_id == "c1" && p.texts[0].has_recipe), "the chat points");
        }
        st.close()?;
    }
    let off = Store::open(&dirs[1], Options { read_only: true, ..Default::default() })?;
    let queries = [
        Filter { trace_id: Some("plain".into()), text: Some(Text::phrase("alpha beta")), ..Default::default() },
        Filter { trace_id: Some("chat".into()), text: Some(Text::phrase("chatword10 chatword11 chatword12")), ..Default::default() },
    ];
    let mut bad = Vec::new();
    // 1. The re-review's case: fuel 1, the policy Direct (no fallback: the stop is an error), a cold segment.
    let (got, reads, bytes, log) = measured(&dirs[0], &queries[0], Narrow::Direct, 1)?;
    match &got {
        Err(e) if e.to_string().contains("no fuel") => {}
        other => bad.push(format!("fuel 1, Direct: the answer {other:?}, not the stop for no fuel")),
    }
    if reads > 0 {
        bad.push(format!("fuel 1, Direct: {reads} reads of .fast files ({bytes} bytes) with the charges {log:?}"));
    }
    // 2. A sweep of the fuel on cold opens. Direct: when no charge of the directory was paid, no `.fast` file was
    // read (after a stop of the direct path, Adaptive's whole answer reads columns with no meter, by design: it is
    // not measured here). Adaptive: the answer of pieces off at every fuel.
    // Also fuels at and above one DIRECTORY charge (16,352 steps for `r_in`): one step too few, exactly one, enough
    // for two, and more (the re-check of `a0d253e`: every fuel of the sweep was below one charge).
    let (mut charged, mut stopped, mut paid_then_stopped) = (0, 0, 0);
    for f in &queries {
        let want = off.count(f)?;
        for fuel in (1..4_000).step_by(157).chain([16_351, 16_352, 40_000, 100_000, 0]) {
            let (got, reads, bytes, log) = measured(&dirs[0], f, Narrow::Direct, fuel)?;
            stopped += usize::from(got.is_err());
            let looks = log.iter().filter(|(p, _)| p == "Directory").count();
            charged += looks;
            paid_then_stopped += usize::from(looks > 0 && got.is_err());
            if looks == 0 && reads > 0 {
                bad.push(format!("{f:?}, fuel {fuel}, Direct: {reads} reads of .fast files ({bytes} bytes) and no charge of the directory: {log:?}"));
            }
            let (got, ..) = measured(&dirs[0], f, Narrow::Adaptive, fuel)?;
            match got {
                Ok(n) if n == want => {}
                other => bad.push(format!("{f:?}, fuel {fuel}, Adaptive: the answer {other:?}, pieces off {want}")),
            }
        }
    }
    assert!(charged > 0 && stopped > 0, "the sweep paid for the directory at some fuel ({charged}) and stopped at some ({stopped})");
    assert!(paid_then_stopped > 0, "some fuel paid a check and then stopped: the reads of a paid check, not of the next");
    assert!(bad.is_empty(), "{} cases, the first:\n{}", bad.len(), bad.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
    off.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The check of the recipes is paid ONCE for a segment, not on every call (the suites after the fix above:
/// `model_rebuild` seed 7022, a store of many small segments, ran out of fuel on Direct: the check costs a DIRECTORY
/// charge, 16,352 steps, for each field of each segment with no recipe, on every call). A segment never changes, so
/// the reader state keeps its answer. Three segments with no recipe (written with pieces off) and one with a
/// pointer; with a trace key nothing else of a warm call looks a column up: the second call pays no DIRECTORY.
#[test]
fn the_check_of_the_recipes_is_paid_once_for_a_segment() -> Result<()> {
    let dirs = [dir("once-on"), dir("once-off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let mut stores = Vec::new();
    for (d, pieces) in dirs.iter().zip([true, false]) {
        let st = Store::open(d, Options { pieces: false, ..opts.clone() })?;
        for i in 0..3 {
            st.write(vec![Span::new("plain", &format!("seed{i}"), "gen", i)])?;
            st.commit()?;
        }
        st.close()?;
        let st = Store::open(d, Options { pieces, ..opts.clone() })?;
        let history: String = (0..600).map(|i| format!("chatword{i} ")).collect();
        let mut a = Span::new("chat", "c0", "gen", 1_000);
        a.input = history.clone();
        let mut b = Span::new("chat", "c1", "gen", 1_001);
        b.input = format!("{history}new words");
        let mut c = Span::new("plain", "long", "gen", 1_002);
        c.input = "alpha beta".into();
        st.write(vec![a, b, c])?;
        st.commit()?;
        stores.push(st);
    }
    let (on, off) = (&stores[0], &stores[1]);
    let n = on.segments()?.iter().filter(|s| s.index == "spans").count();
    assert_eq!(n, 4, "three segments with no recipe and one with");
    assert!(testing::pieces_of(on)?.iter().any(|p| p.span_id == "c1" && p.texts[0].has_recipe), "the chat points");
    let f = Filter { trace_id: Some("plain".into()), text: Some(Text::phrase("alpha beta")), ..Default::default() };
    let want = off.count(&f)?;
    let mut looks = Vec::new();
    for call in 0..3 {
        testing::log_fuel(on, true);
        assert_eq!(on.count(&f)?, want, "call {call}");
        looks.push(testing::fuel_log(on).iter().filter(|(p, _)| p == "Directory").count());
        testing::log_fuel(on, false);
    }
    assert!(looks[0] >= 6, "the first call checks the three segments with no recipe, both fields: {looks:?}");
    assert_eq!(&looks[1..], &[0, 0], "a later call looks no column up: {looks:?}");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// On S3 every part of a file is a request. A cold read of one span reads the span and its owners: of the other segments
/// only the word lists, to see that the trace is not there. Before F198 it read the head of the `.idx` file and the times
/// of every segment, also of those with no span of the trace, and with pieces on it looked for the owners in all of them.
#[test]
fn a_cold_read_of_one_span_asks_nothing_of_the_other_segments() -> Result<()> {
    let history: String = (0..4_000).map(|i| format!("chatword{i} ")).collect();
    let call = |i: usize| Span { input: history[..history.len() * (i + 1) / 4].into(), ..Span::new("chat", &format!("c{i}"), "gen", 1_000 + i as i64) };
    let mut asked = Vec::new();
    for pieces in [true, false] {
        let d = dir(&format!("one-span-{pieces}"));
        let st = Store::open(&d, Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() })?;
        // Three segments of the same hour with nothing of the chat (enough words that the head and the end of a file are
        // in two blocks), one with three calls of it, one with the last call.
        let words: String = (0..20_000).map(|i| format!("plain{i} ")).collect();
        for i in 0..3 {
            st.write(vec![Span { input: words.clone().into(), ..Span::new("plain", &format!("s{i}"), "gen", 1_000 + i) }])?;
            st.commit()?;
        }
        st.write((0..3).map(call).collect::<Vec<Span>>())?;
        st.commit()?;
        st.write(vec![call(3)])?;
        st.commit()?;
        assert_eq!(st.segments()?.iter().filter(|s| s.index == "spans").count(), 5);
        let points = |id: &str| testing::pieces_of(&st).unwrap().iter().any(|p| p.span_id == id && p.texts[0].has_recipe);
        assert_eq!((points("c2"), points("c3")), (pieces, pieces), "the calls point to the ones before them");
        st.close()?;
        // How many files of a kind the read of a span reads, on a store that was only opened.
        let read = |i: usize| -> Result<[usize; 4]> {
            let names = Names::default();
            let open = |p: std::path::PathBuf| Counted(MmapDirectory::open(p).expect("a folder of the store"), false, Some(names.clone()));
            let st = Store::open_on(open(testing::live(&d)), open(testing::live(&d).join("traces")))?;
            names.lock().unwrap().clear();
            assert_eq!(st.get_span("chat", &format!("c{i}"))?, Some(call(i)), "pieces {pieces}");
            let files: std::collections::BTreeSet<String> = names.lock().unwrap().drain(..).collect();
            Ok(["term", "idx", "fast", "store"].map(|kind| files.iter().filter(|name| name.ends_with(kind)).count()))
        };
        asked.push((read(2)?, read(3)?));
        std::fs::remove_dir_all(d)?;
    }
    // [word lists, posting lists, columns, documents].
    assert_eq!(asked[1], ([5, 0, 1, 1], [5, 0, 1, 1]), "pieces off");
    assert_eq!(asked[0].0, asked[1].0, "pieces on, the owners in the segment of the span: the files of pieces off");
    // The owners of the last call are in the other segment of the chat: its documents, and the columns of it and of the
    // three other segments at most (their times; which of them come first in the list is chance).
    let [term, idx, fast, store] = asked[0].1;
    assert!([term, idx, store] == [5, 0, 2] && (2..=5).contains(&fast), "pieces on, the owners in another segment: {:?}", asked[0].1);
    Ok(())
}
