//! The log sink (`Options::log_sink`, ANU-122) and the strict open of the write log (`Options::strict_log`).
//!
//! A sink gets the exact bytes of every record of the write log, in order, with no gap, once, and every write call
//! returns success only after the sink has its record. The tests read the log files with the header of a record
//! (`len u32 | crc32 u32 | seq u64 | JSON`, wal.rs): a test may, the engine has no public decoder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use magpiedb::*;

/// A folder of this test, made at once with a name of its own; removed (only it) when this goes.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let p = std::env::temp_dir().join(format!("magpie-log-sink-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&p).unwrap();
        Dir(p)
    }
    fn join(&self, p: &str) -> PathBuf {
        self.0.join(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The records of the log files of a store folder (`wal/`, in name order): (number, bytes), as the files hold them.
fn log_records(store: &Path) -> Vec<(u64, Vec<u8>)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(testing::live(&store).join("wal")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    files.sort();
    files.iter().flat_map(|f| split(&std::fs::read(f).unwrap())).collect()
}

/// The whole records of the bytes of a log file.
fn split(bytes: &[u8]) -> Vec<(u64, Vec<u8>)> {
    let (mut out, mut at) = (Vec::new(), 0);
    while at + 16 <= bytes.len() {
        let end = at + 16 + u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if end > bytes.len() {
            break;
        }
        out.push((u64::from_le_bytes(bytes[at + 8..at + 16].try_into().unwrap()), bytes[at..end].to_vec()));
        at = end;
    }
    out
}

/// A sink of the tests: it keeps the bytes of each record, the calls and the starts; `hold` makes `keep` wait;
/// `fail` makes `keep` fail; with `dir` it also writes each call as a log file `<first record>.log` into it (a
/// temporary file, then a rename: a file there is always whole).
#[derive(Default)]
struct TestSink {
    records: Mutex<BTreeMap<u64, Vec<u8>>>,
    /// (first, last, records) of each call, in order.
    calls: Mutex<Vec<(u64, u64, usize)>>,
    /// The answers of `start`.
    starts: Mutex<Vec<SinkHolds>>,
    /// The record that the first `keep` must begin with, after `start` said `UpTo` (a sink made again on a copy).
    expect: Mutex<Option<u64>>,
    /// The first record of the first `keep` call (given before it waits).
    first_given: Mutex<Option<u64>>,
    /// The last record that a `keep` call was given (before it returned).
    given: AtomicU64,
    hold: Mutex<bool>,
    let_go: Condvar,
    fail: AtomicBool,
    dir: Option<PathBuf>,
    /// A record seen twice, or out of order: the first such problem.
    wrong: Mutex<Option<String>>,
}

impl TestSink {
    fn new() -> Arc<TestSink> {
        Arc::new(TestSink::default())
    }
    fn to(dir: &Path) -> Arc<TestSink> {
        std::fs::create_dir_all(dir).unwrap();
        Arc::new(TestSink { dir: Some(dir.to_path_buf()), ..Default::default() })
    }
    fn hold(&self, on: bool) {
        *self.hold.lock().unwrap() = on;
        self.let_go.notify_all();
    }
    /// Lets every held `keep` go when it goes. Made inside each scope of threads that a held call blocks (and after
    /// the store, which joins the sink thread when it goes): a failed assert then ends the test, where it waited for
    /// those threads for ever (planted bug `no-sink-room`, `results/anu122/`).
    fn free_at_end(&self) -> Free<'_> {
        Free(self)
    }
    /// Waits (at most 60 s) until a `keep` call was given record `seq`.
    fn wait_given(&self, seq: u64) {
        let until = Instant::now() + Duration::from_secs(60);
        while self.given.load(Ordering::SeqCst) < seq {
            assert!(Instant::now() < until, "no keep call was given record {seq} in 60 s (given up to {})", self.given.load(Ordering::SeqCst));
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    /// Waits (at most 60 s) for the first `keep` call: its first record.
    fn first_given(&self) -> u64 {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(q) = *self.first_given.lock().unwrap() {
                return q;
            }
            assert!(Instant::now() < until, "no keep call in 60 s");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn has(&self, seq: u64) -> bool {
        self.records.lock().unwrap().contains_key(&seq)
    }
    fn last(&self) -> u64 {
        self.records.lock().unwrap().keys().next_back().copied().unwrap_or(0)
    }
    fn check(&self) {
        if let Some(w) = self.wrong.lock().unwrap().clone() {
            panic!("the sink saw: {w}");
        }
    }
}

struct Free<'a>(&'a TestSink);

impl Drop for Free<'_> {
    fn drop(&mut self) {
        self.0.hold(false);
    }
}

/// What a copy in a folder holds (the files `<first>.log` of a sink): the last record of the run from its first one,
/// or an error when the records do not go on by 1.
fn holds_of(dir: &Path) -> std::io::Result<SinkHolds> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    files.sort();
    let mut last: Option<u64> = None;
    for f in files {
        for (q, _) in split(&std::fs::read(f)?) {
            if last.is_some_and(|l| q != l + 1) {
                return Err(std::io::Error::other(format!("the copy has record {q} after {last:?}")));
            }
            last = Some(q);
        }
    }
    Ok(last.map_or(SinkHolds::Nothing, SinkHolds::UpTo))
}

impl LogSink for TestSink {
    fn start(&self) -> std::io::Result<SinkHolds> {
        let holds = match &self.dir {
            Some(d) => holds_of(d)?,
            None => self.records.lock().unwrap().keys().next_back().map_or(SinkHolds::Nothing, |l| SinkHolds::UpTo(*l)),
        };
        *self.expect.lock().unwrap() = match holds {
            SinkHolds::UpTo(l) => Some(l + 1),
            SinkHolds::Nothing => None,
        };
        self.starts.lock().unwrap().push(holds);
        Ok(holds)
    }

    fn keep(&self, first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        self.first_given.lock().unwrap().get_or_insert(first);
        if let Some(e) = self.expect.lock().unwrap().take() {
            if first != e {
                self.wrong.lock().unwrap().get_or_insert(format!("the first call begins with {first}, and start said the sink holds the records up to {}", e - 1));
            }
        }
        self.given.store(last, Ordering::SeqCst);
        let mut held = self.hold.lock().unwrap();
        while *held {
            held = self.let_go.wait(held).unwrap();
        }
        drop(held);
        if self.fail.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("the test sink fails"));
        }
        let mut wrong = None;
        if last + 1 - first != records.len() as u64 {
            wrong = Some(format!("a call of {first} to {last} with {} records", records.len()));
        }
        let mut all = Vec::new();
        {
            let mut mine = self.records.lock().unwrap();
            if let Some(prev) = mine.keys().next_back() {
                if first != prev + 1 && wrong.is_none() {
                    wrong = Some(format!("a call from {first} after record {prev}"));
                }
            }
            for (i, r) in records.iter().enumerate() {
                let bytes: Vec<u8> = r.blocks().flatten().copied().collect();
                assert!(r.blocks().all(|b| b.len() <= 1 << 20), "a block over 1 MiB");
                let header = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
                if (r.seq() != first + i as u64 || header != r.seq()) && wrong.is_none() {
                    wrong = Some(format!("record {i} of the call from {first}: seq {} header {header}", r.seq()));
                }
                if mine.insert(r.seq(), bytes.clone()).is_some() && wrong.is_none() {
                    wrong = Some(format!("record {} twice", r.seq()));
                }
                all.extend_from_slice(&bytes);
            }
        }
        if let Some(w) = wrong {
            self.wrong.lock().unwrap().get_or_insert(w);
        }
        if let Some(dir) = &self.dir {
            let name = dir.join(format!("{first:020}.log"));
            let tmp = dir.join(format!("{first:020}.tmp"));
            std::fs::write(&tmp, &all)?;
            std::fs::rename(&tmp, &name)?;
        }
        self.calls.lock().unwrap().push((first, last, records.len()));
        Ok(())
    }
}

fn opts(durability: Durability, sink: &Arc<TestSink>) -> Options {
    Options { durability, commit_interval: None, log_sink: Some(sink.clone()), ..Default::default() }
}

fn span(trace: &str, id: &str, at: i64) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    s.input = format!("the input of {trace} {id}");
    s
}

/// An hour that is long gone, and one of today (the retention and `drop_before` take the first only).
const OLD: i64 = 3_600_000;
fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// One call of each kind that makes a record, on a store with a sink, with `Os` and with `Disk`: the call does not
/// return while `keep` waits for its record, and after it returned the sink has the record.
#[test]
fn every_kind_of_write_waits_for_the_sink() -> Result<()> {
    type Call = Box<dyn Fn(&Store) -> Result<()> + Send + Sync>;
    let calls: Vec<(&str, Call)> = vec![
        ("write", Box::new(|st: &Store| st.write(vec![span("a", "s1", OLD)]).map(drop))),
        ("upsert", Box::new(|st: &Store| st.upsert(vec![span("a", "s1", OLD + 5)]).map(drop))),
        ("write_scores", Box::new(|st: &Store| st.write_scores(vec![Score::new("a", "quality", 0.5, 7)]).map(drop))),
        ("delete_trace", Box::new(|st: &Store| st.delete_trace("b"))),
        ("delete_traces", Box::new(|st: &Store| st.delete_traces(&DeleteTraces::TraceIds(vec!["c".into()])).map(drop))),
        ("drop_before", Box::new(|st: &Store| st.drop_before(OLD + 3_600_000).map(drop))),
    ];
    for durability in [Durability::Os, Durability::Disk] {
        let dir = Dir::new("kinds");
        let sink = TestSink::new();
        let st = Store::open(&dir.0, opts(durability, &sink))?;
        assert_eq!(*sink.starts.lock().unwrap(), vec![SinkHolds::Nothing], "a new sink");
        st.write(vec![span("b", "s", now_ms()), span("c", "s", now_ms())])?;
        for (name, call) in &calls {
            let seq = sink.last() + 1;
            sink.hold(true);
            let done = AtomicBool::new(false);
            let (early, res) = std::thread::scope(|s| {
                let _free = sink.free_at_end();
                let h = s.spawn(|| {
                    let r = call(&st);
                    done.store(true, Ordering::SeqCst);
                    r
                });
                sink.wait_given(seq);
                std::thread::sleep(Duration::from_millis(300));
                let early = done.load(Ordering::SeqCst);
                sink.hold(false);
                (early, h.join().unwrap())
            });
            assert!(!early, "{durability:?} {name}: the call returned while keep still waited for its record {seq}");
            res.unwrap_or_else(|e| panic!("{durability:?} {name}: {e}"));
            assert!(sink.has(seq), "{durability:?} {name}: the sink does not have record {seq}");
        }
        sink.check();
        // Every record of the log files is the sink's, byte for byte.
        let in_files = log_records(&dir.0);
        let kept = sink.records.lock().unwrap().clone();
        for (seq, bytes) in &in_files {
            assert_eq!(kept.get(seq), Some(bytes), "{durability:?}: record {seq} of the log file is not the sink's");
        }
        st.close()?;
    }
    Ok(())
}

/// The retention timer: its drop has no caller. It goes to the sink in its place, and nobody waits for it: the drop
/// commits while `keep` still holds its record.
#[test]
fn the_drop_of_the_retention_timer_goes_to_the_sink_and_nobody_waits() -> Result<()> {
    let dir = Dir::new("retention");
    {
        let st = Store::open(&dir.0, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
        st.write(vec![span("old", "s", OLD)])?;
        st.close()?;
    }
    let sink = TestSink::new();
    sink.hold(true);
    let st = Store::open(&dir.0, Options { retention: Some(Duration::from_secs(3600)), ..opts(Durability::Os, &sink) })?;
    let _free = sink.free_at_end();
    let first = sink.first_given();
    // The drop commits while keep still waits for its record: nobody waits for the sink there.
    let until = Instant::now() + Duration::from_secs(60);
    while st.span_count() > 0 {
        assert!(Instant::now() < until, "the drop of the retention timer waited for the sink (or did not run)");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!sink.has(first), "the test is wrong: keep returned while held");
    sink.hold(false);
    let until = Instant::now() + Duration::from_secs(60);
    while !sink.has(first) {
        assert!(Instant::now() < until, "the drop of the retention timer did not reach the sink");
        std::thread::sleep(Duration::from_millis(5));
    }
    let bytes = sink.records.lock().unwrap()[&first].clone();
    assert!(String::from_utf8_lossy(&bytes[16..]).starts_with("{\"DropBefore\":"), "record {first} is not the drop of the timer");
    st.close()?;
    sink.check();
    Ok(())
}


/// Every record reaches the sink once, in order, with no gap, with the bytes of the log file: 8 threads write spans,
/// upserts, scores and deletes of a trace at once (nothing commits, so every log file stays), then calls that commit
/// (a delete by a list, a drop) and writes after them.
#[test]
fn every_record_reaches_the_sink_once_in_order_with_the_bytes_of_the_log() -> Result<()> {
    let dir = Dir::new("order");
    let sink = TestSink::new();
    let st = Store::open(&dir.0, Options { max_queued_bytes: 1 << 30, ..opts(Durability::Os, &sink) })?;
    std::thread::scope(|s| {
        for t in 0..8 {
            let st = &st;
            s.spawn(move || {
                for i in 0..50 {
                    let id = format!("t{t}-{}", i % 7);
                    match i % 4 {
                        0 => st.write(vec![span(&id, &format!("s{i}"), now_ms())]).map(drop),
                        1 => st.upsert(vec![span(&id, &format!("s{}", i - 1), now_ms())]).map(drop),
                        2 => st.write_scores(vec![Score::new(&id, "q", i as f64, 7)]).map(drop),
                        _ => st.delete_trace(&id),
                    }
                    .unwrap();
                }
            });
        }
    });
    let files = log_records(&dir.0);
    let kept = sink.records.lock().unwrap().clone();
    assert_eq!(files.len(), 400, "the test is wrong: the log files hold {} records", files.len());
    assert_eq!(kept.keys().copied().collect::<Vec<_>>(), (1..=400).collect::<Vec<u64>>(), "the sink has other numbers");
    assert_eq!(files.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(), (1..=400).collect::<Vec<u64>>(), "the test is wrong: the files are not in order");
    for (seq, bytes) in &files {
        assert_eq!(&kept[seq], bytes, "record {seq}: the sink has other bytes than the log file");
    }
    st.delete_traces(&DeleteTraces::TraceIds(vec!["t0-1".into()]))?;
    st.drop_before(OLD)?;
    st.write(vec![span("after", "s", now_ms())])?;
    let kept = sink.records.lock().unwrap().clone();
    // The delete and its outcome (ANU-149), the drop, the write.
    assert_eq!(kept.len(), 404);
    for (seq, bytes) in &log_records(&dir.0) {
        assert_eq!(kept.get(seq), Some(bytes), "record {seq} after the commits: not the sink's bytes");
    }
    sink.check();
    let mut next = 1;
    for (first, last, n) in sink.calls.lock().unwrap().iter() {
        assert_eq!((*first, last + 1 - first), (next, *n as u64), "the calls: {:?}", sink.calls.lock().unwrap());
        next = last + 1;
    }
    assert_eq!(next, 405);
    st.close()
}

/// Callers that wait together share one `keep` call: 8 writes come while `keep` holds the first record, and the
/// next call has all 8.
#[test]
fn many_callers_share_one_keep_call() -> Result<()> {
    let dir = Dir::new("group");
    let sink = TestSink::new();
    let st = Store::open(&dir.0, opts(Durability::Os, &sink))?;
    sink.hold(true);
    std::thread::scope(|s| {
        let _free = sink.free_at_end();
        let first = s.spawn(|| st.write(vec![span("g", "first", now_ms())]));
        sink.wait_given(1);
        let others: Vec<_> = (0..8).map(|i| {
            let st = &st;
            s.spawn(move || st.write(vec![span("g", &format!("s{i}"), now_ms())]))
        }).collect();
        // All 8 are in the log (appended), and wait for the sink.
        let until = Instant::now() + Duration::from_secs(60);
        while log_records(&dir.0).len() < 9 {
            assert!(Instant::now() < until, "the 8 writes did not reach the log");
            std::thread::sleep(Duration::from_millis(2));
        }
        sink.hold(false);
        first.join().unwrap().unwrap();
        for o in others {
            o.join().unwrap().unwrap();
        }
    });
    assert_eq!(*sink.calls.lock().unwrap(), vec![(1, 1, 1), (2, 9, 8)], "8 callers that waited together: one keep call");
    sink.check();
    st.close()
}

/// An error of `keep` (or a panic) fails the store, as a failed append does (D101): the call gets the error, the
/// store says `Failed`, no later write of any kind is accepted, and the sink gets no later call. The record whose
/// call failed is still in the local log, and the next open applies it (as for a failed disk flush: the caller
/// did not hear success, and the write may be there).
#[test]
fn an_error_of_the_sink_fails_the_store() -> Result<()> {
    for panic in [false, true] {
        let dir = Dir::new("fail");
        let sink: Arc<dyn LogSink> = Arc::new(Panics);
        let st = Store::open(&dir.0, Options { durability: Durability::Os, commit_interval: None, log_sink: Some(sink.clone()), ..Default::default() })?;
        st.write(vec![span("e", "1", now_ms())])?;
        let set = |on: bool| match panic {
            true => PANIC.store(on, Ordering::SeqCst),
            false => FAIL.store(on, Ordering::SeqCst),
        };
        let calls = || CALLS.load(Ordering::SeqCst);
        set(true);
        let e = st.write(vec![span("e", "2", now_ms())]).err().expect("the write succeeded while the sink failed");
        let why = if panic { "panicked" } else { "the test sink fails" };
        assert!(e.to_string().contains(why), "{e}");
        set(false);
        assert!(matches!(st.health(), Health::Failed(m) if m.contains(why)), "{:?}", st.health());
        let before = calls();
        assert!(st.write(vec![span("e", "3", now_ms())]).is_err());
        assert!(st.upsert(vec![span("e", "1", now_ms())]).is_err());
        assert!(st.write_scores(vec![Score::new("e", "q", 1.0, 1)]).is_err());
        assert!(st.delete_trace("e").is_err());
        assert!(st.delete_traces(&DeleteTraces::TraceIds(vec!["e".into()])).is_err());
        assert!(st.drop_before(OLD).is_err());
        assert_eq!(calls(), before, "the sink got a call after it failed");
        assert!(st.close().is_err(), "the close of a store whose sink failed said Ok");
        let st = Store::open(&dir.0, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
        assert_eq!(st.span_count(), 2, "the open applies the local log: both records");
        st.close()?;
    }
    Ok(())
}

static FAIL: AtomicBool = AtomicBool::new(false);
static PANIC: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// A sink that fails (`FAIL`) or panics (`PANIC`) when told, and counts its calls (`CALLS`).
struct Panics;

impl LogSink for Panics {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(SinkHolds::Nothing)
    }
    fn keep(&self, _: u64, _: u64, _: &LogRecords<'_>) -> std::io::Result<()> {
        CALLS.fetch_add(1, Ordering::SeqCst);
        if PANIC.load(Ordering::SeqCst) {
            panic!("the test sink panics");
        }
        if FAIL.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("the test sink fails"));
        }
        Ok(())
    }
}

/// A copy of a quiet store folder (no commit runs, nothing merges): every file but the locks, the commits last.
/// Not Tantivy's short-lived files (`..managed.json.PID.N.tmp`): one can be gone between the listing and its copy.
fn copy_store(from: &Path, to: &Path) {
    // The files of a store are in its live folder (the store folder, or the generation that its record names,
    // ANU-118): the copy has the same layout.
    let (from, to) = (&testing::live(from), &testing::copy_layout(from, to).unwrap());
    for sub in ["", "wal", "traces"] {
        std::fs::create_dir_all(to.join(sub)).unwrap();
        for e in std::fs::read_dir(from.join(sub)).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.path().is_file() && !name.contains("lock") && !name.ends_with(".tmp") && name != "meta.json" {
                std::fs::copy(e.path(), to.join(sub).join(&name)).unwrap();
            }
        }
    }
    for m in ["traces/meta.json", "meta.json"] {
        std::fs::copy(from.join(m), to.join(m)).unwrap();
    }
}

/// The open gives a sink every record of the log after the last one it holds: a new sink (`Nothing`) gets the records
/// that no commit held (after a crash), then the new ones; after a clean close, a sink that holds them all gets none
/// again, and a new sink starts after them.
#[test]
fn the_open_gives_the_sink_the_records_of_the_log_after_the_last_one_it_holds() -> Result<()> {
    let dir = Dir::new("start");
    let (a, copy) = (dir.join("a"), dir.join("copy"));
    let st = Store::open(&a, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    st.write(vec![span("x", "1", now_ms())])?;
    st.upsert(vec![span("x", "1", now_ms())])?;
    st.write_scores(vec![Score::new("x", "q", 1.0, 1)])?;
    st.delete_trace("y")?;
    copy_store(&a, &copy); // as a crash would leave it: 4 records, no commit holds them
    st.close()?;
    let sink = TestSink::new();
    let c = Store::open(&copy, opts(Durability::Os, &sink))?;
    // The 4 records reach the sink before the open returns, in order, each once (`check`), in one call or more: the
    // thread of the sink can take the first ones before the open gives the rest (7 runs of 300 on the code before
    // H7, `results/anu128/catch-up-race.txt`).
    let calls = sink.calls.lock().unwrap().clone();
    let covered = (calls.first().map(|c| c.0), calls.last().map(|c| c.1), calls.iter().map(|c| c.2).sum::<usize>());
    assert_eq!(covered, (Some(1), Some(4), 4), "a new sink gets the 4 records of the log at the open: {calls:?}");
    sink.check();
    assert_eq!(c.span_count(), 1, "the test is wrong: the replay");
    c.write(vec![span("x", "2", now_ms())])?;
    assert_eq!(sink.calls.lock().unwrap().last(), Some(&(5, 5, 1)), "the write after the open");
    let n = sink.calls.lock().unwrap().len();
    c.close()?;
    assert!(log_records(&copy).is_empty(), "a clean close left log files that the commit and the sink both hold");
    let c = Store::open(&copy, opts(Durability::Os, &sink))?;
    assert_eq!(*sink.starts.lock().unwrap(), vec![SinkHolds::Nothing, SinkHolds::UpTo(5)]);
    assert_eq!(sink.calls.lock().unwrap().len(), n, "a sink that holds every record got a call at the open");
    c.close()?;
    let sink = TestSink::new();
    let c = Store::open(&copy, opts(Durability::Os, &sink))?;
    c.write(vec![span("x", "3", now_ms())])?;
    assert_eq!(*sink.calls.lock().unwrap(), vec![(6, 6, 1)], "a new sink after a clean close starts after the last record");
    c.close()?;
    sink.check();
    Ok(())
}

/// A sink needs a log: an open with `Durability::None` and a sink is refused before it makes anything. A read-only
/// open calls no sink.
#[test]
fn a_sink_needs_a_write_log() -> Result<()> {
    let dir = Dir::new("none");
    let at = dir.join("store");
    let sink = TestSink::new();
    let e = Store::open(&at, opts(Durability::None, &sink)).err().expect("a sink with Durability::None was taken");
    assert!(e.to_string().contains("needs a write log"), "{e}");
    assert!(!at.exists(), "the refused open made the folder");
    Store::open(&at, Options { durability: Durability::Os, ..Default::default() })?.close()?;
    let ro = Store::open(&at, Options { read_only: true, ..opts(Durability::None, &sink) })?;
    drop(ro);
    assert!(sink.starts.lock().unwrap().is_empty(), "a read-only open started the sink");
    Ok(())
}

/// The bytes that wait for the sink are counted (`Options::max_sink_bytes`): at the limit a new write waits BEFORE
/// its record goes into the log; a record larger than the whole limit goes in alone.
#[test]
fn a_write_waits_while_the_sink_holds_max_sink_bytes() -> Result<()> {
    let dir = Dir::new("bytes");
    let sink = TestSink::new();
    let big = |id: &str, n: usize| {
        let mut s = span("m", id, now_ms());
        s.input = "x".repeat(n);
        s
    };
    // A record of a span with 1,000 bytes of text is about 1,200 bytes: the limit holds one, not two.
    let st = Store::open(&dir.0, Options { max_sink_bytes: 1_800, ..opts(Durability::Os, &sink) })?;
    sink.hold(true);
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let _free = sink.free_at_end();
        let a = s.spawn(|| st.write(vec![big("a", 1_000)]));
        sink.wait_given(1);
        // The sink can have the record before its writer gives back the room that it reserved: until then the bytes
        // count twice (2 runs of 892 on a RAM disk).
        let until = Instant::now() + Duration::from_secs(60);
        while testing::sink_bytes(&st) >= 1_800 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        let held = testing::sink_bytes(&st);
        assert!((1_000..1_800).contains(&held), "the test is wrong: {held} bytes wait for the sink");
        let b = s.spawn(|| {
            let r = st.write(vec![big("b", 1_000)]);
            done.store(true, Ordering::SeqCst);
            r
        });
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(log_records(&dir.0).len(), 1, "a write went into the log while the sink held max_sink_bytes");
        assert!(!done.load(Ordering::SeqCst), "a write returned while the sink held max_sink_bytes");
        assert_eq!(testing::sink_bytes(&st), held);
        sink.hold(false);
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
    });
    assert_eq!(*sink.calls.lock().unwrap(), vec![(1, 1, 1), (2, 2, 1)]);
    st.write(vec![big("h", 5_000)])?;
    assert_eq!(sink.last(), 3, "a record larger than the limit");
    assert_eq!(testing::sink_bytes(&st), 0, "bytes still counted after keep returned");
    sink.check();
    st.close()
}

/// What a store holds, for a comparison: every trace with its spans and its scores.
fn contents(st: &Store) -> Result<Vec<(String, Vec<Span>, Vec<String>)>> {
    let list = st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() })?;
    let mut out = Vec::new();
    for t in list.traces {
        let mut spans = st.get_trace(&t.trace_id)?;
        spans.sort_by(|a, b| (&a.span_id, a.started_at).cmp(&(&b.span_id, b.started_at)));
        let mut scores: Vec<String> = st.get_scores(&t.trace_id)?.iter().map(|s| format!("{s:?}")).collect();
        scores.sort();
        out.push((t.trace_id, spans, scores));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// A store whose log files are the sink's files holds exactly the accepted writes: a new empty store, its `wal/`
/// emptied and filled with the files that the sink wrote (each `keep` call as `<first record>.log`), opened with
/// the strict log. The first store committed on a short timer, so its own log files went long before.
#[test]
fn a_store_made_from_the_bytes_of_the_sink_holds_the_accepted_writes() -> Result<()> {
    let dir = Dir::new("replay");
    let (a, b, copy) = (dir.join("a"), dir.join("b"), dir.join("copy"));
    let sink = TestSink::to(&copy);
    let st = Store::open(&a, Options { commit_interval: Some(Duration::from_millis(20)), ..opts(Durability::Os, &sink) })?;
    for i in 0..60u32 {
        let id = format!("t{}", i % 9);
        match i % 6 {
            0 | 1 => st.write(vec![span(&id, &format!("s{i}"), now_ms()), span("old", &format!("s{i}"), OLD)]).map(drop),
            2 => st.upsert(vec![span(&id, &format!("s{}", i - 2), now_ms())]).map(drop),
            3 => st.write_scores(vec![Score::new(&id, "q", f64::from(i), 7)]).map(drop),
            4 => st.delete_trace(&format!("t{}", (i + 3) % 9)),
            _ if i % 12 == 5 => st.delete_traces(&DeleteTraces::TraceIds(vec![format!("t{}", (i + 1) % 9)])).map(drop),
            _ => st.drop_before(OLD + 3_600_000).map(drop),
        }?;
    }
    st.commit()?;
    let want = contents(&st)?;
    assert!(want.len() > 3, "the test is wrong: {} traces", want.len());
    st.close()?;
    Store::open(&b, Options { durability: Durability::Os, ..Default::default() })?.close()?;
    for e in std::fs::read_dir(testing::live(&b).join("wal"))?.flatten() {
        std::fs::remove_file(e.path())?;
    }
    let mut n = 0;
    for e in std::fs::read_dir(&copy)?.flatten() {
        if e.path().extension().is_some_and(|x| x == "log") {
            std::fs::copy(e.path(), testing::live(&b).join("wal").join(e.file_name()))?;
            n += 1;
        }
    }
    assert!(n > 10, "the test is wrong: {n} files of the sink");
    let st = Store::open(&b, Options { durability: Durability::Os, strict_log: true, ..Default::default() })?;
    assert_eq!(contents(&st)?, want, "the store made from the sink's bytes is not the store that accepted the writes");
    st.close()
}

/// The records 100 to 160 as a sink got them (one span each), and a folder of the same store at its commit of record
/// 99 with an empty log.
fn strict_case(dir: &Dir) -> Result<(PathBuf, BTreeMap<u64, Vec<u8>>)> {
    let (s, base) = (dir.join("s"), dir.join("base"));
    let os = Options { durability: Durability::Os, commit_interval: None, ..Default::default() };
    let st = Store::open(&s, os.clone())?;
    for i in 1..=99 {
        st.write(vec![span(&format!("t{i}"), "s", now_ms())])?;
    }
    st.close()?;
    copy_store(&s, &base);
    let sink = TestSink::new();
    let st = Store::open(&s, opts(Durability::Os, &sink))?;
    for i in 100..=160 {
        st.write(vec![span(&format!("t{i}"), "s", now_ms())])?;
    }
    st.close()?;
    let recs = sink.records.lock().unwrap().clone();
    assert_eq!(recs.keys().copied().collect::<Vec<_>>(), (100..=160).collect::<Vec<u64>>(), "the test is wrong");
    Ok((base, recs))
}

/// A copy of the base folder whose `wal/` holds these files: (the number in the name, its records), and `damage`
/// done to the bytes of the last file.
fn with_files(dir: &Dir, base: &Path, tag: &str, recs: &BTreeMap<u64, Vec<u8>>, files: &[(u64, Vec<u64>)], damage: impl Fn(&mut Vec<u8>)) -> PathBuf {
    let to = dir.join(tag);
    copy_store(base, &to);
    for e in std::fs::read_dir(testing::live(&to).join("wal")).unwrap().flatten() {
        std::fs::remove_file(e.path()).unwrap();
    }
    for (i, (name, seqs)) in files.iter().enumerate() {
        let mut bytes: Vec<u8> = seqs.iter().flat_map(|q| renumbered(recs, *q)).collect();
        if i + 1 == files.len() {
            damage(&mut bytes);
        }
        std::fs::write(testing::live(&to).join("wal").join(format!("{name:020}.log")), bytes).unwrap();
    }
    to
}

/// Record `q` of the case; a number below 100 is record 100 with that number in its header (the number is not in
/// the checksum).
fn renumbered(recs: &BTreeMap<u64, Vec<u8>>, q: u64) -> Vec<u8> {
    let mut b = recs[&q.max(100)].clone();
    b[8..16].copy_from_slice(&q.to_le_bytes());
    b
}

fn files_of(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(testing::live(&dir).join("wal")).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap())).collect()
}

/// `Options::strict_log`: above the commit, a missing record, a step back, a jump forward, a cut record and a bad
/// checksum each stop the open with an error that names the file, before the log changes. Without it the open is as
/// it always was: it stops in silence at the first of them, with the records before it. Records at or below the
/// commit are not looked at, and a whole log that goes on by 1 opens.
#[test]
fn a_strict_open_refuses_a_log_that_does_not_go_on_by_one() -> Result<()> {
    let dir = Dir::new("strict");
    let (base, recs) = strict_case(&dir)?;
    let r = |a: u64, b: u64| (a..=b).collect::<Vec<u64>>();
    let none = |_: &mut Vec<u8>| {};
    // (case, files, damage of the last file, the words of the strict error, the spans of an open that is not strict)
    type Damage = Box<dyn Fn(&mut Vec<u8>)>;
    let cases: Vec<(&str, Vec<(u64, Vec<u64>)>, Damage, &str, u64)> = vec![
        ("step-back", vec![(100, r(100, 110)), (105, r(105, 150)), (111, r(111, 160))], Box::new(none), "record 105 comes after record 110: a step back", 110),
        ("missing", vec![(100, [r(100, 104), r(106, 160)].concat())], Box::new(none), "record 106 comes after record 104: a gap", 104),
        ("forward", vec![(105, r(105, 160))], Box::new(none), "record 105 comes after record 99: a gap", 99),
        ("cut", vec![(100, r(100, 160))], Box::new(|b: &mut Vec<u8>| b.truncate(b.len() - 7)), "record 160 says", 159),
        ("cut-header", vec![(100, r(100, 160))], Box::new(|b: &mut Vec<u8>| b.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7])), "bytes into the header of a record", 160),
        // The damage of this one is made below: a bit of the JSON of record 130.
        ("checksum", vec![(100, r(100, 160))], Box::new(none), "record 130 has a bad checksum", 129),
    ];
    for (tag, files, damage, words, loose) in cases {
        let damage: Damage = match tag {
            "checksum" => {
                let at: usize = (100..130).map(|q| recs[&q].len()).sum::<usize>() + 20;
                Box::new(move |b: &mut Vec<u8>| b[at] ^= 1)
            }
            _ => damage,
        };
        let strict = with_files(&dir, &base, &format!("{tag}-strict"), &recs, &files, &damage);
        let before = files_of(&strict);
        let e = Store::open(&strict, Options { durability: Durability::Os, strict_log: true, ..Default::default() }).err().unwrap_or_else(|| panic!("{tag}: the strict open took the log"));
        let e = e.to_string();
        assert!(e.contains(words) && e.contains("strict_log"), "{tag}: {e}");
        assert_eq!(files_of(&strict), before, "{tag}: the refused open changed the log");
        let loose_dir = with_files(&dir, &base, &format!("{tag}-loose"), &recs, &files, &damage);
        let st = Store::open(&loose_dir, Options { durability: Durability::Os, ..Default::default() })?;
        assert_eq!(st.span_count(), loose, "{tag}: an open that is not strict is not as it was");
        st.close()?;
    }
    // Whole, in two files, with a file of records at or below the commit before them: opens, with every record.
    let good = with_files(&dir, &base, "good", &recs, &[(10, r(90, 95)), (100, r(100, 130)), (131, r(131, 160))], none);
    let st = Store::open(&good, Options { durability: Durability::Os, strict_log: true, ..Default::default() })?;
    assert_eq!(st.span_count(), 160);
    st.close()
}

/// A commit that covers a record while `keep` still waits for it loses nothing of the record: the log file stays until
/// the sink has the record (the review of H1), the sink gets the bytes of the file, and the next commit deletes it.
#[test]
fn a_commit_while_keep_waits_loses_nothing_of_the_record() -> Result<()> {
    let dir = Dir::new("commit");
    let sink = TestSink::new();
    let st = Store::open(&dir.0, opts(Durability::Os, &sink))?;
    let mut s = span("c", "s", now_ms());
    s.input = "z".repeat(3 << 20); // a record of several blocks
    sink.hold(true);
    std::thread::scope(|sc| -> Result<()> {
        let _free = sink.free_at_end();
        let w = sc.spawn(|| st.write(vec![s.clone()]));
        sink.wait_given(1);
        let in_file = log_records(&dir.0);
        assert_eq!(in_file.len(), 1, "the test is wrong");
        st.commit()?; // does not wait for the sink
        // Never `assert_eq!` on the records: a failure would print 3 MB of bytes as numbers (15 MB of output in the
        // planted bug `log-file-goes-before-the-sink-has-it`).
        let now = log_records(&dir.0);
        assert!(now == in_file, "the commit deleted the log file while the sink did not have its record: the log has the records {:?}", now.iter().map(|r| (r.0, r.1.len())).collect::<Vec<_>>());
        sink.hold(false);
        w.join().unwrap()?;
        let got = sink.records.lock().unwrap().get(&1).cloned();
        assert!(got.as_ref() == Some(&in_file[0].1), "the sink did not get the bytes of the log file: it has {:?} bytes for record 1, the file {}", got.map(|b| b.len()), in_file[0].1.len());
        st.commit()?;
        assert!(log_records(&dir.0).is_empty(), "the log file stayed after the sink and a commit both had its record");
        Ok(())
    })?;
    assert_eq!(st.span_count(), 1);
    st.close()
}

/// `Options` stays what it was before it could hold a sink: `Send`, `Sync`, `UnwindSafe` and `RefUnwindSafe`
/// (callers put `Store::open` in `catch_unwind`), with a sink that is none of the last two.
#[test]
fn the_options_stay_unwind_safe() {
    fn all<T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe>(_: &T) {}
    struct NotUnwindSafe(#[allow(dead_code)] std::cell::UnsafeCell<u8>);
    unsafe impl Sync for NotUnwindSafe {}
    impl LogSink for NotUnwindSafe {
        fn start(&self) -> std::io::Result<SinkHolds> {
            Ok(SinkHolds::Nothing)
        }
        fn keep(&self, _: u64, _: u64, _: &LogRecords<'_>) -> std::io::Result<()> {
            Ok(())
        }
    }
    let o = Options { log_sink: Some(Arc::new(NotUnwindSafe(std::cell::UnsafeCell::new(0)))), ..Default::default() };
    all(&o);
    let _ = std::panic::catch_unwind(|| o.clone());
}

/// The files of a folder (not `wal/`): name -> bytes.
fn files_in(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap())).collect()
}

/// A restore after the loss of the store's disk: a copy of the older backup `base` whose `wal/` holds the log files of
/// the sink's copy (and nothing else), opened with and without `strict_log`. Each must hold `want`.
fn restores_hold(dir: &Dir, base: &Path, copy: &Path, want: &[(String, Vec<Span>, Vec<String>)]) {
    let mut wrong = Vec::new();
    for strict in [true, false] {
        let to = dir.join(&format!("restore-{strict}"));
        copy_store(base, &to);
        for e in std::fs::read_dir(testing::live(&to).join("wal")).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        for e in std::fs::read_dir(copy).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "log") {
                std::fs::copy(e.path(), testing::live(&to).join("wal").join(e.file_name())).unwrap();
            }
        }
        match Store::open(&to, Options { durability: Durability::Os, strict_log: strict, ..Default::default() }) {
            Err(e) => wrong.push(format!("strict_log {strict}: the restore from the older backup and the copy does not open: {e}")),
            Ok(st) => {
                let got = contents(&st).unwrap();
                if got != want {
                    let ids = |c: &[(String, Vec<Span>, Vec<String>)]| c.iter().map(|t| t.0.clone()).collect::<Vec<_>>();
                    wrong.push(format!("strict_log {strict}: the restore opens with no error and holds the traces {:?}, the store held {:?}", ids(&got), ids(want)));
                }
                st.close().unwrap();
            }
        }
    }
    assert!(wrong.is_empty(), "a restore from the older backup and the copy of the sink:\n{}", wrong.join("\n"));
}

/// The review of H1: record 2 is in the local log and not in the copy, because `keep` failed (the caller got the
/// error). The store opens again the normal way with a sink on the same copy, and takes t3. Its disk is then lost: a
/// restore from an older backup and the copy must hold every write of the store, strict and plain. Before the fix
/// the open applied record 2 and told the sink to start at 3: the copy had a gap after record 1 (a strict restore was
/// refused, a plain one had no t3, and no error).
#[test]
fn a_record_that_the_sink_lacks_after_an_error_reaches_it_at_the_next_open() -> Result<()> {
    let dir = Dir::new("lack-error");
    let (a, base, copy) = (dir.join("a"), dir.join("base"), dir.join("copy"));
    Store::open(&a, Options { durability: Durability::Os, ..Default::default() })?.close()?;
    copy_store(&a, &base); // the older backup: no write yet
    let sink = TestSink::to(&copy);
    let st = Store::open(&a, opts(Durability::Os, &sink))?;
    st.write(vec![span("t1", "s", now_ms())])?;
    sink.fail.store(true, Ordering::SeqCst);
    assert!(st.write(vec![span("t2", "s", now_ms())]).is_err(), "the test is wrong: the write of t2 did not fail");
    let _ = st.close();
    assert!(log_records(&a).iter().any(|(q, _)| *q == 2), "the test is wrong: record 2 is not in the local log");
    let sink = TestSink::to(&copy);
    let st = Store::open(&a, opts(Durability::Os, &sink))?;
    st.write(vec![span("t3", "s", now_ms())])?;
    st.commit()?;
    let want = contents(&st)?;
    assert_eq!(want.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["t1", "t2", "t3"], "the test is wrong: t1, t2 (applied again from the local log) and t3");
    st.close()?;
    sink.check();
    restores_hold(&dir, &base, &copy, &want);
    Ok(())
}

/// The child of `a_record_that_the_sink_lacks_after_a_kill_reaches_it_at_the_next_open` (and, with
/// `MAGPIE_SINK_KILL_COMMIT`, of `a_commit_while_keep_waits_keeps_the_log_file_for_the_sink`): writes t1, then t2 while
/// `keep` holds record 2 (and commits then), says so, and waits to be killed. Does nothing as a test of its own.
#[test]
fn child_writes_while_keep_waits() -> Result<()> {
    let Some(dir) = std::env::var_os("MAGPIE_SINK_KILL_CHILD") else { return Ok(()) };
    let dir = PathBuf::from(dir);
    let sink = TestSink::to(&dir.join("copy"));
    let st = Store::open(dir.join("a"), opts(Durability::Os, &sink))?;
    st.write(vec![span("t1", "s", now_ms())])?;
    sink.hold(true);
    std::thread::scope(|s| {
        s.spawn(|| st.write(vec![span("t2", "s", now_ms())]));
        sink.wait_given(2);
        if std::env::var_os("MAGPIE_SINK_KILL_COMMIT").is_some() {
            st.commit().unwrap(); // the commit holds record 2; keep still waits for it
        }
        println!("KEEP WAITS FOR RECORD 2");
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    })
}

/// The same with a kill: the process is killed (`SIGKILL`) while `keep` waits for record 2, so record 2 is in the
/// local log and not in the copy.
#[test]
fn a_record_that_the_sink_lacks_after_a_kill_reaches_it_at_the_next_open() -> Result<()> {
    killed_while_keep_waits("lack-kill", false)
}

/// The same, with a commit while `keep` waits for record 2: the commit holds the record, and the store must keep its
/// log file until the sink has it (before the fix the commit deleted the file at once: after the kill only the commit
/// had record 2, and the copy never got it).
#[test]
fn a_commit_while_keep_waits_keeps_the_log_file_for_the_sink() -> Result<()> {
    killed_while_keep_waits("lack-commit", true)
}

fn killed_while_keep_waits(tag: &str, commit: bool) -> Result<()> {
    use std::io::BufRead;
    let dir = Dir::new(tag);
    let (a, base, copy) = (dir.join("a"), dir.join("base"), dir.join("copy"));
    Store::open(&a, Options { durability: Durability::Os, ..Default::default() })?.close()?;
    copy_store(&a, &base);
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .args(["child_writes_while_keep_waits", "--exact", "--nocapture", "--test-threads=1"])
        .env("MAGPIE_SINK_KILL_CHILD", &dir.0)
        .envs(commit.then_some(("MAGPIE_SINK_KILL_COMMIT", "1")))
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    loop {
        match lines.next() {
            Some(Ok(l)) if l.contains("KEEP WAITS FOR RECORD 2") => break,
            Some(_) => continue,
            None => panic!("the child ended before keep waited for record 2: {:?}", child.wait()),
        }
    }
    child.kill()?;
    child.wait()?;
    assert!(commit || log_records(&a).iter().any(|(q, _)| *q == 2), "the test is wrong: record 2 is not in the local log");
    assert!(!files_in(&copy).values().flat_map(|b| split(b)).any(|(q, _)| q == 2), "the test is wrong: record 2 is in the copy");
    let sink = TestSink::to(&copy);
    let st = Store::open(&a, opts(Durability::Os, &sink))?;
    st.write(vec![span("t3", "s", now_ms())])?;
    st.commit()?;
    let want = contents(&st)?;
    assert_eq!(want.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["t1", "t2", "t3"], "the test is wrong: t1, t2 (applied again from the local log) and t3; the local log had {:?}", log_records(&a).iter().map(|r| r.0).collect::<Vec<_>>());
    st.close()?;
    sink.check();
    restores_hold(&dir, &base, &copy, &want);
    Ok(())
}

/// The copy is AHEAD of the local log: with `Durability::Os` the machine was lost after the copy had record 2, and
/// its disk came back with the commit of record 1 only. An open with a sink on that copy must be refused (restore
/// from the copy first), and change nothing: never write new records over or next to the copy's records.
#[test]
fn an_open_refuses_a_copy_that_is_ahead_of_the_log() -> Result<()> {
    let dir = Dir::new("ahead");
    let (a, lost, copy) = (dir.join("a"), dir.join("lost"), dir.join("copy"));
    let sink = TestSink::to(&copy);
    let st = Store::open(&a, opts(Durability::Os, &sink))?;
    st.write(vec![span("t1", "s", now_ms())])?;
    st.commit()?;
    copy_store(&a, &lost); // the disk as the loss of the machine left it: the commit of record 1, and no record 2
    st.write(vec![span("t2", "s", now_ms())])?;
    st.close()?;
    let (log_before, copy_before) = (files_of(&lost), files_in(&copy));
    let sink = TestSink::to(&copy);
    let err = match Store::open(&lost, opts(Durability::Os, &sink)) {
        Ok(st) => {
            let _ = st.close();
            panic!("an open with a sink whose copy is ahead of the local log was not refused");
        }
        Err(e) => e.to_string(),
    };
    assert!(err.contains("ahead") && err.to_lowercase().contains("restore"), "the error does not say what to do: {err}");
    assert_eq!(files_of(&lost), log_before, "the refused open changed the local log");
    assert_eq!(files_in(&copy), copy_before, "the refused open changed the copy");
    Ok(())
}

/// A panic of the sink at the open is an error of the open, not a panic of the caller.
#[test]
fn a_panic_of_the_sink_at_the_open_is_an_error_of_the_open() {
    struct PanicsAtStart;
    impl LogSink for PanicsAtStart {
        fn start(&self) -> std::io::Result<SinkHolds> {
            panic!("the sink panics at its start");
        }
        fn keep(&self, _: u64, _: u64, _: &LogRecords<'_>) -> std::io::Result<()> {
            Ok(())
        }
    }
    let dir = Dir::new("start-panic");
    let o = Options { durability: Durability::Os, log_sink: Some(Arc::new(PanicsAtStart)), ..Default::default() };
    let r = std::panic::catch_unwind(|| Store::open(dir.join("a"), o.clone()).map(drop));
    assert!(matches!(r, Ok(Err(_))), "a panic of the sink at the open: {}", match r { Ok(Ok(())) => "the open passed".into(), Ok(Err(_)) => String::new(), Err(_) => "the caller's thread panicked".to_string() });
}

/// The store was opened without its sink for a while: the copy holds record 1, the log no longer has record 2 (its
/// commit deleted the file). An open with the sink on that copy must be refused (the copy cannot go on with no gap),
/// and change nothing. Accepted, the copy would hold 1 and 3, and a restore from it would lose record 2.
#[test]
fn an_open_refuses_a_copy_that_lacks_records_the_log_has_deleted() -> Result<()> {
    let dir = Dir::new("gap");
    let (a, copy) = (dir.join("a"), dir.join("copy"));
    let st = Store::open(&a, opts(Durability::Os, &TestSink::to(&copy)))?;
    st.write(vec![span("t1", "s", now_ms())])?;
    st.close()?;
    let st = Store::open(&a, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    st.write(vec![span("t2", "s", now_ms())])?;
    st.commit()?;
    st.close()?;
    assert!(log_records(&a).is_empty(), "the test is wrong: the log still has records");
    let (log_before, copy_before) = (files_of(&a), files_in(&copy));
    let err = match Store::open(&a, opts(Durability::Os, &TestSink::to(&copy))) {
        Ok(st) => {
            let _ = st.close();
            panic!("an open with a sink whose copy has a gap after it was not refused");
        }
        Err(e) => e.to_string(),
    };
    assert!(err.contains("no longer has record 2") && err.contains("new copy"), "the error does not say what is wrong and what to do: {err}");
    assert_eq!(files_of(&a), log_before, "the refused open changed the local log");
    assert_eq!(files_in(&copy), copy_before, "the refused open changed the copy");
    Ok(())
}

/// A sink that cannot say what it holds (`start` returns an error) refuses the open: the store never guesses, and
/// changes nothing (the safe default; it does not take the error for "the sink holds nothing").
#[test]
fn an_error_of_start_refuses_the_open() -> Result<()> {
    struct CannotTell;
    impl LogSink for CannotTell {
        fn start(&self) -> std::io::Result<SinkHolds> {
            Err(std::io::Error::other("the copy cannot be read"))
        }
        fn keep(&self, _: u64, _: u64, _: &LogRecords<'_>) -> std::io::Result<()> {
            Ok(())
        }
    }
    let dir = Dir::new("start-error");
    let a = dir.join("a");
    let st = Store::open(&a, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    st.write(vec![span("t1", "s", now_ms())])?;
    drop(st); // record 1 in the log, not committed
    let before = files_of(&a);
    let o = Options { durability: Durability::Os, log_sink: Some(Arc::new(CannotTell)), ..Default::default() };
    let err = match Store::open(&a, o) {
        Ok(st) => {
            let _ = st.close();
            panic!("an open with a sink whose start fails was not refused");
        }
        Err(e) => e.to_string(),
    };
    assert!(err.contains("cannot tell what it holds") && err.contains("the copy cannot be read"), "the error: {err}");
    assert_eq!(files_of(&a), before, "the refused open changed the store");
    Ok(())
}

// H7 (ANU-128): `LogSink::ready_at`. The store asks the sink when it can take its next call, and waits until then
// BEFORE it takes the records that wait, so the records that come meanwhile go in the same call. The tests run the
// wait on a clock of the test (`testing::SINK_CLOCK`): they move it by hand and count the calls and the wait of each
// write by it, with no sleep that decides a result.

/// What `ready_at` of a `ClockSink` answers.
#[derive(Clone, Copy, Debug)]
enum Ready {
    /// A rate limit: the start of the last call plus this (None before the first call). A call that comes before
    /// that moment waits inside `keep` for it, by the clock, as a sink with a rate limit must.
    Linger(Duration),
    /// An hour from now, at each ask.
    Far,
    /// This much from now, at each ask: a moment that moves on every ask.
    Moving(Duration),
    /// A panic.
    Panic,
}

/// A sink of the tests on a clock of the test: `ready_at` answers by `ready`; `keep` notes the time of the call by
/// the clock, then goes to a `TestSink` (which checks the order and keeps the bytes).
struct ClockSink {
    clock: Arc<testing::TestClock>,
    ready: Ready,
    inner: Arc<TestSink>,
    /// The start of the last call, by the clock.
    last: Mutex<Option<Instant>>,
    /// (first, last, the time of the call by the clock).
    calls: Mutex<Vec<(u64, u64, Duration)>>,
    asked: AtomicUsize,
    /// Calls that came before the moment of the rate limit (`Ready::Linger`).
    early: AtomicUsize,
}

impl ClockSink {
    fn new(clock: &Arc<testing::TestClock>, ready: Ready) -> Arc<ClockSink> {
        Arc::new(ClockSink { clock: clock.clone(), ready, inner: TestSink::new(), last: Mutex::new(None), calls: Mutex::new(Vec::new()), asked: AtomicUsize::new(0), early: AtomicUsize::new(0) })
    }
    fn calls(&self) -> Vec<(u64, u64, Duration)> {
        self.calls.lock().unwrap().clone()
    }
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
    /// The moment that `ready_at` answers now.
    fn moment(&self) -> Option<Instant> {
        match self.ready {
            Ready::Linger(d) => self.last.lock().unwrap().map(|l| l + d),
            Ready::Far => Some(self.clock.now() + Duration::from_secs(3600)),
            Ready::Moving(d) => Some(self.clock.now() + d),
            Ready::Panic => panic!("the test sink panics in ready_at"),
        }
    }
}

impl LogSink for ClockSink {
    fn start(&self) -> std::io::Result<SinkHolds> {
        self.inner.start()
    }
    fn ready_at(&self) -> Option<Instant> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.moment()
    }
    fn keep(&self, first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        if let Ready::Linger(_) = self.ready {
            if let Some(at) = self.moment().filter(|at| self.clock.now() < *at) {
                self.early.fetch_add(1, Ordering::SeqCst);
                self.clock.sleep_until(at);
            }
        }
        *self.last.lock().unwrap() = Some(self.clock.now());
        self.calls.lock().unwrap().push((first, last, self.clock.elapsed()));
        self.inner.keep(first, last, records)
    }
}

/// Opens a store whose thread of the sink waits for `ready_at` by `clock` (`testing::SINK_CLOCK`).
fn open_on_clock(path: &Path, clock: &Arc<testing::TestClock>, sink: Arc<dyn LogSink>, o: Options) -> Result<Store> {
    testing::SINK_CLOCK.with(|c| *c.borrow_mut() = Some(clock.clone()));
    let st = Store::open(path, Options { log_sink: Some(sink), ..o });
    testing::SINK_CLOCK.with(|c| *c.borrow_mut() = None);
    st
}

fn plain(durability: Durability) -> Options {
    Options { durability, commit_interval: None, ..Default::default() }
}

/// Waits (at most 60 s of the machine) until `cond`.
fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !cond() {
        assert!(Instant::now() < end, "{what}: not in 60 s");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Moves the clock by `step` each time something waits for it, until `done` (at most 20 steps). After each step it
/// waits until `done`, or until a new wait for the clock began (of the store or of the sink).
fn step_clock(clock: &testing::TestClock, step: Duration, done: impl Fn() -> bool) {
    wait_for("something waits for the clock", || done() || clock.waiting() > 0);
    for _ in 0..20 {
        if done() {
            return;
        }
        let seen = clock.waits();
        clock.advance(step);
        wait_for("a step of the clock", || done() || (clock.waits() > seen && clock.waiting() > 0));
    }
    panic!("20 steps of the clock, and the writes did not end");
}

/// Lets go of every wait for the clock when a failed assert ends the test (made inside a scope of threads that wait
/// for the clock, which joins them): the test then ends, where it waited for those threads for ever.
struct LetGo<'a>(&'a testing::TestClock);

impl Drop for LetGo<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.advance(Duration::from_secs(7200));
        }
    }
}

/// Runs `f` on a thread of its own and returns its answer; fails the test when it has none in 60 s of the machine
/// (the thread then stays, and the test process ends without it).
fn in_time<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| panic!("{what}: no answer in 60 s"))
}

/// A sink with a rate limit (at most one call per 250 ms, by the clock) and `ready_at`: a write comes right after a
/// call, and while the store waits for the moment of the sink, 7 more writes come. All 8 go in ONE call at 250 ms,
/// and each waits 250 ms. Before H7 the store gave the first one alone at once, the sink waited inside `keep` until
/// 250 ms, and the 7 others went in a second call, which waited until 500 ms: three calls, and 7 writes that waited
/// two lingers.
#[test]
fn records_that_come_while_the_store_waits_for_the_sink_go_in_one_call() -> Result<()> {
    const LINGER: Duration = Duration::from_millis(250);
    let dir = Dir::new("linger");
    let clock = testing::TestClock::new();
    let sink = ClockSink::new(&clock, Ready::Linger(LINGER));
    let st = open_on_clock(&dir.0, &clock, sink.clone(), plain(Durability::Os))?;
    st.write(vec![span("l", "first", now_ms())])?; // no call before it: at once, at 0 ms
    assert_eq!(sink.calls(), vec![(1, 1, Duration::ZERO)], "the first call");
    let waits = std::thread::scope(|s| {
        let _let_go = LetGo(&clock);
        let write = |id: String| {
            let (st, clock) = (&st, &clock);
            s.spawn(move || {
                let t0 = clock.elapsed();
                st.write(vec![span("l", &id, now_ms())]).map(|_| clock.elapsed() - t0)
            })
        };
        let mut hs = vec![write("w1".into())];
        // Record 2 waits for the clock: for the moment of the sink in the store (H7), or in `keep` (before).
        wait_for("record 2 waits for the sink", || clock.waiting() > 0);
        hs.extend((2..9).map(|i| write(format!("w{i}"))));
        // In the queue, not only in the file: `Wal::append` writes the file first and puts the record in the queue
        // after, so a clock moved between the two would send record 9 in a third call.
        wait_for("the 8 writes reach the queue of the sink", || testing::sink_waiting(&st) >= 8);
        step_clock(&clock, LINGER, || hs.iter().all(|h| h.is_finished()));
        hs.into_iter().map(|h| h.join().unwrap()).collect::<Result<Vec<_>>>()
    })?;
    assert_eq!(sink.calls(), vec![(1, 1, Duration::ZERO), (2, 9, LINGER)], "the calls (first, last, time by the clock): the 8 records that came during the wait go in one call at 250 ms");
    assert_eq!(waits, vec![LINGER; 8], "the wait of each write by the clock: one linger");
    assert_eq!(sink.early.load(Ordering::SeqCst), 0, "a call came before the moment the sink said");
    assert_eq!(sink.asked(), 2, "the store asks once for each call");
    sink.inner.check();
    let kept = sink.inner.records.lock().unwrap().clone();
    let in_files = log_records(&dir.0);
    assert_eq!(in_files.len(), 9, "the test is wrong: the log has {} records", in_files.len());
    for (seq, bytes) in &in_files {
        assert_eq!(kept.get(seq), Some(bytes), "record {seq} of the log file is not the sink's");
    }
    st.close()
}

/// The control: a sink with the default `ready_at` (None) never makes the store wait for the clock. 20 writes, one
/// after the other and 8 at once, end with the clock at 0 and no wait for it; the records reach the sink in order.
#[test]
fn a_sink_with_the_default_ready_at_makes_no_write_wait() -> Result<()> {
    let dir = Dir::new("default-ready");
    let clock = testing::TestClock::new();
    let sink = TestSink::new();
    let st = open_on_clock(&dir.0, &clock, sink.clone(), plain(Durability::Os))?;
    for i in 0..12 {
        st.write(vec![span("d", &format!("a{i}"), now_ms())])?;
    }
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..8).map(|i| {
            let st = &st;
            s.spawn(move || st.write(vec![span("d", &format!("b{i}"), now_ms())]))
        }).collect();
        hs.into_iter().try_for_each(|h| h.join().unwrap().map(drop))
    })?;
    assert_eq!((clock.elapsed(), clock.waits()), (Duration::ZERO, 0), "a sink with no moment made the store wait for the clock");
    assert_eq!(sink.last(), 20, "the sink has every record");
    sink.check();
    st.close()
}

/// The wait for `ready_at` has a bound, `MAX_SINK_READY_WAIT` (1 s): a sink that answers an hour from now gets its
/// call 1 s after the ask by the clock, and not before.
#[test]
fn a_moment_far_away_makes_the_store_wait_at_most_one_second() -> Result<()> {
    assert_eq!(MAX_SINK_READY_WAIT, Duration::from_secs(1), "the bound of the docs");
    let dir = Dir::new("far");
    let clock = testing::TestClock::new();
    let sink = ClockSink::new(&clock, Ready::Far);
    let st = open_on_clock(&dir.0, &clock, sink.clone(), plain(Durability::Os))?;
    let at = std::thread::scope(|s| {
        let _let_go = LetGo(&clock);
        let h = s.spawn(|| st.write(vec![span("f", "1", now_ms())]).map(|_| clock.elapsed()));
        wait_for("the store waits for the moment of the sink", || clock.waiting() > 0 || h.is_finished());
        assert!(!h.is_finished(), "the write returned at once: the store did not wait for the moment of the sink (calls {:?})", sink.calls());
        clock.advance(MAX_SINK_READY_WAIT - Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(100)); // a call now is too early (this look can only miss one)
        assert!(sink.calls().is_empty(), "keep came before the bound: {:?}", sink.calls());
        clock.advance(Duration::from_millis(1));
        wait_for("the call at the bound", || h.is_finished());
        h.join().unwrap()
    })?;
    assert_eq!(at, MAX_SINK_READY_WAIT, "the write returned at {at:?} by the clock");
    assert_eq!(sink.calls(), vec![(1, 1, MAX_SINK_READY_WAIT)]);
    assert_eq!(sink.asked(), 1);
    sink.inner.check();
    st.close()
}

/// The bound on the clock of the machine: a sink that answers an hour from now. The write waits for the bound (it
/// cannot return before it), and returns long before the hour (30 s: a busy machine).
#[test]
fn the_bound_holds_on_the_clock_of_the_machine() -> Result<()> {
    struct Far;
    impl LogSink for Far {
        fn start(&self) -> std::io::Result<SinkHolds> {
            Ok(SinkHolds::Nothing)
        }
        fn keep(&self, _: u64, _: u64, _: &LogRecords<'_>) -> std::io::Result<()> {
            Ok(())
        }
        fn ready_at(&self) -> Option<Instant> {
            Some(Instant::now() + Duration::from_secs(3600))
        }
    }
    let dir = Dir::new("far-machine");
    let st = Arc::new(Store::open(&dir.0, Options { log_sink: Some(Arc::new(Far)), ..plain(Durability::Os) })?);
    let s2 = st.clone();
    let took = in_time("a write with a sink that answers an hour from now", move || {
        let t0 = Instant::now();
        s2.write(vec![span("m", "1", now_ms())]).map(|_| t0.elapsed())
    })?;
    assert!(took >= MAX_SINK_READY_WAIT && took < Duration::from_secs(30), "the write took {took:?}");
    Arc::into_inner(st).unwrap().close()
}

/// A moment that moves on every ask (300 ms from now, each time) does not make the wait longer: the store asks once
/// for each call. Two writes, one after the other: two asks, two calls, each 300 ms after its ask.
#[test]
fn a_moment_that_moves_on_every_ask_does_not_make_the_wait_longer() -> Result<()> {
    const MOVE: Duration = Duration::from_millis(300);
    let dir = Dir::new("moving");
    let clock = testing::TestClock::new();
    let sink = ClockSink::new(&clock, Ready::Moving(MOVE));
    let st = open_on_clock(&dir.0, &clock, sink.clone(), plain(Durability::Os))?;
    for n in 1..=2u64 {
        let waited = std::thread::scope(|s| {
            let _let_go = LetGo(&clock);
            let h = s.spawn(|| {
                let t0 = clock.elapsed();
                st.write(vec![span("m", &format!("{n}"), now_ms())]).map(|_| clock.elapsed() - t0)
            });
            wait_for("the store waits for the moment of the sink", || clock.waiting() > 0 || h.is_finished());
            assert!(!h.is_finished(), "write {n} returned at once: the store did not wait for the moment of the sink");
            clock.advance(MOVE);
            wait_for("the call 300 ms after the ask (a store that asks again in its wait never calls)", || h.is_finished());
            h.join().unwrap()
        })?;
        assert_eq!(waited, MOVE, "write {n} waited {waited:?} by the clock");
    }
    assert_eq!(sink.calls(), vec![(1, 1, MOVE), (2, 2, MOVE * 2)]);
    assert_eq!(sink.asked(), 2, "one ask for each call");
    sink.inner.check();
    st.close()
}

/// `commit`, `close` and the drop of a store do not wait for the moment of the sink: a sink that answers an hour from
/// now, and the record of the retention timer waiting for it (no caller waits for that one). A commit returns, and
/// `close` (or the drop) gives the sink the record at once (no record can come any more): each with the clock at 0.
#[test]
fn commit_close_and_drop_do_not_wait_for_the_moment_of_the_sink() -> Result<()> {
    for close in [true, false] {
        let dir = Dir::new("close-far");
        {
            let st = Store::open(&dir.0, plain(Durability::Os))?;
            st.write(vec![span("old", "s", OLD)])?;
            st.close()?;
        }
        let clock = testing::TestClock::new();
        let sink = ClockSink::new(&clock, Ready::Far);
        let st = open_on_clock(&dir.0, &clock, sink.clone(), Options { retention: Some(Duration::from_secs(3600)), ..plain(Durability::Os) })?;
        wait_for("the record of the retention timer waits for the sink", || clock.waiting() > 0 || !sink.calls().is_empty());
        let st = Arc::new(st);
        let s2 = st.clone();
        in_time("a commit while the store waits for the moment of the sink", move || s2.commit().map(drop))?;
        let st = Arc::into_inner(st).unwrap();
        let res = in_time(if close { "close" } else { "the drop" }, move || match close {
            true => st.close(),
            false => {
                drop(st);
                Ok(())
            }
        });
        res?;
        assert_eq!(clock.elapsed(), Duration::ZERO, "the test is wrong: the clock moved");
        let calls = sink.calls();
        assert_eq!(calls.len(), 1, "close {close}: the calls {calls:?}");
        let bytes = sink.inner.records.lock().unwrap()[&calls[0].0].clone();
        assert!(String::from_utf8_lossy(&bytes[16..]).starts_with("{\"DropBefore\":"), "record {} is not the drop of the timer", calls[0].0);
        assert_eq!(sink.asked(), 1, "close {close}: the asks of the store (one for the record of the timer, none at the close)");
        sink.inner.check();
    }
    Ok(())
}

/// A panic of `ready_at` is an error of the sink, as a panic of `keep`: the write gets the error and the store
/// fails; `keep` never gets the record; the record is in the local log, and the next open applies it. A caller must
/// never wait for a thread of the sink that is gone.
#[test]
fn a_panic_of_ready_at_fails_the_store_as_a_panic_of_keep() -> Result<()> {
    let dir = Dir::new("ready-panic");
    let clock = testing::TestClock::new();
    let sink = ClockSink::new(&clock, Ready::Panic);
    let st = Arc::new(Store::open(&dir.0, Options { log_sink: Some(sink.clone()), ..plain(Durability::Os) })?);
    let s2 = st.clone();
    let e = in_time("a write whose ready_at panics", move || s2.write(vec![span("p", "1", now_ms())])).err().expect("the write succeeded while ready_at of the sink panicked");
    assert!(e.to_string().contains("ready_at") && e.to_string().contains("panicked"), "{e}");
    assert!(matches!(st.health(), Health::Failed(m) if m.contains("ready_at")), "{:?}", st.health());
    assert!(st.write(vec![span("p", "2", now_ms())]).is_err(), "a write after the failure");
    assert!(sink.calls().is_empty(), "keep got a call: {:?}", sink.calls());
    let st = Arc::into_inner(st).unwrap();
    assert!(st.close().is_err(), "the close of a store whose sink failed said Ok");
    let st = Store::open(&dir.0, plain(Durability::Os))?;
    assert_eq!(st.span_count(), 1, "the open applies the local log: the record");
    st.close()
}
