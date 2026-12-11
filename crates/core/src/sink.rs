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

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::wal::Bytes;

/// Where a copy of the write log goes: `Options::log_sink`.
///
/// The store calls `start` once, at `Store::open`, after it applied the log again, and then `keep` with every record
/// it appends to its write log: in order of their numbers, with no gap, each record once, one call at a time (from
/// one thread of the store). A write call (`write`, `upsert`, `write_scores`, `delete_trace`, `delete_traces`,
/// `drop_before`) returns success only after `keep` returned `Ok` for its record. A sink that wants to try again
/// after an error does so inside `keep`: an `Err` fails the store (`Health::Failed`), and no later write is
/// accepted until the store is opened again.
///
/// A record that `keep` got can still be lost with the machine when no caller was answered yet, and a record whose
/// call got an error can still be in the local log: at the next open the store applies its own log, as always. The
/// sink is a second home for the accepted writes, not the judge of them.
///
/// A sink that keeps each call as a file of the write log in a folder on a second disk (the example of
/// `docs/guide/log-sink.md`):
///
/// ```no_run
/// use std::{fs, io::Write, path::PathBuf, sync::Arc};
/// use magpiedb::{Durability, LogRecords, LogSink, Options, Store};
///
/// struct SecondDisk(PathBuf);
///
/// impl LogSink for SecondDisk {
///     fn start(&self, _next_seq: u64) -> std::io::Result<()> {
///         fs::create_dir_all(&self.0)
///     }
///     fn keep(&self, first: u64, _last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
///         let (tmp, name) = (self.0.join(format!("{first:020}.tmp")), self.0.join(format!("{first:020}.log")));
///         let mut f = fs::File::create(&tmp)?;
///         for block in records.blocks() {
///             f.write_all(block)?; // at most 1 MiB each: never one buffer per record
///         }
///         f.sync_all()?;
///         fs::rename(&tmp, &name)?;
///         fs::File::open(&self.0)?.sync_all() // the new name too
///     }
/// }
///
/// let sink: Arc<dyn LogSink> = Arc::new(SecondDisk("/mnt/second-disk/log-copy".into()));
/// let _store = Store::open("./store", Options { durability: Durability::Disk, log_sink: Some(sink), ..Default::default() })?;
/// # Ok::<(), magpiedb::Error>(())
/// ```
pub trait LogSink: Send + Sync {
    /// Called once by `Store::open`, after the replay of the write log and before any record: `next_seq` is the
    /// number of the first record that `keep` will get. An `Err` fails the open. A sink that holds a copy already
    /// can check here that the numbers go on (a store that was opened on another folder gives another number).
    fn start(&self, next_seq: u64) -> std::io::Result<()>;

    /// Keep these records: `first_seq` to `last_seq`, every number between them, in order. `records` gives the
    /// bytes of each record exactly as they are in the log file: written one after the other into a file named
    /// `<first_seq as 20 digits>.log`, they are a file of the write log. The bytes are in memory until this returns,
    /// in blocks of at most 1 MiB (`LogRecord::blocks`): never copy them into one buffer per record or per call for
    /// no reason, a record can be tens of megabytes. The callers of these records wait until this returns.
    fn keep(&self, first_seq: u64, last_seq: u64, records: &LogRecords<'_>) -> std::io::Result<()>;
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
}

impl Queue {
    /// `next_seq`: the number of the first record (`LogSink::start` got it).
    pub fn new(sink: Arc<dyn LogSink>, next_seq: u64, max_bytes: usize, on_fail: Box<dyn Fn(&str) + Send + Sync>) -> Arc<Queue> {
        let state = State { kept: next_seq.saturating_sub(1), ..Default::default() };
        Arc::new(Queue { sink, state: Mutex::new(state), came: Condvar::new(), moved: Condvar::new(), max_bytes, on_fail })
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
        drop(st);
        self.came.notify_one();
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

    /// Starts the thread of the sink.
    pub fn spawn(self: &Arc<Queue>) -> std::io::Result<JoinHandle<()>> {
        let q = self.clone();
        std::thread::Builder::new().name("magpie-sink".into()).spawn(move || q.run())
    }

    /// The thread of the sink: one `keep` call at a time, with everything that waits.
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
            match &why {
                None => st.kept = last,
                Some(why) => {
                    st.failed = Some(why.clone());
                    // What waits behind it is never given: those callers get the error.
                    let left: usize = st.queue.drain(..).map(|h| h.bytes.len()).sum();
                    st.queued -= left;
                }
            }
            drop(st);
            if let Some(why) = &why {
                (self.on_fail)(why);
            }
            self.moved.notify_all();
            if why.is_some() {
                return;
            }
        }
    }

    /// The store closes (its writer thread has ended, so no record comes any more): the thread gives the sink what
    /// is left and ends. The caller joins the thread, then asks `failed`.
    pub fn close(&self) {
        self.state.lock().unwrap().closing = true;
        self.came.notify_all();
    }
}
