//! The thread next to the caller of a load (ANU-72, D751).
//!
//! In a load with pieces the caller was the slow side. It reads its input, and then it made the log record, the cuts of
//! the texts and the documents of each write, while the writer thread waited (F219). Here one thread does that work, and
//! the caller goes on to its next write. The thread starts with the first large write of a load and stays until the store
//! closes; a store with no pieces, and one that never takes a load, has none.
//!
//! - The order. From its first write on, everything that the callers send goes through this thread (`Front::tx`), so the
//!   writer thread gets it in the order of the calls. The caller takes the number of its write, under the lock of the log.
//! - What a caller was told. Every check that can refuse a write is made before the call returns. With a log the record is
//!   in the log then too. With none (`Durability::None`) nothing is promised before a commit: an error here fails the store,
//!   as one of the writer thread does, and that commit and every later call say so.
//! - The cuts. What repeats is known from the texts that were cut before (`Seen`), so they are cut in the order of the
//!   calls: while this thread has a write, the next one goes behind it, or waits until the thread has none (`Store::ahead`).
//! - The memory. A write counts in the queue (`Shared::queued`) from its call until the writer thread has it.
//! - Several callers at once make their documents themselves, side by side, as they did (`Store::add`).

use std::io::Write;

use super::*;

/// A write that has its number and no documents yet.
pub(super) struct Later {
    pub at: Appended,
    /// What it counts in the queue: with room for its cuts (`cuts_room`) until they are made.
    pub bytes: usize,
    pub replace: bool,
    pub spans: Vec<Span>,
    /// Of the spans in the record that the caller put in the log. None: a store with no log; the record is made here, for
    /// the spool.
    pub places: Option<Vec<Place>>,
    pub held: Held,
}

/// A write is in the hands of the thread, with so many bytes that it still writes to the spool. It ends where the write is
/// dropped: when it is made, when it fails, or with the queue that it is in.
pub(super) struct Held(Arc<Shared>, u64);

impl Held {
    pub fn new(shared: &Arc<Shared>, spool: u64) -> Held {
        shared.later.fetch_add(1, SeqCst);
        shared.unspooled.fetch_add(spool, Relaxed);
        Held(shared.clone(), spool)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // With the lock of the wait below, so that nobody misses the call between a look and a wait.
        let _queued = self.0.queued.lock().unwrap_or_else(|e| e.into_inner());
        self.0.unspooled.fetch_sub(self.1, Relaxed);
        self.0.later.fetch_sub(1, SeqCst);
        self.0.space.notify_all();
    }
}

/// Room for what the cuts of a write hold next to its texts (`CutText::side_bytes`), before they are made. A piece has a
/// quarter of `TARGET` bytes or more, and the list of the places can have room for twice as many; the 4 KB of each span
/// take the rest. (A piece that ends where an earlier text ended can be shorter: what a write then holds over this is
/// counted when it is made.)
pub(super) fn cuts_room(spans: &[Span]) -> usize {
    text_bytes(spans) / (crate::cut::TARGET / 4) * (2 * size_of::<(usize, u32)>() + size_of::<crate::cut::PieceId>())
}

/// How much may be in the queue with a write of so many bytes that goes to the thread: three of its size, or a quarter of
/// `Options::max_queued_bytes`. One is at the writer thread, one in work here and one is ready; more only wait in memory (the
/// queue filled up to its limit, F221).
pub(super) fn queue_limit(most: usize, bytes: usize) -> usize {
    (most / 4).max(bytes.saturating_mul(3))
}

/// Waits until the thread has no write, or the store has failed.
pub(super) fn wait_for_none(shared: &Shared) {
    let mut queued = shared.queued.lock().unwrap();
    while shared.later.load(SeqCst) > 0 && shared.failed.lock().unwrap().is_none() {
        queued = shared.space.wait(queued).unwrap();
    }
}

pub(super) struct Ahead {
    pub fields: Fields,
    pub seen: Arc<Seen>,
    pub refs: bool,
    pub keep: bool,
    pub wal: Arc<Mutex<Wal>>,
    pub shared: Arc<Shared>,
    /// `testing::FAIL_AHEAD`.
    pub fail: u32,
}

impl Ahead {
    /// Until the store closes (`Front::tx` is empty), or the writer thread has ended.
    pub fn run(mut self, rx: mpsc::Receiver<Msg>, to: mpsc::Sender<Msg>) {
        let _panicked = Panicked(self.shared.clone(), "the thread that prepares the writes of a load panicked");
        // (`&rx`: a panic marks the store as failed before the callers see that the queue has gone.)
        for msg in &rx {
            let msg = match msg {
                Msg::Later(w) => {
                    let bytes = w.bytes;
                    match self.make(w) {
                        Ok(op) => op,
                        Err(e) => {
                            self.shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());
                            *self.shared.queued.lock().unwrap() -= bytes;
                            self.shared.space.notify_all();
                            continue;
                        }
                    }
                }
                other => other,
            };
            if to.send(msg).is_err() {
                return;
            }
        }
    }

    fn make(&mut self, w: Later) -> Result<Msg> {
        // After an error nothing more is written: the numbers after it would hide the write that is not there.
        if let Some(why) = self.shared.failed.lock().unwrap().clone() {
            return Err(refuse(why));
        }
        match self.fail {
            0 => {}
            1 => return Err(refuse("testing::FAIL_AHEAD".into())),
            testing::PANIC_AHEAD => panic!("testing::PANIC_AHEAD"),
            testing::SLOW_AHEAD => std::thread::sleep(std::time::Duration::from_millis(500)),
            _ => self.fail -= 1,
        }
        let Later { mut at, bytes, replace, spans, places, held: _held } = w;
        let (places, marks) = match places {
            Some(places) => (places, self.seen.cut(&spans)),
            None => {
                let (record, marks) = record_next_to_cuts(&self.seen, &spans, || Wal::encode(&OpRef::Spans { replace, spans: &spans }, self.refs));
                let mut record = record?;
                let places = std::mem::take(&mut record.spans);
                let (file, num, from) = self.wal.lock().unwrap().spool_room(record.bytes.len() as u64)?;
                record.bytes.header()[8..16].copy_from_slice(&at.seq.to_le_bytes());
                record.bytes.blocks().try_for_each(|block| (&*file).write_all(block))?;
                (at.file, at.at) = (num, from);
                (places, marks)
            }
        };
        let (made, op) = prepare_spans_how(&self.fields, spans, replace, marks, places, self.keep, false)?;
        let mut queued = self.shared.queued.lock().unwrap();
        *queued = *queued + made - bytes; // the room for the cuts that they did not need goes back
        drop(queued);
        self.shared.space.notify_all();
        self.seen.ahead.fetch_add(1, Relaxed);
        Ok(Msg::Op { at, bytes: made, op })
    }
}
