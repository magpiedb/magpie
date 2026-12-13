//! Gate 4c, D302 (the review of `cef2d4c`, M1): a store opened on folders whose reads allocate (S3 gives an owned
//! buffer for each read: `crates/s3/src/reader.rs`) keeps the column of trace ids in the buffer that its open read:
//! `DynamicColumnHandle::open` reads the whole column (tantivy-columnar 0.27 `dynamic_column.rs`), and the dictionary
//! and the ordinals keep slices of it. That buffer lives as long as the kept column, so it must be reserved before
//! the open, in the part's lease, and go with it. Here a folder over the local files gives an owned copy for each
//! read, as S3 does (a `.fast` file is not packed: `Store::open_on` puts its folders under `packed::Packed`, which
//! passes it to them); this file has its own allocator (it follows that one buffer), so it has one test.
//!
//! The gate 6 integration: the seven kept numeric columns of the pieces (`COLS`) hold a copy each too
//! (`open_u64_lenient` reads the whole column: tantivy-columnar 0.27 `dynamic_column.rs`). The allocator also follows
//! every owned read of a `.fast` file (`ALL`), and the test's parts (2) to (4) check them against the part's lease.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

use magpiedb::testing::Narrow;
use magpiedb::*;
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr};

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-ids-owned-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn ws(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn sp(trace: &str, id: &str, at: i64, input: &str, user: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), format!("{id} out"), Some(at + 1));
    s.user_id = Some(user.into());
    s
}

/// The spans of `tests/ids.rs`: traces `t<k>` of user `u` (an owner of a long input and spans that point to it),
/// then `fill` traces of user `v` with 66-byte ids that share no prefix (here at times with no order).
fn commit_spans(traces: std::ops::Range<usize>, fill: usize, tag: &str) -> Vec<Span> {
    let long = ws("c", 1_200);
    let mut out = Vec::new();
    for k in traces {
        let t = format!("t{k}");
        let at = 1_000 * k as i64;
        out.push(sp(&t, &format!("o{k}"), at, &long, "u"));
        for i in 0..3 {
            out.push(sp(&t, &format!("b{k}x{i}"), at + 1 + i, &long, "u"));
        }
        out.push(sp(&t, &format!("p{k}"), at + 5, &format!("{long}own{k} tail"), "u"));
    }
    for i in 0..fill {
        let h = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let id = format!("{tag}{h:016x}{:016x}{:016x}{:016x}", h.rotate_left(17) ^ 0xA5A5, h.rotate_left(31).wrapping_mul(3), !h);
        // Times with no order, inside 22 hours: a column `started_at` of about 27 bits a span (the gate 6
        // integration: the copy that a kept numeric column holds must be more than its preflight reserves).
        out.push(sp(&id, "s", 500_000 + ((h >> 37) % 80_000_000) as i64, "short words", "v"));
    }
    out
}

/// The reads of the whole column of trace ids are followed while `ON`: that buffer's address and size, cleared when
/// it is freed.
static ON: AtomicBool = AtomicBool::new(false);
static FAIL_TRACE_OPEN: AtomicBool = AtomicBool::new(false);
static TRACK_LEN: AtomicUsize = AtomicUsize::new(0);
static TRACK_PTR: AtomicUsize = AtomicUsize::new(0);
static TRACK_LIVE: AtomicUsize = AtomicUsize::new(0);

/// Every owned read of a `.fast` file made while `ALL` is on: the address and the size of its buffer, cleared when
/// it is freed. `HELD`: how many are followed now (0: the allocator looks at nothing).
static ALL: AtomicBool = AtomicBool::new(false);
static HELD: AtomicUsize = AtomicUsize::new(0);
static PTRS: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];
static LENS: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];

/// Follows one buffer of an owned read.
fn follow(ptr: usize, len: usize) {
    HELD.fetch_add(1, Relaxed);
    for (p, l) in PTRS.iter().zip(&LENS) {
        if p.compare_exchange(0, ptr, Relaxed, Relaxed).is_ok() {
            l.store(len, Relaxed);
            return;
        }
    }
    panic!("more than 64 owned reads of .fast files alive at once");
}

/// The bytes of the followed buffers that are alive.
fn followed() -> usize {
    PTRS.iter().zip(&LENS).filter(|(p, _)| p.load(Relaxed) != 0).map(|(_, l)| l.load(Relaxed)).sum()
}

struct Follow;
unsafe impl std::alloc::GlobalAlloc for Follow {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        if TRACK_PTR.compare_exchange(ptr as usize, 0, Relaxed, Relaxed).is_ok() {
            TRACK_LIVE.store(0, Relaxed);
        }
        if HELD.load(Relaxed) > 0 {
            for (p, l) in PTRS.iter().zip(&LENS) {
                if p.load(Relaxed) == ptr as usize && p.compare_exchange(ptr as usize, 0, Relaxed, Relaxed).is_ok() {
                    l.store(0, Relaxed);
                    HELD.fetch_sub(1, Relaxed);
                    break;
                }
            }
        }
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, n: usize) -> *mut u8 {
        let out = unsafe { std::alloc::System.realloc(ptr, layout, n) };
        if !out.is_null() && TRACK_PTR.compare_exchange(ptr as usize, out as usize, Relaxed, Relaxed).is_ok() {
            TRACK_LIVE.store(n, Relaxed);
        }
        if !out.is_null() && HELD.load(Relaxed) > 0 {
            for (p, l) in PTRS.iter().zip(&LENS) {
                if p.load(Relaxed) == ptr as usize && p.compare_exchange(ptr as usize, out as usize, Relaxed, Relaxed).is_ok() {
                    l.store(n, Relaxed);
                    break;
                }
            }
        }
        out
    }
}

#[global_allocator]
static ALLOCATOR: Follow = Follow;

/// A folder over the local files that gives an OWNED copy for each read, as S3's folder does (`fast`: the span
/// folder's `.fast` files are followed).
#[derive(Clone, Debug)]
struct Owned(MmapDirectory, bool);

#[derive(Debug)]
struct OwnedFile {
    inner: Arc<dyn FileHandle>,
    fast: bool,
}

impl tantivy::HasLen for OwnedFile {
    fn len(&self) -> usize {
        self.inner.len()
    }
}

impl FileHandle for OwnedFile {
    fn read_bytes(&self, r: std::ops::Range<usize>) -> std::io::Result<OwnedBytes> {
        let whole = self.fast && r.len() == TRACK_LEN.load(Relaxed);
        if whole && FAIL_TRACE_OPEN.swap(false, Relaxed) {
            return Err(std::io::Error::other("a failed read of the column of trace ids"));
        }
        let out = self.inner.read_bytes(r)?.as_slice().to_vec();
        if whole && ON.load(Relaxed) {
            assert_eq!(TRACK_PTR.load(Relaxed), 0, "one read of the whole column at a time");
            TRACK_PTR.store(out.as_ptr() as usize, Relaxed);
            TRACK_LIVE.store(out.capacity(), Relaxed);
        } else if self.fast && out.capacity() > 0 && ALL.load(Relaxed) {
            follow(out.as_ptr() as usize, out.capacity());
        }
        Ok(OwnedBytes::new(out))
    }
}

impl tantivy::Directory for Owned {
    fn get_file_handle(&self, p: &std::path::Path) -> std::result::Result<Arc<dyn FileHandle>, OpenReadError> {
        Ok(Arc::new(OwnedFile { inner: self.0.get_file_handle(p)?, fast: self.1 && p.extension().is_some_and(|x| x == "fast") }))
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

fn trace_ids(st: &Store) -> Option<(&'static str, usize, usize)> {
    testing::state_parts(st).into_iter().find(|p| p.0 == "trace ids")
}

/// The kept numeric columns of the pieces (`COLS`).
fn columns(st: &Store) -> Option<(&'static str, usize, usize)> {
    testing::state_parts(st).into_iter().find(|p| p.0 == "columns")
}

/// T33. One segment of 20,000 other traces (a column of trace ids of about 0.7 MB). Read through the owned folder:
/// (1) a failed read of the column is the query's error, and nothing is kept; (2) with a budget smaller than the
/// column, no column is kept and no buffer of it lives on (the whole answer answers); (3) with room, the part's
/// lease and estimate are at least the buffer it keeps, and the buffer goes when the part goes. The gate 6
/// integration, for the seven kept numeric columns (`COLS`, kept from part (2) on): each open read a copy of its whole
/// column (the sum of the seven files), the part keeps them, and its lease and estimate hold its preflight and those
/// copies (before, the part reserved nothing for them); they go when the part goes.
#[test]
fn an_owned_read_of_the_column_of_trace_ids_is_reserved() -> Result<()> {
    let dirs = [dir("pieces"), dir("control")];
    let o = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..o.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..o })?];
    for st in &stores {
        st.write(commit_spans(0..3, 20_000, "a"))?;
        st.commit()?;
    }
    let control = &stores[1];
    // Opened through the store's packed folder (schema 14: never a bare `MmapDirectory`).
    let index = magpiedb::internals::open_index(&dirs[0])?;
    let searcher = magpiedb::internals::searcher(&index)?;
    assert_eq!(searcher.segment_readers().len(), 1, "one segment");
    let handles = searcher.segment_reader(0).fast_fields().dynamic_column_handles("trace_id")?;
    let handle = handles.iter().find(|h| h.column_type() == tantivy::columnar::ColumnType::Str).expect("the column of trace ids");
    let bytes = handle.num_bytes().get_bytes() as usize;
    assert!(bytes > 256 << 10, "a column of more than 256 KiB: {bytes}");
    TRACK_LEN.store(bytes, Relaxed);
    // The files of the seven kept numeric columns.
    let mut files = 0;
    for name in ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out", "started_at"] {
        let hs = searcher.segment_reader(0).fast_fields().dynamic_column_handles(name)?;
        assert_eq!(hs.len(), 1, "one column {name}");
        files += hs[0].num_bytes().get_bytes() as usize;
    }
    let st = Store::open_on(Owned(MmapDirectory::open(magpiedb::testing::live(&dirs[0])).unwrap(), true), Owned(MmapDirectory::open(magpiedb::testing::live(&dirs[0]).join("traces")).unwrap(), false))?;
    testing::narrow_fuel(&st, 1 << 32);
    testing::state_parts(&st);
    let f = Filter { user_id: Some("u".into()), text: Some(Text::phrase("cw5 cw6")), ..Default::default() };
    let want = control.count(&f)?;
    assert_eq!(want, 15);
    // (1) A failed read: the error of the query (Direct: no fallback), nothing kept.
    testing::narrow(&st, Narrow::Direct);
    FAIL_TRACE_OPEN.store(true, Relaxed);
    let error = st.count(&f).unwrap_err().to_string();
    assert!(error.contains("a failed read of the column of trace ids"), "{error}");
    assert!(trace_ids(&st).is_none(), "a failed making kept nothing");
    testing::narrow(&st, Narrow::Adaptive);
    // (2) A budget smaller than the column: no room for it, the whole answer answers, no buffer lives on.
    let limit = bytes / 2;
    testing::state_budget(&st, limit);
    ON.store(true, Relaxed);
    ALL.store(true, Relaxed);
    let got = st.count(&f);
    ON.store(false, Relaxed);
    assert_eq!(got?, want);
    let live = TRACK_LIVE.load(Relaxed);
    assert!(trace_ids(&st).is_none() && live == 0, "with a budget of {limit} bytes a column of {bytes} was kept (its buffer: {live} bytes)");
    assert!(testing::state_used(&st) <= limit, "the reader state holds {} bytes, over its budget of {limit}", testing::state_used(&st));
    // The seven numeric columns are kept (they fit), with the copy that each open read: reserved in the part.
    let cols = columns(&st).expect("the columns of the pieces are kept");
    let copies = followed();
    eprintln!("owned columns of the pieces: {files} bytes in the seven files, {copies} bytes of owned reads kept, lease {}, estimate {}", cols.1, cols.2);
    assert_eq!(copies, files, "the kept columns hold the buffers that their opens read");
    assert!(cols.1 >= 7 * testing::LOOK_BYTES + copies && cols.2 >= 7 * testing::LOOK_BYTES + copies, "the part reserves {} bytes (estimate {}) and keeps copies of {copies} bytes after a preflight of {}", cols.1, cols.2, 7 * testing::LOOK_BYTES);
    // (3) Room enough: the part's lease and estimate hold the buffer it keeps; the buffer goes with the part.
    testing::state_budget(&st, 0);
    ON.store(true, Relaxed);
    let got = st.count(&f);
    ON.store(false, Relaxed);
    assert_eq!(got?, want);
    let kept = trace_ids(&st).expect("the column of trace ids is kept");
    let live = TRACK_LIVE.load(Relaxed);
    eprintln!("owned column of trace ids: {bytes} bytes in the file, {live} bytes kept, lease {}, estimate {}", kept.1, kept.2);
    assert_eq!(live, bytes, "the kept column holds the buffer that its open read");
    assert!(kept.1 >= live && kept.2 >= live, "the part reserves {} bytes (estimate {}) and keeps a buffer of {live}", kept.1, kept.2);
    assert_eq!(followed(), files, "the call kept no other owned read");
    testing::state_budget(&st, 1);
    ALL.store(false, Relaxed);
    assert_eq!(TRACK_LIVE.load(Relaxed), 0, "the buffer goes with the part");
    assert_eq!(followed(), 0, "the copies go with the part");
    st.close()?;
    drop(handles);
    drop(searcher);
    drop(index);
    for s in stores {
        s.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
