//! The log sink (`Options::log_sink`): a copy of every record of the write log, kept somewhere else before a write
//! returns (ANU-122).
//!
//! The store gives a sink the exact bytes of its log, in order, with no gap, each record once. A write call returns
//! success only after the sink has its record. What the sink does with the bytes is its own business: a file on a
//! second disk, a volume in another zone, an object in the user's own bucket. A user who later writes those bytes
//! back as files of the write log (`wal/<20 digits of the first record>.log`) gets the accepted writes back at the
//! next open. The bytes are opaque: the form of a record is not an API, and there is no public decoder of it. It is
//! a copy for a replay, not a stream of changes.
//!
//! The parts: a caller appends its record to the log as before (`Wal::append`, under the lock of the log), and the
//! log puts the bytes in the queue of the sink (`Queue::push`), in the order of the numbers. One thread of the store
//! (`run`) takes everything that waits, gives it to `LogSink::keep` in one call, and moves `kept`. A caller waits
//! for `kept` to reach its number (`Queue::wait_kept`): many callers share one call, as many share one disk flush
//! (`wal::Flusher`). A record that no caller waits for (the retention timer) goes in its place all the same.
//!
//! A sink with a rate limit (H7, ANU-128): before it takes the records that wait, the thread asks the sink when it
//! can take the call (`LogSink::ready_at`) and waits until then (`Queue::linger`), so the records that come meanwhile
//! go in the same call. The wait ends at most `MAX_SINK_READY_WAIT` after the ask, and at once when the store closes.
//!
//! The open (the review of H1): the sink says first what it holds (`LogSink::start`). A record can be in the local
//! log and not in the copy: its `keep` failed, or the process died while `keep` waited. The open gives the sink
//! every such record (`Wal::give_to_sink`) before it returns, and the log keeps each of its files until the sink has
//! all its records (`Wal::committed` deletes up to the lesser of the commit and `Queue::kept`). A copy that holds a
//! record the local log does not (it is ahead: the machine lost the end of its log) refuses the open (`Wal::open`).

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::wal::Bytes;

/// What a log sink holds when a store opens: the answer of `LogSink::start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkHolds {
    /// No record: a new copy. The store gives it every record that its write log still has, from the oldest one,
    /// then every new record. A restore needs a backup that holds the records before the first one it got.
    Nothing,
    /// Every record from the first one it holds up to and with this number, with no gap, and none after it.
    UpTo(u64),
}

/// Where a copy of the write log goes: `Options::log_sink`.
///
/// The store calls `start` once, at `Store::open`, before it reads its write log. Then it calls `keep`:
///
/// 1. Before the open returns: with every record of its log after the last one that `start` said (records the copy
///    lacks).
/// 2. From then on: with every record it appends to its write log.
///
/// The records come in the order of their numbers, with no gap, each record once, one call at a time (from one thread
/// of the store).
///
/// A write call (`write`, `upsert`, `write_scores`, `delete_trace`, `delete_traces`, `drop_before`) returns success
/// only after `keep` returned `Ok` for its record. There is no time limit: a `keep` that never returns holds every
/// write, and `close`, for good.
///
/// An `Err` of `keep` fails the store (`Health::Failed`): no later write is accepted until the store is opened again. A
/// sink that wants to try again after an error does so inside `keep`.
///
/// A record that `keep` got can still be lost with the machine when no caller was answered yet, and a record whose
/// call got an error can still be in the local log: at the next open the store applies its own log, as always, and
/// gives the sink that record too.
///
/// A sink that keeps each call as a file of the write log in a folder on a second disk, and the number of its last
/// record in a file of its own (the example of `docs/guide/log-sink.md`):
///
/// ```no_run
/// use std::{fs, io::Write, path::{Path, PathBuf}, sync::Arc};
/// use magpiedb::{Durability, LogRecords, LogSink, Options, SinkHolds, Store};
///
/// struct SecondDisk(PathBuf);
///
/// /// A new file, whole or not at all: a temporary file, flushed, renamed, and the folder flushed.
/// fn write_new(dir: &Path, name: &str, fill: impl FnOnce(&mut fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
///     let tmp = dir.join(format!("{name}.tmp"));
///     let mut f = fs::File::create(&tmp)?;
///     fill(&mut f)?;
///     f.sync_all()?;
///     fs::rename(&tmp, dir.join(name))?;
///     fs::File::open(dir)?.sync_all()
/// }
///
/// impl LogSink for SecondDisk {
///     fn start(&self) -> std::io::Result<SinkHolds> {
///         fs::create_dir_all(&self.0)?;
///         match fs::read_to_string(self.0.join("last")) {
///             Ok(n) => Ok(SinkHolds::UpTo(n.trim().parse().map_err(std::io::Error::other)?)),
///             Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SinkHolds::Nothing),
///             Err(e) => Err(e), // cannot tell what it holds: the open is refused
///         }
///     }
///     fn keep(&self, first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
///         write_new(&self.0, &format!("{first:020}.log"), |f| {
///             records.blocks().try_for_each(|block| f.write_all(block)) // at most 1 MiB each
///         })?;
///         write_new(&self.0, "last", |f| write!(f, "{last}"))
///     }
/// }
///
/// let sink: Arc<dyn LogSink> = Arc::new(SecondDisk("/mnt/second-disk/log-copy".into()));
/// let _store = Store::open("./store", Options { durability: Durability::Disk, log_sink: Some(sink), ..Default::default() })?;
/// # Ok::<(), magpiedb::Error>(())
/// ```
pub trait LogSink: Send + Sync {
    /// Called once by `Store::open`, before it reads its write log: what this sink holds.
    ///
    /// - `UpTo(n)`: every record up to n.
    /// - `Nothing`: a new copy. Never answer this for a copy that holds records: the store would give it records again,
    ///   from the oldest one its log has.
    /// - An `Err`: the sink cannot tell what it holds (there is no "I do not know"). The open is refused with it, as
    ///   with a panic.
    ///
    /// The store then gives `keep` every record of its log after that one, and the open returns only after `keep`
    /// returned `Ok` for all of them.
    ///
    /// The open is refused, before it changes anything, in two cases:
    ///
    /// - The copy is AHEAD of the store's log: it holds a record that the log does not (the machine lost the end of its
    ///   log). Restore the store from the copy first.
    /// - The copy ends before the oldest record that the log still has: a gap that nothing can fill.
    fn start(&self) -> std::io::Result<SinkHolds>;

    /// Keep these records: `first_seq` to `last_seq`, every number between them, in order.
    ///
    /// `records` gives the bytes of each record exactly as they are in the log file: written one after the other into a
    /// file named `<first_seq as 20 digits>.log`, they are a file of the write log.
    ///
    /// The bytes are in memory until this returns, in blocks of at most 1 MiB (`LogRecord::blocks`). Never copy them
    /// into one buffer per record or per call for no reason: a record can be tens of megabytes.
    ///
    /// The callers of these records wait until this returns.
    fn keep(&self, first_seq: u64, last_seq: u64, records: &LogRecords<'_>) -> std::io::Result<()>;

    /// When this sink can take its next `keep` call. `None` (the default): at once, as a sink with no limit.
    ///
    /// It is for a sink with a rate limit, for example at most one call per 250 ms (one object in a bucket each time):
    /// return the moment of the last call plus 250 ms.
    ///
    /// When records wait for the sink, the store asks this once, then waits until that moment BEFORE it takes them. The
    /// records that come meanwhile go in the same `keep` call, so a write waits about one such wait, not two. The
    /// callers of the records wait too, as they wait for `keep`.
    ///
    /// - A moment that has passed means at once.
    /// - A moment more than `MAX_SINK_READY_WAIT` (1 s) after the ask counts as 1 s after it.
    /// - At `close` (and when the store goes) the store does not ask and does not wait. So `keep` can come before the
    ///   moment: take the records then (wait inside `keep` if the limit must hold).
    ///
    /// It is called from the thread of the sink, with no lock of the store held, before each `keep` call. Return at
    /// once: the store does not bound the time of this call. A panic of it is an error of the sink: the store fails, as
    /// with a panic of `keep`.
    // Two waits would be: the call of the first record, then the sink's own wait inside `keep` with the records that
    // came behind it. The store asks once for each call, so a moment that moves on every ask does not make a wait
    // longer. At `close` no record can come any more.
    fn ready_at(&self) -> Option<Instant> {
        None
    }
}

/// The longest wait of the store for `LogSink::ready_at` before one `keep` call: 1 s.
///
/// A later moment counts as 1 s after the ask.
pub const MAX_SINK_READY_WAIT: Duration = Duration::from_secs(1);

/// A clock that moves only when a test moves it (`testing::SINK_CLOCK`). A store opened on a thread that set it waits
/// for `LogSink::ready_at` by this clock, not by the time of the machine. For tests only.
#[doc(hidden)]
pub struct TestClock {
    base: Instant,
    state: Mutex<ClockState>,
    moved: Condvar,
}

#[derive(Default)]
struct ClockState {
    /// The time since `base`.
    at: Duration,
    /// The threads that wait for this clock now.
    waiting: usize,
    /// The waits for this clock that began, all together.
    waits: u64,
}

impl TestClock {
    pub fn new() -> Arc<TestClock> {
        Arc::new(TestClock { base: Instant::now(), state: Mutex::new(ClockState::default()), moved: Condvar::new() })
    }

    /// Now by this clock: the moment it was made, plus each `advance`.
    pub fn now(&self) -> Instant {
        self.base + self.state.lock().unwrap().at
    }

    /// The time since the clock was made, by this clock.
    pub fn elapsed(&self) -> Duration {
        self.state.lock().unwrap().at
    }

    pub fn advance(&self, by: Duration) {
        self.state.lock().unwrap().at += by;
        self.moved.notify_all();
    }

    /// Blocks until this clock is at `until`: for a sink of a test that waits inside `keep`.
    pub fn sleep_until(&self, until: Instant) {
        let mut st = self.state.lock().unwrap();
        st.waiting += 1;
        st.waits += 1;
        while self.base + st.at < until {
            st = self.moved.wait(st).unwrap();
        }
        st.waiting -= 1;
    }

    /// The threads that wait for this clock now: the thread of a sink in its wait for `ready_at`, and `sleep_until`.
    pub fn waiting(&self) -> usize {
        self.state.lock().unwrap().waiting
    }

    /// The waits for this clock that began since it was made.
    pub fn waits(&self) -> u64 {
        self.state.lock().unwrap().waits
    }

    fn begin_wait(&self) {
        let mut st = self.state.lock().unwrap();
        st.waiting += 1;
        st.waits += 1;
    }

    fn end_wait(&self) {
        self.state.lock().unwrap().waiting -= 1;
    }
}

/// The clock of the wait for `LogSink::ready_at`: the machine's, or a test's (`testing::SINK_CLOCK`).
enum Clock {
    Machine,
    Test(Arc<TestClock>),
}

impl Clock {
    fn now(&self) -> Instant {
        match self {
            Clock::Machine => Instant::now(),
            Clock::Test(c) => c.now(),
        }
    }
}

impl std::fmt::Debug for dyn LogSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LogSink")
    }
}

/// The records of one `LogSink::keep` call.
pub struct LogRecords<'a> {
    held: &'a [Held],
}

impl<'a> LogRecords<'a> {
    /// How many records.
    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// The bytes of all the records.
    pub fn bytes(&self) -> u64 {
        self.held.iter().map(|h| h.bytes.len() as u64).sum()
    }

    /// The records, in order.
    pub fn iter(&self) -> impl Iterator<Item = LogRecord<'a>> + 'a {
        self.held.iter().map(|h| LogRecord { held: h })
    }

    /// The bytes of all the records, block after block, in order: the bytes of a file of the write log.
    pub fn blocks(&self) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.held.iter().flat_map(|h| h.bytes.blocks())
    }
}

/// One record of the write log, as its bytes.
#[derive(Clone, Copy)]
pub struct LogRecord<'a> {
    held: &'a Held,
}

impl<'a> LogRecord<'a> {
    /// The number of the record.
    pub fn seq(&self) -> u64 {
        self.held.seq
    }

    /// Its bytes in the log file.
    pub fn len(&self) -> usize {
        self.held.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.bytes.len() == 0
    }

    /// Its bytes, block after block (at most 1 MiB each): the bytes of the record in the log file.
    pub fn blocks(&self) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.held.bytes.blocks()
    }
}

/// A record that waits for the sink: its number and its bytes (the blocks that the append wrote).
pub(crate) struct Held {
    seq: u64,
    bytes: Bytes,
}

/// The queue to the sink, shared by the callers, the log and the thread of the sink.
pub(crate) struct Queue {
    sink: Arc<dyn LogSink>,
    state: Mutex<State>,
    /// For the thread of the sink: a record came, or the store closes.
    came: Condvar,
    /// For the callers: `kept` moved, room came, or the sink failed.
    moved: Condvar,
    /// `Options::max_sink_bytes`.
    max_bytes: usize,
    /// Called once when `keep` fails, with the reason: fails the store (`Shared::failed`).
    on_fail: Box<dyn Fn(&str) + Send + Sync>,
    /// The clock of the wait for `LogSink::ready_at`.
    clock: Clock,
}

#[derive(Default)]
struct State {
    queue: Vec<Held>,
    /// Bytes that callers reserved for a record that is not in the queue yet (`reserve`).
    reserved: usize,
    /// Bytes of the records in the queue and in the `keep` call that runs.
    queued: usize,
    /// Every record up to this number is kept.
    kept: u64,
    /// `keep` failed (or panicked): why. No later call.
    failed: Option<String>,
    /// The store closes: the thread gives the sink what is left, then ends.
    closing: bool,
    /// The thread waits for the moment of `LogSink::ready_at` (`linger`): a record that comes does not wake it.
    lingering: bool,
}

impl Queue {
    /// `kept`: the sink has every record up to this number already (`LogSink::start`, `Wal::sink_from`). `clock`: a
    /// clock of a test for the wait for `LogSink::ready_at` (`testing::SINK_CLOCK`); None: the machine's.
    pub fn new(sink: Arc<dyn LogSink>, kept: u64, max_bytes: usize, on_fail: Box<dyn Fn(&str) + Send + Sync>, clock: Option<Arc<TestClock>>) -> Arc<Queue> {
        let state = State { kept, ..Default::default() };
        let clock = clock.map_or(Clock::Machine, Clock::Test);
        Arc::new(Queue { sink, state: Mutex::new(state), came: Condvar::new(), moved: Condvar::new(), max_bytes, on_fail, clock })
    }

    /// Every record up to this number is with the sink. The log deletes no file with a later record
    /// (`Wal::committed`).
    pub fn kept(&self) -> u64 {
        self.state.lock().unwrap().kept
    }

    /// A record of the local log that the sink lacks, given at the open (`Wal::give_to_sink`): in the queue in the
    /// order of the numbers, with room as a caller's record (`max_sink_bytes`).
    pub fn give(&self, seq: u64, bytes: Bytes) -> crate::Result<()> {
        let n = bytes.len();
        self.reserve(n)?;
        self.push(seq, bytes);
        self.release(n);
        Ok(())
    }

    fn refused(why: &str) -> crate::Error {
        crate::Error::Io(std::io::Error::other(format!("the log sink failed earlier, and the store takes no write: {why}")))
    }

    /// Room for a record of `bytes` bytes (`Options::max_sink_bytes`): waits while the bytes that wait for the sink
    /// and this record are more than the limit, then reserves them. A record larger than the whole limit goes in
    /// alone. The caller holds no lock. Give the bytes back with `release` once the record is in the queue (or
    /// was not appended).
    pub fn reserve(&self, bytes: usize) -> crate::Result<()> {
        let mut st = self.state.lock().unwrap();
        loop {
            if let Some(why) = &st.failed {
                return Err(Queue::refused(why));
            }
            let held = st.reserved + st.queued;
            if held == 0 || held.saturating_add(bytes) <= self.max_bytes {
                st.reserved += bytes;
                return Ok(());
            }
            st = self.moved.wait(st).unwrap();
        }
    }

    pub fn release(&self, bytes: usize) {
        let mut st = self.state.lock().unwrap();
        st.reserved -= bytes;
        drop(st);
        self.moved.notify_all();
    }

    /// The sink failed: why.
    pub fn failed(&self) -> Option<String> {
        self.state.lock().unwrap().failed.clone()
    }

    /// A record that the log has just appended (`Wal::append`, under the lock of the log: so the queue is in the
    /// order of the numbers). Its bytes count from here until `keep` returns.
    pub fn push(&self, seq: u64, bytes: Bytes) {
        let mut st = self.state.lock().unwrap();
        if st.failed.is_some() {
            return; // no call any more: the record stays in the local log only, and its caller gets the error
        }
        st.queued += bytes.len();
        st.queue.push(Held { seq, bytes });
        let wake = !st.lingering; // in its wait for `ready_at` the thread takes it at the end of the wait
        drop(st);
        if wake {
            self.came.notify_one();
        }
    }

    /// Returns when the sink has record `seq`, or with the error of the sink.
    pub fn wait_kept(&self, seq: u64) -> crate::Result<()> {
        let mut st = self.state.lock().unwrap();
        loop {
            if st.kept >= seq {
                return Ok(());
            }
            if let Some(why) = &st.failed {
                return Err(Queue::refused(why));
            }
            st = self.moved.wait(st).unwrap();
        }
    }

    /// The bytes that wait for the sink now (`testing::sink_bytes`).
    pub fn held(&self) -> usize {
        let st = self.state.lock().unwrap();
        st.reserved + st.queued
    }

    /// The records in the queue now, not yet taken by the thread (`testing::sink_waiting`).
    pub fn waiting(&self) -> usize {
        self.state.lock().unwrap().queue.len()
    }

    /// Starts the thread of the sink.
    pub fn spawn(self: &Arc<Queue>) -> std::io::Result<JoinHandle<()>> {
        let q = self.clone();
        std::thread::Builder::new().name("magpie-sink".into()).spawn(move || q.run())
    }

    /// The thread of the sink: one `keep` call at a time, with everything that waits. Before it takes the records
    /// that wait, it asks the sink when it can take the call (`LogSink::ready_at`) and waits until then (`linger`):
    /// the records that come meanwhile go in the same call.
    fn run(&self) {
        loop {
            let batch = {
                let mut st = self.state.lock().unwrap();
                while st.queue.is_empty() && !st.closing && st.failed.is_none() {
                    st = self.came.wait(st).unwrap();
                }
                if st.failed.is_some() || st.queue.is_empty() {
                    return; // failed, or closing with nothing left
                }
                if !st.closing {
                    // Code of the user: with no lock (a caller appends under the lock of the log, then takes this
                    // one). Only this thread takes records or fails the queue, so they still wait after it.
                    let (first, last) = (st.queue[0].seq, st.queue[st.queue.len() - 1].seq);
                    drop(st);
                    let at = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.sink.ready_at()));
                    let Ok(at) = at else {
                        // A panic of the sink is an error of the sink: a caller must never wait for a thread that is gone.
                        self.fail(self.state.lock().unwrap(), format!("ready_at panicked before the call of records {first} to {last}"));
                        return;
                    };
                    st = self.linger(at);
                }
                std::mem::take(&mut st.queue)
            };
            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);
            let bytes: usize = batch.iter().map(|h| h.bytes.len()).sum();
            // A panic of the sink is an error of the sink: a caller must never wait for a thread that is gone.
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.sink.keep(first, last, &LogRecords { held: &batch })));
            // The bytes stay in memory until `keep` returned: a commit may have deleted their log file already.
            drop(batch);
            let why = match res {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("keep of records {first} to {last} failed: {e}")),
                Err(_) => Some(format!("keep of records {first} to {last} panicked")),
            };
            let mut st = self.state.lock().unwrap();
            st.queued -= bytes;
            if let Some(why) = why {
                self.fail(st, why);
                return;
            }
            st.kept = last;
            drop(st);
            self.moved.notify_all();
        }
    }

    /// The wait for the moment of `LogSink::ready_at`: until `at`, at most `MAX_SINK_READY_WAIT` after now, or until
    /// the store closes (no record can come any more). `None`, or a moment that has passed: no wait. Records that
    /// come meanwhile do not wake the thread (`State::lingering`). Returns with the lock, the records still there.
    fn linger(&self, at: Option<Instant>) -> MutexGuard<'_, State> {
        let mut st = self.state.lock().unwrap();
        let now = self.clock.now();
        let Some(until) = at.and_then(|at| Some(at.min(now.checked_add(MAX_SINK_READY_WAIT)?))) else { return st };
        if st.closing || until <= now {
            return st;
        }
        st.lingering = true;
        if let Clock::Test(c) = &self.clock {
            c.begin_wait();
        }
        loop {
            let now = self.clock.now();
            if st.closing || now >= until {
                break;
            }
            // The clock of a test moves by hand: look at it again every millisecond.
            let wait = match &self.clock {
                Clock::Machine => until - now,
                Clock::Test(_) => Duration::from_millis(1),
            };
            st = self.came.wait_timeout(st, wait).unwrap().0;
        }
        if let Clock::Test(c) = &self.clock {
            c.end_wait();
        }
        st.lingering = false;
        st
    }

    /// The sink failed (an error or a panic of `keep` or `ready_at`): no later call. What waits is never given: those
    /// callers get the error, and the store fails (`on_fail`).
    fn fail(&self, mut st: MutexGuard<'_, State>, why: String) {
        st.failed = Some(why.clone());
        let left: usize = st.queue.drain(..).map(|h| h.bytes.len()).sum();
        st.queued -= left;
        drop(st);
        (self.on_fail)(&why);
        self.moved.notify_all();
    }

    /// The store closes (its writer thread has ended, so no record comes any more): the thread gives the sink what
    /// is left and ends. The caller joins the thread, then asks `failed`.
    pub fn close(&self) {
        self.state.lock().unwrap().closing = true;
        self.came.notify_all();
    }
}
