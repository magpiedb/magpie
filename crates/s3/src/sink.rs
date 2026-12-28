//! The log sink of a writer with `Ack::Bucket`: a write call of the store returns only when its record is in the log row
//! in the bucket (`row.rs`; `magpiedb::LogSink`; docs/S3.md "An answer after the bucket").
//!
//! The engine gives the sink every record of its write log, in order, one `keep` call at a time, and answers a write only
//! after `keep` returned `Ok` for its record. Each call becomes one object of the row, or some when it is large.
//!
//! - **It holds until the start fence.** Nothing can be answered before it (`Phase`).
//! - **It does not give up.** An error of the bucket that goes away never fails the store: the same bytes go again to the
//!   same number until they are in the row, or the writer is fenced. The writes wait meanwhile.
//! - **Only a fence and damage are errors.** Then `keep` fails, the engine fails the store, and the process ends (the
//!   server watches `Status::failed`). There is no way back in a running process: the next start reads the row.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use magpiedb::{LogRecords, LogSink, SinkHolds};

use crate::plant;
use crate::row::{Counts, Error, Writer};
use crate::trouble::Trouble;

/// The most bytes of records in one object; a record that is larger goes alone. One request must be done within the
/// limit of the client (30 s), and a start reads whole objects into memory.
const MAX_OBJECT: usize = 8 << 20;

enum Phase {
    /// `Store::open` runs. It can append records itself (the outcome of a delete that was cut), and it returns only when
    /// the sink took them. Nobody waits for an answer to them, and the start fence comes only when a manifest holds them
    /// (`Prepared::open`): so they are taken, and counted.
    Opening,
    /// The store is open, and the start fence is not in the row yet: every `keep` waits.
    Held,
    /// The writer of the row. `None`: a `keep` has it.
    Open(Option<Writer>),
    Failed(String),
}

struct State {
    phase: Phase,
    /// The last record that needs no sink: a manifest or the row holds it, or will before the start fence.
    holds: u64,
    /// When the last object began (the linger).
    last_put: Option<Instant>,
    /// Why the last try of the object that is on its way failed.
    trying: Option<String>,
    objects: u64,
    records: u64,
    bytes: u64,
    last_object: u64,
    last_record: u64,
    counts: Counts,
}

/// Shared by the store, which has it as its `LogSink`, and by the status of the writer.
pub struct RowSink {
    linger: Duration,
    state: Mutex<State>,
    news: Condvar,
    /// The planted bug "ack-before-put" only: the object that goes after its answer.
    late: Mutex<Option<std::thread::JoinHandle<Writer>>>,
}

impl std::fmt::Debug for RowSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RowSink")
    }
}

impl RowSink {
    /// `holds`: the last record of the folder's commit or of the row, the larger one. `linger`: the least time between the
    /// starts of two objects; the writes that come meanwhile go in one.
    pub fn new(holds: u64, linger: Duration) -> RowSink {
        let state = State { phase: Phase::Opening, holds, last_put: None, trying: None, objects: 0, records: 0, bytes: 0, last_object: 0, last_record: 0, counts: Counts::default() };
        RowSink { linger, state: Mutex::new(state), news: Condvar::new(), late: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `Store::open` returned. The last record that the store holds: a manifest must hold it before the start fence, when
    /// the row does not.
    pub fn opened(&self) -> u64 {
        let mut st = self.lock();
        if matches!(st.phase, Phase::Opening) {
            st.phase = Phase::Held;
        }
        st.holds
    }

    /// The start fence is in the row: the sink may send. Refused when the writer does not go on right after `opened`.
    pub fn release(&self, writer: Writer) -> Result<(), String> {
        let mut st = self.lock();
        if writer.next_record() != st.holds + 1 {
            return Err(format!("the log in the bucket goes on from record {}, and the log of the store from record {}", writer.next_record(), st.holds + 1));
        }
        st.counts = writer.counts();
        if matches!(st.phase, Phase::Held) {
            st.phase = Phase::Open(Some(writer));
        }
        drop(st);
        self.news.notify_all();
        Ok(())
    }

    /// No `keep` succeeds any more: the start stopped, or the process ends.
    pub fn fail(&self, why: &str) {
        let mut st = self.lock();
        if !matches!(st.phase, Phase::Failed(_)) {
            st.phase = Phase::Failed(why.to_string());
        }
        drop(st);
        self.news.notify_all();
    }

    /// Why the sink failed, if it did.
    pub fn failed(&self) -> Option<String> {
        match &self.lock().phase {
            Phase::Failed(why) => Some(why.clone()),
            _ => None,
        }
    }

    /// How long the object that is on its way has waited for its answer. None: none is on its way.
    pub fn waits(&self) -> Option<Duration> {
        let st = self.lock();
        matches!(st.phase, Phase::Open(None)).then(|| st.last_put.map_or(Duration::ZERO, |at| at.elapsed()))
    }

    /// The part `log` of the status.
    pub fn json(&self) -> serde_json::Value {
        let waits = self.waits().map(|d| d.as_millis() as u64);
        let st = self.lock();
        let (state, error) = match &st.phase {
            Phase::Opening | Phase::Held => ("starting", None),
            Phase::Open(_) if st.trying.is_some() => ("retrying", st.trying.as_ref()),
            Phase::Open(_) => ("ok", None),
            Phase::Failed(why) => ("failed", Some(why)),
        };
        serde_json::json!({
            "state": state, "waitingMs": waits, "lastError": error, "objects": st.objects, "records": st.records, "bytes": st.bytes,
            "lastObject": st.last_object, "lastRecord": st.last_record.max(st.holds),
            "sentAgain": st.counts.sent_again, "readBack": st.counts.read_back,
        })
    }

    /// Waits for the start fence, and takes the writer out. None: the store opens, and nobody waits for these records.
    fn take(&self, last: u64) -> Result<Option<Writer>, String> {
        if let Some(late) = self.late.lock().unwrap().take() {
            return Ok(late.join().ok());
        }
        let mut st = self.lock();
        loop {
            match &mut st.phase {
                Phase::Failed(why) => return Err(why.clone()),
                Phase::Opening if !plant("open-waits-for-the-fence") => {
                    st.holds = last;
                    return Ok(None);
                }
                Phase::Open(w) if w.is_some() => return Ok(w.take()),
                _ => st = self.news.wait(st).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }

    /// Puts whole records into the row as one object, and sends it again until it is there or the writer is fenced.
    fn put(&self, w: &mut Writer, bytes: &[u8]) -> Result<(), String> {
        self.lock().last_put = Some(Instant::now());
        let (mut trouble, mut wait) = (Trouble::default(), Duration::from_millis(100));
        let mut sent = w.append(bytes);
        loop {
            let mut st = self.lock();
            st.counts = w.counts();
            let why = match sent {
                Ok(n) => {
                    let last = w.next_record() - 1;
                    st.records += last - st.last_record.max(st.holds);
                    (st.trying, st.objects, st.bytes, st.last_object, st.last_record) = (None, st.objects + 1, st.bytes + bytes.len() as u64, n, last);
                    if let Some(how_long) = trouble.worked(Instant::now()) {
                        eprintln!("magpie-server: the bucket takes writes again (it did not {how_long})");
                    }
                    return Ok(());
                }
                Err(Error::Unreachable(why)) if !plant("sink-gives-up") => why,
                Err(e) => return Err(e.to_string()),
            };
            if let Phase::Failed(why) = &st.phase {
                return Err(why.clone());
            }
            if let Some(line) = trouble.failed(Instant::now(), false, format!("magpie-server: writes wait for the bucket (they are sent again, and none is answered before): {why}")) {
                eprintln!("{line}");
            }
            st.trying = Some(why);
            drop(st);
            std::thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_secs(5));
            sent = w.retry();
        }
    }
}

impl LogSink for RowSink {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(SinkHolds::UpTo(self.lock().holds))
    }

    /// One linger after the start of the last object: the engine waits until then before it takes the records that wait, so
    /// the ones that come meanwhile go in the same object.
    fn ready_at(&self) -> Option<Instant> {
        self.lock().last_put.filter(|_| !plant("no-linger")).map(|at| at + self.linger)
    }

    fn keep(&self, _first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        let Some(mut w) = self.take(last).map_err(std::io::Error::other)? else { return Ok(()) };
        let mut done = Ok(());
        let mut part = Vec::with_capacity(MAX_OBJECT.min(records.bytes() as usize));
        for r in records.iter() {
            if !part.is_empty() && part.len() + r.len() > MAX_OBJECT {
                done = self.put(&mut w, &part);
                part.clear();
                if done.is_err() {
                    break;
                }
            }
            r.blocks().for_each(|b| part.extend_from_slice(b));
        }
        if plant("ack-before-put") {
            // The bug: the answer first, the object 300 ms later.
            self.lock().last_put = Some(Instant::now());
            *self.late.lock().unwrap() = Some(std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                let _ = w.append(&part);
                w
            }));
            return Ok(());
        }
        done = done.and_then(|()| self.put(&mut w, &part));
        if let Phase::Open(slot) = &mut self.lock().phase {
            *slot = Some(w);
        }
        done.map_err(|why| {
            self.fail(&why);
            std::io::Error::other(why)
        })
    }
}
