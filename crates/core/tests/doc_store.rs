//! The doc store of both indexes (D-ds-1 to D-ds-4, F-docstore): the zstd level of the blocks that each index
//! writes, what a merge does with the blocks of its segments, and that blocks of an older level stay readable.
//!
//! A `.store` file (Tantivy 0.27 `store/writer.rs`, `store/compression_zstd_block.rs`, `store/footer.rs`): blocks
//! from byte 0, each a u32 LE (its bytes before compression) and one zstd frame; then the skip index; then the doc
//! store footer (28 bytes: version, the offset where the blocks end, the compressor id); then the file footer of the
//! managed directory (JSON, its u32 length, the u32 magic 1337). A zstd frame does not say its level. The tests find
//! the level of a block by compressing its bytes again with Tantivy's call (`zstd::bulk`, the same crate and C
//! library as Tantivy in this build): one level gives the same frame, byte for byte.
//!
//! A merge (Tantivy 0.27 `store/plugin.rs` lines 75-93): a segment with no deletes and at least 6 blocks, of the
//! same compressor kind (zstd is one kind, whatever the level), is STACKED: its compressed blocks are copied as they
//! are, so they keep their level and their size. Every other segment (deletes, fewer than 6 blocks, another kind) is
//! read document by document and compressed again with the writer's settings. A store sorted by trace compresses
//! again only when the merge reorders its documents (lines 47-74); sorted segments with disjoint, ordered trace ranges
//! get the plain concatenated mapping (`indexer/merger.rs` 512-520) and follow the rule above. No setting of Tantivy
//! 0.27 makes a merge compress every block again: `StorePlugin` is built in.
//!
//! The ignored test `q4_block_reads` is a measuring tool: the doc store blocks that the 20 traces of Q4 read.
//!
//! ```sh
//! DISK_STORE=<store> DISK_TRUTH=<data>/truth.json [DISK_OUT=<file>] cargo test --release -p magpiedb --test doc_store q4_block_reads -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use magpiedb::{Compression, DeleteTraces, Durability, Options, Span, Store};
use serde_json::{json, Value};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::HasLen;

/// The level of the stored spans (`Options::default().compression`) and of the traces index (`TRACES_DOC_STORE` in
/// `store.rs`), D-ds-1.
const SPANS_LEVEL: i32 = 19;
const TRACES_LEVEL: i32 = 19;
/// The levels before D-ds-1 (D74, D72): a store written by an older build has blocks of these.
const OLD_SPANS_LEVEL: i32 = 9;
const OLD_TRACES_LEVEL: i32 = 3;

fn base() -> Options {
    Options { durability: Durability::None, commit_interval: None, pieces: false, ..Options::default() }
}

/// Made-up words from a fixed seed: text that compresses, and differently at each level.
struct Words(u64);

impl Words {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn text(&mut self, bytes: usize) -> String {
        const SYL: [&str; 16] = ["ka", "lo", "mi", "ne", "su", "ta", "ro", "vi", "pe", "da", "go", "hu", "ji", "ze", "wa", "xo"];
        let mut s = String::with_capacity(bytes + 16);
        while s.len() < bytes {
            // A word of 1 to 4 syllables; the first 512 words are much more frequent than the rest.
            let w = if self.next() % 4 == 0 { self.next() % 65_536 } else { self.next() % 512 };
            for i in 0..1 + w % 4 {
                s.push_str(SYL[((w >> (4 * i)) % 16) as usize]);
            }
            s.push(' ');
        }
        s
    }
}

fn span(trace: &str, id: &str, at: i64, input: String) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    s.name = format!("step {id}");
    s.ended_at = Some(at + 40);
    s.input = input;
    s.output = format!("answer of {id}");
    s
}

/// `traces` traces of `per` spans, each span with about `bytes` bytes of input. Trace ids start with `tag`.
fn spans(w: &mut Words, tag: &str, traces: usize, per: usize, bytes: usize) -> Vec<Span> {
    let mut out = Vec::new();
    for t in 0..traces {
        for s in 0..per {
            out.push(span(&format!("{tag}{t:05}"), &format!("{tag}{t:05}s{s}"), 1_764_000_000_000 + (t * 1000 + s) as i64, w.text(bytes)));
        }
    }
    out
}

/// The byte ranges of the blocks of a `.store` file (see the head of this file).
fn blocks(file: &[u8]) -> Vec<Range<usize>> {
    let n = file.len();
    let u32_at = |i: usize| u32::from_le_bytes(file[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(u32_at(n - 4), 1337, "not a file of a managed directory");
    let body = n - 8 - u32_at(n - 8);
    // The doc store footer: version (u32), offset (u64), compressor id (u8), 15 bytes.
    let foot = body - 28;
    let end = u64::from_le_bytes(file[foot + 4..foot + 12].try_into().unwrap()) as usize;
    assert_eq!(file[foot + 12], 4, "the doc store is not zstd");
    let mut out = Vec::new();
    let mut at = 0;
    while at < end {
        let frame = zstd::zstd_safe::find_frame_compressed_size(&file[at + 4..end]).expect("a zstd frame");
        out.push(at..at + 4 + frame);
        at += 4 + frame;
    }
    assert_eq!(at, end, "the frames do not end where the footer says");
    out
}

/// The bytes before compression of one block, and whether `level` gives its frame byte for byte.
fn decoded(block: &[u8]) -> Vec<u8> {
    let raw = u32::from_le_bytes(block[..4].try_into().unwrap()) as usize;
    let d = zstd::bulk::decompress(&block[4..], raw).unwrap();
    assert_eq!(d.len(), raw);
    d
}

fn is_level(block: &[u8], decoded: &[u8], level: i32) -> bool {
    zstd::bulk::compress(decoded, level).unwrap() == block[4..]
}

/// The level of a block among `tries`, for a message.
fn level_of(block: &[u8], tries: &[i32]) -> Option<i32> {
    let d = decoded(block);
    tries.iter().copied().find(|l| is_level(block, &d, *l))
}

/// The `.store` files of the live segments of one index folder (its `meta.json`).
fn store_files(index: &Path) -> Vec<PathBuf> {
    let meta: Value = serde_json::from_slice(&std::fs::read(index.join("meta.json")).unwrap()).unwrap();
    meta["segments"].as_array().unwrap().iter().map(|s| index.join(format!("{}.store", s["segment_id"].as_str().unwrap().replace('-', "")))).collect()
}

/// A new store writes the blocks of its stored spans at `SPANS_LEVEL` and those of its traces index at
/// `TRACES_LEVEL`, with the default options. Before D-ds-1 they were 9 and 3: this test failed there.
#[test]
fn each_index_writes_its_blocks_at_its_level() {
    let dir = tempfile::Builder::new().prefix("magpie-docstore-level-").tempdir().unwrap();
    let st = Store::open(dir.path(), base()).unwrap();
    let mut w = Words(7);
    // About 2.4 MB of text: at least two blocks of 1 MiB; 2,000 summaries: many blocks of 16 KiB.
    st.write(spans(&mut w, "t", 2000, 3, 400)).unwrap();
    st.commit().unwrap();
    st.close().unwrap();
    let mut wrong = Vec::new();
    for (name, index, want, old, at_least) in [("spans", dir.path().to_path_buf(), SPANS_LEVEL, OLD_SPANS_LEVEL, 2), ("traces", dir.path().join("traces"), TRACES_LEVEL, OLD_TRACES_LEVEL, 5)] {
        let (mut n, mut told_apart, mut levels) = (0, false, BTreeMap::<String, usize>::new());
        for f in store_files(&index) {
            let file = std::fs::read(&f).unwrap();
            for b in blocks(&file) {
                let block = &file[b];
                let d = decoded(block);
                if !is_level(block, &d, want) {
                    *levels.entry(format!("{:?}", level_of(block, &[OLD_SPANS_LEVEL, OLD_TRACES_LEVEL, 15]))).or_default() += 1;
                }
                told_apart |= zstd::bulk::compress(&d, want).unwrap() != zstd::bulk::compress(&d, old).unwrap();
                n += 1;
            }
        }
        assert!(n >= at_least, "{name}: {n} blocks, the test needs {at_least}");
        assert!(told_apart, "{name}: no block differs between level {want} and level {old}: the test cannot see a level");
        if !levels.is_empty() {
            wrong.push(format!("{name}: of {n} blocks, these are not at level {want} (level found: blocks): {levels:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("; "));
}

/// A store written at level 9 and then opened by a writer at level 19: one merge of all its span segments. The
/// segment with no deletes and at least 6 blocks is stacked (its frames are in the merged file byte for byte, still
/// at level 9); the small one is compressed again at 19; every span reads back.
#[test]
fn a_merge_copies_the_blocks_of_a_full_segment_and_packs_the_rest_again() {
    merge_case(false);
}

/// The same with a delete in the big segment: the merge reads it document by document and writes every block at
/// level 19; no block of level 9 is left.
#[test]
fn a_merge_packs_again_a_segment_with_deletes() {
    merge_case(true);
}

fn merge_case(delete: bool) {
    let dir = tempfile::Builder::new().prefix("magpie-docstore-merge-").tempdir().unwrap();
    // Blocks of 4 KiB, so that a small segment has many; no segment is merged by the store's own rule (each is
    // "finished" at once), so the only merge is the one of this test.
    let opts = |level: i32| Options { compression: Compression::Zstd(level), docstore_block_bytes: 4096, final_segment_bytes: 1, ..base() };
    let mut w = Words(11);
    let (big, small, new) = (spans(&mut w, "a", 120, 1, 600), spans(&mut w, "b", 3, 1, 600), spans(&mut w, "c", 40, 1, 600));
    let st = Store::open(dir.path(), opts(OLD_SPANS_LEVEL)).unwrap();
    st.write(big.clone()).unwrap();
    st.commit().unwrap();
    st.write(small.clone()).unwrap();
    st.commit().unwrap();
    st.close().unwrap();
    // The frames of the big segment, as written at level 9.
    let before = store_files(dir.path());
    assert_eq!(before.len(), 2, "two span segments");
    let frames_of = |f: &Path| -> Vec<Vec<u8>> {
        let file = std::fs::read(f).unwrap();
        blocks(&file).into_iter().map(|b| file[b].to_vec()).collect()
    };
    let mut old: Vec<Vec<Vec<u8>>> = before.iter().map(|f| frames_of(f)).collect();
    old.sort_by_key(|f| std::cmp::Reverse(f.len()));
    let (big_frames, small_frames) = (old[0].clone(), old[1].clone());
    assert!(big_frames.len() >= 6 && small_frames.len() < 6, "the big segment needs 6 blocks or more and the small one fewer: {} and {}", big_frames.len(), small_frames.len());
    assert!(big_frames.iter().chain(&small_frames).all(|b| level_of(b, &[OLD_SPANS_LEVEL]).is_some()), "the first writer wrote level 9");

    let st = Store::open(dir.path(), opts(SPANS_LEVEL)).unwrap();
    st.write(new.clone()).unwrap();
    st.commit().unwrap();
    let mut gone = None;
    if delete {
        let t = big[7].trace_id.clone();
        assert_eq!(st.delete_traces(&DeleteTraces::TraceIds(vec![t.clone()])).unwrap().spans_deleted, 1);
        gone = Some(t);
    }
    st.close().unwrap();

    // Merge every span segment into one, with the settings that a writer of this store applies (`open_index`).
    {
        let _lock = magpiedb::internals::writer_lock(dir.path()).unwrap();
        let mut index = magpiedb::internals::open_index(dir.path()).unwrap();
        index.settings_mut().docstore_compression = tantivy::store::Compressor::Zstd(tantivy::store::ZstdCompressor { compression_level: Some(SPANS_LEVEL) });
        index.settings_mut().docstore_blocksize = 4096;
        let mut iw: tantivy::IndexWriter = index.writer_with_num_threads(1, 64 << 20).unwrap();
        iw.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
        let ids = index.searchable_segment_ids().unwrap();
        assert_eq!(ids.len(), 3);
        iw.merge(&ids).wait().unwrap();
        iw.garbage_collect_files().wait().unwrap();
        iw.wait_merging_threads().unwrap();
    }
    let after = store_files(dir.path());
    assert_eq!(after.len(), 1, "one span segment after the merge");
    let merged = frames_of(&after[0]);
    let at_9: Vec<&Vec<u8>> = merged.iter().filter(|b| !is_level(b, &decoded(b), SPANS_LEVEL)).collect();
    assert!(at_9.iter().all(|b| level_of(b, &[OLD_SPANS_LEVEL]).is_some()), "a block is neither at 19 nor at 9");
    if delete {
        assert!(at_9.is_empty(), "a segment with deletes is compressed again: {} blocks of level 9 are left", at_9.len());
    } else {
        // Stacked: the frames of the big segment, in order and byte for byte, and no other frame of level 9.
        assert_eq!(at_9.len(), big_frames.len(), "only the frames of the big segment keep level 9");
        let start = merged.iter().position(|b| *b == big_frames[0]).expect("the first frame of the big segment is in the merged file");
        assert_eq!(&merged[start..start + big_frames.len()], &big_frames[..], "the big segment's frames are copied as they are");
        assert!(small_frames.iter().all(|f| !merged.contains(f)), "the small segment is compressed again");
    }

    // Every span reads back, from the blocks of both levels.
    let st = Store::open(dir.path(), opts(SPANS_LEVEL)).unwrap();
    let mut traces = 0;
    for s in big.iter().chain(&small).chain(&new) {
        let got = st.get_trace(&s.trace_id).unwrap();
        if gone.as_deref() == Some(s.trace_id.as_str()) {
            assert!(got.is_empty(), "the deleted trace is gone");
            continue;
        }
        assert_eq!(got.len(), 1);
        assert_eq!((&got[0].span_id, &got[0].input, &got[0].output), (&s.span_id, &s.input, &s.output));
        traces += 1;
    }
    assert_eq!(traces, big.len() + small.len() + new.len() - usize::from(delete));
    st.close().unwrap();
}

// ---------------------------------------------------------------- the measuring tool

/// The reads of `.store` files: (file, byte range) and how often.
type Reads = Arc<Mutex<BTreeMap<(String, usize, usize), u64>>>;

/// A folder of a store whose `.store` files log each read.
#[derive(Clone, Debug)]
struct Logged {
    inner: MmapDirectory,
    name: &'static str,
    reads: Reads,
}

#[derive(Debug)]
struct LoggedFile {
    inner: Arc<dyn FileHandle>,
    file: String,
    reads: Reads,
}

impl HasLen for LoggedFile {
    fn len(&self) -> usize {
        self.inner.len()
    }
}

impl FileHandle for LoggedFile {
    fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
        *self.reads.lock().unwrap().entry((self.file.clone(), r.start, r.end)).or_default() += 1;
        self.inner.read_bytes(r)
    }
}

fn read_only<T>() -> io::Result<T> {
    Err(io::Error::other("a measuring folder is read-only"))
}

impl Directory for Logged {
    fn get_file_handle(&self, p: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let inner = self.inner.get_file_handle(p)?;
        if p.extension().is_some_and(|e| e == "store") {
            return Ok(Arc::new(LoggedFile { inner, file: format!("{}/{}", self.name, p.display()), reads: self.reads.clone() }));
        }
        Ok(inner)
    }
    fn delete(&self, p: &Path) -> Result<(), DeleteError> {
        Err(DeleteError::IoError { io_error: Arc::new(read_only::<()>().unwrap_err()), filepath: p.to_path_buf() })
    }
    fn exists(&self, p: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(p)
    }
    fn open_write(&self, p: &Path) -> Result<WritePtr, OpenWriteError> {
        Err(OpenWriteError::IoError { io_error: Arc::new(read_only::<()>().unwrap_err()), filepath: p.to_path_buf() })
    }
    fn atomic_read(&self, p: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.inner.atomic_read(p)
    }
    fn atomic_write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        read_only()
    }
    fn sync_directory(&self) -> io::Result<()> {
        Ok(())
    }
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.inner.acquire_lock(lock)
    }
    fn watch(&self, cb: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.inner.watch(cb)
    }
}

/// `DISK_STORE=<store> DISK_TRUTH=<data>/truth.json [DISK_OUT=<file>]`: the doc store blocks that one run of Q4
/// (`get_trace` of each trace of `q4_traces`, in a fresh read-only open, so no block is in a cache) reads, from
/// both indexes: how many block reads, their bytes on disk (`encoded`) and before compression (`decoded`: what is
/// decompressed). Also a SHA-256 of the answers (trace id, span
/// id, input, output of every span, in order), so that two stores can be shown to give the same answers. No times,
/// no text.
#[test]
#[ignore]
fn q4_block_reads() {
    let store = PathBuf::from(std::env::var("DISK_STORE").expect("DISK_STORE"));
    let truth: Value = serde_json::from_slice(&std::fs::read(std::env::var("DISK_TRUTH").expect("DISK_TRUTH")).unwrap()).unwrap();
    let reads: Reads = Default::default();
    let folder = |p: PathBuf, name| Logged { inner: MmapDirectory::open(p).unwrap(), name, reads: reads.clone() };
    let st = Store::open_on(folder(store.clone(), "spans"), folder(store.join("traces"), "traces")).unwrap();
    reads.lock().unwrap().clear(); // the reads of the open (the skip index, the footers)
    let mut h = ring::digest::Context::new(&ring::digest::SHA256);
    let (mut traces, mut spans) = (0u64, 0u64);
    for tr in truth["q4_traces"].as_array().expect("q4_traces") {
        let id = tr["traceId"].as_str().unwrap();
        for s in st.get_trace(id).unwrap() {
            for part in [id, s.span_id.as_str(), s.input.as_str(), s.output.as_str()] {
                h.update(&(part.len() as u64).to_le_bytes());
                h.update(part.as_bytes());
            }
            spans += 1;
        }
        traces += 1;
    }
    drop(st);
    // Each read against the blocks of its file: a block read is exactly one block's range.
    let mut files: BTreeMap<String, (Vec<u8>, Vec<Range<usize>>)> = BTreeMap::new();
    let (mut n, mut encoded, mut decoded_bytes, mut other) = (BTreeMap::<&str, u64>::new(), 0u64, 0u64, 0u64);
    for ((file, start, end), count) in reads.lock().unwrap().iter() {
        let (bytes, ranges) = files.entry(file.clone()).or_insert_with(|| {
            let (index, name) = file.split_once('/').unwrap();
            let b = std::fs::read(if index == "spans" { store.join(name) } else { store.join("traces").join(name) }).unwrap();
            let r = blocks(&b);
            (b, r)
        });
        if ranges.binary_search_by_key(start, |r| r.start).is_ok_and(|i| ranges[i].end == *end) {
            *n.entry(if file.starts_with("spans/") { "spans" } else { "traces" }).or_default() += count;
            encoded += (end - start) as u64 * count;
            decoded_bytes += u32::from_le_bytes(bytes[*start..start + 4].try_into().unwrap()) as u64 * count;
        } else {
            other += count;
        }
    }
    let hex: String = h.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let v = json!({
        "what": "Doc store blocks read by one run of Q4 (get_trace of each trace of truth.q4_traces) in a fresh read-only open: block reads of each index, their bytes on disk (encoded) and before compression (decoded). crates/core/tests/doc_store.rs, test q4_block_reads. No times, no text.",
        "store": store, "traces": traces, "spans": spans, "answers_sha256": hex,
        "block_reads": n, "encoded_bytes": encoded, "decoded_bytes": decoded_bytes, "other_reads_of_store_files": other,
    });
    let text = serde_json::to_string_pretty(&v).unwrap();
    println!("{text}");
    if let Ok(p) = std::env::var("DISK_OUT") {
        std::fs::write(p, text + "\n").unwrap();
    }
}

/// The CPU time of this thread, in seconds (no wall time: the machine is shared).
fn thread_cpu() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

/// The instructions this process has retired so far (macOS `proc_pid_rusage`, `ri_instructions`; 0 elsewhere). Unlike
/// CPU seconds, it does not depend on the kind of core or its clock. In `codec_cpu` the codec runs on one thread
/// and the other threads of the test process wait, so a difference of two counts is the codec's work.
fn instructions() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
        assert_eq!(r, 0);
        info.ri_instructions
    }
    #[cfg(not(target_os = "macos"))]
    0
}

fn out(v: &Value) {
    let text = serde_json::to_string_pretty(v).unwrap();
    println!("{text}");
    if let Ok(p) = std::env::var("DISK_OUT") {
        std::fs::write(p, text + "\n").unwrap();
    }
}

/// Counts the bytes written to it.
struct Count(Arc<std::sync::atomic::AtomicU64>);

impl io::Write for Count {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.fetch_add(b.len() as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tantivy::directory::TerminatingWrite for Count {
    fn terminate_ref(&mut self, _: tantivy::directory::AntiCallToken) -> io::Result<()> {
        Ok(())
    }
}

/// `DISK_STORE=<store> [DISK_REPACK=<spans level>:<traces level>] [DISK_OUT=<file>]`: the doc store of each index
/// of a store on disk: its live `.store` files (from `meta.json`), their bytes, their blocks (bytes on disk and
/// before compression), and the short blocks (under half the block target: a merge that stacks leaves them at the
/// end of each stacked segment). With `DISK_REPACK`: the bytes of the `.store` files if each live segment were
/// written again in one pass at that level, with the index's block target (`StoreWriter`, every live document, into
/// a counter): what a merge that always compresses again would give. No times.
#[test]
#[ignore]
fn store_blocks() {
    let store = PathBuf::from(std::env::var("DISK_STORE").expect("DISK_STORE"));
    let repack: Option<(i32, i32)> = std::env::var("DISK_REPACK").ok().map(|v| {
        let (a, b) = v.split_once(':').expect("<spans level>:<traces level>");
        (a.parse().unwrap(), b.parse().unwrap())
    });
    let mut v = serde_json::Map::new();
    for (name, index, target) in [("spans", store.clone(), 1usize << 20), ("traces", store.join("traces"), 16_384)] {
        let meta: Value = serde_json::from_slice(&std::fs::read(index.join("meta.json")).unwrap()).unwrap();
        let target = meta["index_settings"]["docstore_blocksize"].as_u64().map_or(target, |b| b as usize);
        let (mut file_bytes, mut blocks_n, mut encoded, mut decoded_bytes, mut short, mut short_bytes) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        for f in store_files(&index) {
            let file = std::fs::read(&f).unwrap();
            file_bytes += file.len() as u64;
            for b in blocks(&file) {
                let raw = u32::from_le_bytes(file[b.start..b.start + 4].try_into().unwrap()) as u64;
                blocks_n += 1;
                encoded += b.len() as u64;
                decoded_bytes += raw;
                if (raw as usize) < target / 2 {
                    short += 1;
                    short_bytes += b.len() as u64;
                }
            }
        }
        let docs: u64 = meta["segments"].as_array().unwrap().iter().map(|s| s["max_doc"].as_u64().unwrap()).sum();
        let deleted: u64 = meta["segments"].as_array().unwrap().iter().map(|s| s["deletes"]["num_deleted_docs"].as_u64().unwrap_or(0)).sum();
        let mut row = json!({
            "segments": meta["segments"].as_array().unwrap().len(), "docs": docs, "deleted_docs": deleted,
            "docstore_compression": meta["index_settings"]["docstore_compression"], "block_target": target,
            "store_file_bytes": file_bytes, "blocks": blocks_n, "block_bytes_on_disk": encoded, "block_bytes_decoded": decoded_bytes,
            "short_blocks": short, "short_block_bytes_on_disk": short_bytes,
        });
        if let Some((sl, tl)) = repack {
            let level = if name == "spans" { sl } else { tl };
            let count = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let index_t = magpiedb::internals::open_index(&index).unwrap();
            let searcher = index_t.reader().unwrap().searcher();
            for seg in searcher.segment_readers() {
                let to: Box<dyn tantivy::directory::TerminatingWrite + Send + Sync> = Box::new(Count(count.clone()));
                let compressor = tantivy::store::Compressor::Zstd(tantivy::store::ZstdCompressor { compression_level: Some(level) });
                let mut w = tantivy::store::StoreWriter::new(io::BufWriter::new(to), compressor, target, true).unwrap();
                let reader = seg.get_store_reader(2).unwrap();
                for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                    w.store_bytes(&reader.get_document_bytes(doc).unwrap()).unwrap();
                }
                w.close().unwrap();
            }
            row["repacked"] = json!({"level": level, "block_target": target, "store_bytes": count.load(std::sync::atomic::Ordering::Relaxed),
                "note": "every live document of each live segment written again in one pass (StoreWriter): what a merge that always compresses again would give; the file footers of the managed directory are not counted"});
        }
        v.insert(name.into(), row);
    }
    out(&json!({
        "what": "The doc store of each index of a store: live .store files (meta.json), blocks, short blocks (under half the block target). crates/core/tests/doc_store.rs, test store_blocks. No times, no text.",
        "store": store, "indexes": v,
    }));
}

/// `DISK_STORE=<store> DISK_SPANS_LEVELS=9,15,19 DISK_TRACES_LEVELS=3,15,19 [DISK_OUT=<file>]`: the cost of the
/// codec alone on the real blocks of a store. Every block of the live `.store` files of each index is decoded once;
/// then, for each level, on ONE thread: the CPU seconds to compress every block at that level (Tantivy's call,
/// `zstd::bulk`), the bytes it gives, and the CPU seconds to decompress the result again. The same blocks at every
/// level, so the levels differ only in the codec. Thread CPU time (`CLOCK_THREAD_CPUTIME_ID`), not wall time: still
/// one shared machine, and the cores of a Mac are not all alike; so also the instructions retired (`instructions`).
/// The decompression is timed into one reused buffer (as Tantivy's reader does) and checked byte for byte after.
#[test]
#[ignore]
fn codec_cpu() {
    let store = PathBuf::from(std::env::var("DISK_STORE").expect("DISK_STORE"));
    let levels = |k: &str| -> Vec<i32> { std::env::var(k).expect(k).split(',').map(|l| l.parse().unwrap()).collect() };
    let mut v = serde_json::Map::new();
    for (name, index, levels) in [("spans", store.clone(), levels("DISK_SPANS_LEVELS")), ("traces", store.join("traces"), levels("DISK_TRACES_LEVELS"))] {
        let mut raw: Vec<Vec<u8>> = Vec::new();
        for f in store_files(&index) {
            let file = std::fs::read(&f).unwrap();
            raw.extend(blocks(&file).into_iter().map(|b| decoded(&file[b])));
        }
        let decoded_bytes: u64 = raw.iter().map(|b| b.len() as u64).sum();
        let mut rows = Vec::new();
        for level in levels {
            let (t0, i0) = (thread_cpu(), instructions());
            let packed: Vec<Vec<u8>> = raw.iter().map(|b| zstd::bulk::compress(b, level).unwrap()).collect();
            let (compress_s, compress_i) = (thread_cpu() - t0, instructions() - i0);
            let mut back = Vec::new();
            let (t1, i1) = (thread_cpu(), instructions());
            for (p, b) in packed.iter().zip(&raw) {
                back.clear();
                back.resize(b.len(), 0);
                let n = zstd::bulk::decompress_to_buffer(p, &mut back[..]).unwrap();
                assert!(n == b.len(), "a block does not come back whole");
            }
            let (decompress_s, decompress_i) = (thread_cpu() - t1, instructions() - i1);
            for (p, b) in packed.iter().zip(&raw) {
                assert!(zstd::bulk::decompress(p, b.len()).unwrap() == *b, "a block does not come back");
            }
            let bytes: u64 = packed.iter().map(|p| p.len() as u64 + 4).sum();
            rows.push(json!({"level": level, "block_bytes": bytes, "compress_cpu_s": compress_s, "decompress_cpu_s": decompress_s,
                "compress_instructions": compress_i, "decompress_instructions": decompress_i,
                "compress_mb_per_cpu_s": decoded_bytes as f64 / 1e6 / compress_s, "decompress_mb_per_cpu_s": decoded_bytes as f64 / 1e6 / decompress_s}));
            eprintln!("{name} level {level} done");
        }
        v.insert(name.into(), json!({"blocks": raw.len(), "decoded_bytes": decoded_bytes, "levels": rows}));
    }
    out(&json!({
        "what": "The codec alone on the real blocks of a store: each block decoded once, then per level on one thread the CPU seconds and instructions retired to compress all blocks (zstd::bulk, Tantivy's call), their bytes (frame + 4-byte length), and the CPU seconds and instructions to decompress them into one reused buffer. crates/core/tests/doc_store.rs, test codec_cpu. Thread CPU time and process instructions (the other threads wait), not wall time; one shared machine.",
        "store": store, "indexes": v,
    }));
}
