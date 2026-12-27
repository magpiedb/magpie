//! The log row of a store: `<prefix>/cluster/wal/<20 digits>.log`, numbered objects with the records of the write log
//! (docs/S3.md "An answer after the bucket").
//!
//! The rules. Each one is a line of the argument "no answered write is lost":
//!
//! 1. Every object is made with `If-None-Match: *` at the number after the newest one. So only one writer can make
//!    number n, and nobody makes n + 1 before n is known to be there.
//! 2. A start has TWO fences. The CLOSE fence (`Row::close`) goes at the highest number of a list plus 1; when that number
//!    is taken, the object there is read and the next number is tried. It stops the writer before: that writer's next
//!    create is refused. Then the start reads the row DOWN from its fence to the object that covers its manifest, and
//!    checks it strictly (`wal::check_row`). The START fence (`Taker::start`) names the first record of the new writer.
//!    The caller makes it only when a manifest in the bucket holds every record below that number. So every jump of the
//!    row lies below a manifest. Only the close fence looks for its number: the start fence and every records object go at
//!    exactly this writer's last number plus 1, and another object there means "fenced".
//! 3. `Writer::append` says yes only when the object with its records is known to be in the row: the service answered
//!    with a plain success, or the object was READ BACK and holds exactly these bytes. After every other answer the object
//!    is read: these bytes: done; another object: fenced, for ever; nothing there: the create is sent again.
//! 4. A number is bound to its bytes when they are first sent: a retry sends THE SAME BYTES to the same number, because a
//!    create that was given up can still land later. While that is not known, nothing is answered.
//! 5. A FENCE IS NEVER DELETED. A create works again after a delete, so a deleted fence would let a paused old writer
//!    answer again. `Row::cleanup` deletes records objects only, and only below an object that covers the manifest.
//!
//! No rule reads a clock.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{StreamExt, TryStreamExt};
use object_store::path::Path as Key;
use object_store::{GetOptions, GetRange};

use crate::wal::{self, Head, Kind};
use crate::{plant, redact, wire, Bucket, S3Failure};

/// The folder of the row, under the prefix.
pub(crate) const FOLDER: &str = "cluster/wal";
/// How often `Row::put` makes one object, each time after a read that found nothing. (Each create is itself sent again
/// after a lost answer: `Bucket::create`.)
const TRIES: usize = 3;
/// Heads and objects read at once.
const PARALLEL: usize = 16;
/// The most heads that one cleanup reads from the bucket: after a restart, the objects of the writer before. The rest
/// waits for the next run (the lowest numbers go first).
const HEADS_PER_CLEANUP: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Another writer's object is at the number that this writer wanted. This writer must never answer a write again.
    Fenced { at: u64, by_epoch: u64 },
    /// No clear answer from the bucket after every try. Nothing is known: the caller answers nothing and tries again.
    Unreachable(String),
    /// An object of the row cannot be read, or the strict check refused the row (a hole, a gap in the records, a jump
    /// that is not below a manifest). Never passed over: the start stops.
    Damaged { n: u64, why: String },
    /// The caller gave bytes that are not whole records, or not the next records.
    Invalid(String),
    /// The local disk.
    Disk(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Fenced { at, by_epoch } => write!(f, "another writer (epoch {by_epoch}) has the store: log object {at} is its own"),
            Error::Unreachable(why) => write!(f, "no clear answer from the bucket: {why}"),
            Error::Damaged { n, why } => write!(f, "log object {n} in {FOLDER}/ of the bucket: {why}"),
            Error::Invalid(why) => write!(f, "not the next records of the log: {why}"),
            Error::Disk(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Error {}

/// What is at a number after `Row::put`.
enum Put {
    Mine,
    Other(Head),
}

/// What a writer's creates met, for the status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Creates that the service answered with a plain success.
    pub created: u64,
    /// Creates with another answer, where the read found this writer's own bytes.
    pub read_back: u64,
    /// Creates that were sent again after a read that found nothing.
    pub sent_again: u64,
}

/// The row of one store. A clone has the same memory. Its calls block the thread, as every call of `Bucket`.
#[derive(Clone)]
pub struct Row {
    bucket: Arc<Bucket>,
    /// The heads that this process made or read. An object of the row never changes. A number that the cleanup deleted
    /// is not here: when an object is there again (a create that was given up, and landed late), it is read again.
    known: Arc<Mutex<BTreeMap<u64, Head>>>,
}

/// A part of the row that passed the strict check: the objects from the one that covers the manifest (or object 1) up.
#[derive(Clone, Debug)]
pub struct Tail {
    pub objects: Vec<(u64, Head)>,
    /// The last record of the manifest that the part was read for.
    pub manifest_record: u64,
    /// The first record that is not in the manifest and not in these objects.
    pub next_record: u64,
}

impl Tail {
    /// The last record that the manifest or the row holds.
    pub fn last_record(&self) -> u64 {
        self.next_record - 1
    }

    /// The records objects that hold a record after `record`.
    fn after(&self, record: u64) -> impl Iterator<Item = &(u64, Head)> {
        self.objects.iter().filter(move |(_, h)| h.kind == Kind::Records && h.last_record > record)
    }
}

impl Row {
    pub fn new(bucket: &Arc<Bucket>) -> Row {
        Row { bucket: bucket.clone(), known: Arc::default() }
    }

    fn key(&self, n: u64) -> Key {
        self.bucket.key(&format!("{FOLDER}/{n:020}.log"))
    }

    /// The numbers of the row, lowest first. One list of the whole folder.
    pub fn numbers(&self) -> Result<Vec<u64>, Error> {
        let mut out = Vec::new();
        for o in self.bucket.list(FOLDER).map_err(|e| Error::Unreachable(e.to_string()))? {
            let name = o.key.rsplit('/').next().unwrap_or_default();
            match name.strip_suffix(".log").filter(|d| d.len() == 20 && d.bytes().all(|b| b.is_ascii_digit())).and_then(|d| d.parse().ok()) {
                Some(n) => out.push(n),
                // A later build wrote it: its records would be passed over in silence.
                None => return Err(Error::Damaged { n: 0, why: "an object whose name this build does not know".into() }),
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    /// The first `HEAD_BYTES` of object n, or all of it. None: the row has no object n.
    async fn get(&self, n: u64, whole: bool) -> Result<Option<Vec<u8>>, S3Failure> {
        let range = (!whole).then_some(GetRange::Bounded(0..wal::HEAD_BYTES));
        let got = async { self.bucket.s3().get_opts(&self.key(n), GetOptions { range, ..Default::default() }).await?.bytes().await };
        match wire::small(0, got).await {
            Ok(b) => Ok(Some(b.to_vec())),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(redact::s3("GET log", &e)),
        }
    }

    /// The heads of these objects, from memory or from the bucket. An object that is not there is not in the answer.
    pub(crate) fn heads(&self, numbers: &[u64]) -> Result<BTreeMap<u64, Head>, Error> {
        let mut out: BTreeMap<u64, Head> = {
            let known = self.known.lock().unwrap();
            numbers.iter().filter_map(|n| Some((*n, known.get(n)?.clone()))).collect()
        };
        let todo: Vec<u64> = numbers.iter().copied().filter(|n| !out.contains_key(n)).collect();
        let got: Vec<(u64, Option<Vec<u8>>)> = self
            .bucket
            .block(futures::stream::iter(todo.into_iter().map(|n| async move { Ok((n, self.get(n, false).await?)) })).buffer_unordered(PARALLEL).try_collect())
            .map_err(|e: S3Failure| Error::Unreachable(e.to_string()))?;
        for (n, raw) in got {
            let Some(raw) = raw else { continue };
            let (head, _) = wal::head(&raw).map_err(|why| Error::Damaged { n, why })?;
            self.known.lock().unwrap().insert(n, head.clone());
            out.insert(n, head);
        }
        Ok(out)
    }

    /// Makes object n with `body`, or finds out what is there (rules 3 and 4).
    fn put(&self, n: u64, body: &[u8], counts: &mut Counts) -> Result<Put, Error> {
        let mut why = String::new();
        for t in 0..TRIES {
            if t > 0 {
                counts.sent_again += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            match self.bucket.create("PUT log", &self.key(n), body.to_vec().into()) {
                Ok(true) => {
                    counts.created += 1;
                    let (head, _) = wal::head(body).map_err(Error::Invalid)?;
                    self.known.lock().unwrap().insert(n, head);
                    return Ok(Put::Mine);
                }
                Ok(false) if plant("taken-means-mine") => return Ok(Put::Mine),
                Err(_) if plant("trust-lost-answer") => return Ok(Put::Mine),
                Ok(false) => why = format!("number {n} was refused as taken, and nothing is there"),
                Err(e) => why = e.to_string(),
            }
            // Not a plain success: nothing is believed before the object is read.
            match self.bucket.block(self.get(n, true)) {
                Ok(Some(raw)) => {
                    let (head, _) = wal::decode(&raw).map_err(|why| Error::Damaged { n, why })?;
                    self.known.lock().unwrap().insert(n, head.clone());
                    if raw != body {
                        return Ok(Put::Other(head));
                    }
                    counts.read_back += 1;
                    return Ok(Put::Mine);
                }
                Ok(None) => {}
                Err(e) => return Err(Error::Unreachable(format!("{why}; {e}"))),
            }
        }
        Err(Error::Unreachable(why))
    }

    /// The close fence of a new writer, and the part of the row that it needs (rule 2).
    ///
    /// `epoch`: the writer epoch of the caller's manifest, which it made BEFORE this. `id`: the id of this start.
    /// `manifest_record`: the last record of that manifest.
    ///
    /// `first`: the bucket has no manifest yet. Every start then has epoch 1, so a start that ended after its close fence
    /// and before manifest 1 left a close fence with this epoch and another id. Such a fence is passed over: that start
    /// can never answer a write, because its start fence would go at its close fence plus 1, and every number up to this
    /// fence is taken for ever. Any other object of this epoch with another id is a live writer, and this start gives up.
    /// Of two first starts that both get past their fences only one can make manifest 1.
    pub fn close(&self, epoch: u64, id: &str, manifest_record: u64, first: bool) -> Result<(Taker, Tail), Error> {
        let newer = |h: &Head| {
            let dead_first = first && h.writer_epoch == epoch && h.kind == Kind::Close;
            !dead_first && (h.writer_epoch > epoch || (h.writer_epoch == epoch && h.writer_id != id))
        };
        let fenced = |at: u64, h: &Head| Err(Error::Fenced { at, by_epoch: h.writer_epoch });
        let mut counts = Counts::default();
        // The highest number of a list plus 1: the cleanup never deletes the highest number, and a fence stays for ever.
        // What the list does not show yet is found by the create itself.
        let listed = self.numbers()?.last().copied().unwrap_or(0);
        let mut n = listed + 1;
        let fence = wal::encode_close(epoch, id);
        while !plant("no-fence") {
            match self.put(n, &fence, &mut counts)? {
                Put::Mine => break,
                Put::Other(h) if newer(&h) => return fenced(n, &h),
                Put::Other(_) => n += 1,
            }
        }
        // The row above the new fence. A list that was old (a start that was paused after it) can put the fence into a
        // part of the row that the cleanup has emptied since, far below the newest writer. That writer's fences are never
        // deleted, so this second list shows them. Only fences of starts with a lower epoch may be above: they give up
        // when they read this fence.
        let above = |n: u64| -> Result<BTreeMap<u64, Head>, Error> { self.heads(&self.numbers()?.into_iter().filter(|m| *m > n).collect::<Vec<_>>()) };
        if let Some((at, h)) = above(n)?.iter().find(|(_, h)| h.writer_epoch >= epoch || h.kind == Kind::Records) {
            return fenced(*at, h);
        }
        let top = if plant("skip-late-read") { listed.min(n) } else { n - 1 };
        let tail = match self.read_down(top, manifest_record, newer) {
            // An object is not there. When a newer writer is above this fence, its cleanup took the object (its manifest
            // is newer than this one's): this start is fenced. Else the row is damaged.
            Err(e @ Error::Damaged { .. }) => match above(n)?.iter().find(|(_, h)| h.writer_epoch > epoch) {
                Some((at, h)) => return fenced(*at, h),
                None => return Err(e),
            },
            other => other?,
        };
        Ok((Taker { row: self.clone(), epoch, id: id.into(), fence: n, next_record: tail.next_record, counts }, tail))
    }

    /// The part of the row that a reader at `manifest_record` needs, strictly checked. For a reader that makes no fence:
    /// the row can grow while this runs.
    pub fn tail(&self, manifest_record: u64) -> Result<Tail, Error> {
        self.read_down(self.numbers()?.last().copied().unwrap_or(0), manifest_record, |_| false)
    }

    /// Reads the heads of the row down from object `top` to the object that covers the manifest (or to object 1), and
    /// checks them. An object that is not there on the way is damage: the cleanup never deletes above a covering object.
    /// `newer`: an object of a writer that came after the caller.
    fn read_down(&self, top: u64, manifest_record: u64, newer: impl Fn(&Head) -> bool) -> Result<Tail, Error> {
        let mut objects: Vec<(u64, Head)> = Vec::new();
        let mut n = top;
        'down: while n >= 1 {
            let part: Vec<u64> = (n.saturating_sub(PARALLEL as u64 - 1).max(1)..=n).rev().collect();
            let mut heads = self.heads(&part)?;
            for n in &part {
                let Some(head) = heads.remove(n) else {
                    if plant("no-row-check") {
                        continue;
                    }
                    return Err(Error::Damaged { n: *n, why: format!("it is not there, and the objects above it do not reach down to the newest manifest (record {manifest_record})") });
                };
                if newer(&head) {
                    return Err(Error::Fenced { at: *n, by_epoch: head.writer_epoch });
                }
                let covers = wal::covers(&head, manifest_record);
                objects.push((*n, head));
                if covers {
                    break 'down;
                }
            }
            n -= part.len() as u64;
        }
        objects.reverse();
        let next_record = match wal::check_row(&objects, manifest_record) {
            Ok(next) => next,
            Err(_) if plant("no-row-check") => objects.iter().map(|(_, h)| h.next_record).max().unwrap_or(0).max(manifest_record + 1),
            // A start fence above this manifest: a newer writer made it.
            Err(e) if e.newer => return Err(Error::Fenced { at: e.n, by_epoch: objects.iter().find(|o| o.0 == e.n).map_or(0, |o| o.1.writer_epoch) }),
            Err(e) => return Err(Error::Damaged { n: e.n, why: e.why }),
        };
        Ok(Tail { objects, manifest_record, next_record })
    }

    /// Downloads the records objects of `tail` that hold a record after `after` into the folder `to`, which it makes new:
    /// one file of the write log for each object, named by its first record. Each object is checked whole. Returns how
    /// many files. The next writable open of a store with these files in its `wal/` applies the records that its commit
    /// does not hold.
    pub fn download(&self, tail: &Tail, after: u64, to: &Path) -> Result<usize, Error> {
        let disk = |e: std::io::Error| Error::Disk(format!("{}: {e}", to.display()));
        match std::fs::remove_dir_all(to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(disk(e)),
            _ => std::fs::create_dir_all(to).map_err(disk)?,
        }
        let one = |(n, head): &(u64, Head)| {
            let (n, head) = (*n, head.clone());
            async move {
                let raw = self.get(n, true).await.map_err(|e| Error::Unreachable(e.to_string()))?;
                let raw = raw.ok_or_else(|| Error::Damaged { n, why: "it was deleted while it was read".into() })?;
                let (again, at) = wal::decode(&raw).map_err(|why| Error::Damaged { n, why })?;
                if again != head {
                    return Err(Error::Damaged { n, why: "it changed while it was read".into() });
                }
                let mut f = std::fs::File::create(to.join(format!("{:020}.log", head.first_record))).map_err(disk)?;
                std::io::Write::write_all(&mut f, &raw[at..]).map_err(disk)?;
                f.sync_all().map_err(disk)
            }
        };
        let done: Vec<()> = self.bucket.block(futures::stream::iter(tail.after(after).map(one)).buffered(PARALLEL / 2).try_collect())?;
        std::fs::File::open(to).and_then(|d| d.sync_all()).map_err(disk)?;
        Ok(done.len())
    }

    /// Deletes the records objects that nobody needs who starts from a manifest with record `covered`, or a later one.
    /// Returns how many.
    ///
    /// A fence is never deleted (rule 5). A records object goes only when `covered` holds its last record AND it lies below
    /// an object that covers that manifest: so the read down of a start always ends at an object, and the highest number
    /// stays.
    ///
    /// It lists the WHOLE folder at each run: a create that was given up can land after its number was deleted, and make
    /// the same object again. A list from the last place on would never see it, and the text of a deleted trace would stay
    /// in the bucket.
    pub fn cleanup(&self, covered: u64) -> Result<usize, Error> {
        let mut numbers = self.numbers()?;
        let known: Vec<u64> = self.known.lock().unwrap().keys().copied().collect();
        let mut unknown: Vec<u64> = numbers.iter().copied().filter(|n| known.binary_search(n).is_err()).collect();
        let too_many = unknown.split_off(unknown.len().min(HEADS_PER_CLEANUP));
        numbers.retain(|n| too_many.binary_search(n).is_err());
        let heads = self.heads(&numbers)?;
        let by_age = plant("cleanup-by-age"); // every records object but the highest, whatever a manifest holds
        let cover = heads.iter().rev().find(|(_, h)| wal::covers(h, covered) || by_age).map_or(0, |(n, _)| *n);
        let needless = |h: &Head| match h.kind {
            Kind::Records => h.last_record <= covered || by_age,
            Kind::Close | Kind::Start => plant("cleanup-deletes-fences"),
        };
        let gone: Vec<u64> = heads.range(..cover).filter(|(_, h)| needless(h)).map(|(n, _)| *n).collect();
        self.bucket.delete(&gone.iter().map(|n| format!("{FOLDER}/{n:020}.log")).collect::<Vec<_>>()).map_err(|e| Error::Unreachable(e.to_string()))?;
        let mut known = self.known.lock().unwrap();
        for n in &gone {
            let head = known.remove(n);
            if let (true, Some(h)) = (plant("cleanup-never-again"), head) {
                known.insert(*n, Head { kind: Kind::Close, ..h }); // the bug: this number is never looked at again
            }
        }
        Ok(gone.len())
    }
}

/// A new writer between its two fences: the writer before it is stopped, and this one does not write yet.
pub struct Taker {
    row: Row,
    epoch: u64,
    id: String,
    fence: u64,
    next_record: u64,
    counts: Counts,
}

impl Taker {
    /// The start fence: "the records go on from `held + 1`". `held`: the last record of a manifest that THE CALLER KNOWS to
    /// be in the bucket, or the last record of the row and of its newest manifest.
    ///
    /// It goes at exactly the close fence's number plus 1, with no list and no walk. When that number holds another
    /// object, a later start has closed the row above this one: this start is fenced and stops. (With a walk: B closes at
    /// f, C closes at f + 1, B puts its start fence at f + 2 and answers writes whose numbers C's start fence names again:
    /// lost.)
    pub fn start(mut self, held: u64) -> Result<Writer, Error> {
        if held + 1 < self.next_record {
            return Err(Error::Invalid(format!("a start after record {held}; the row holds the records up to {}", self.next_record - 1)));
        }
        let (mut n, next_record) = (self.fence + 1, held + 1);
        if plant("start-fence-at-list") {
            n = self.row.numbers()?.last().copied().unwrap_or(0) + 1;
        }
        if !plant("no-start-fence") {
            match self.row.put(n, &wal::encode_start(self.epoch, &self.id, next_record), &mut self.counts)? {
                Put::Mine => n += 1,
                Put::Other(h) => return Err(Error::Fenced { at: n, by_epoch: h.writer_epoch }),
            }
        }
        Ok(Writer { row: self.row, epoch: self.epoch, id: self.id, next_n: n, next_record, pending: None, dead: None, counts: self.counts })
    }
}

/// A writer that holds the row, from its start fence until it is fenced. One `append` at a time.
pub struct Writer {
    row: Row,
    epoch: u64,
    id: String,
    next_n: u64,
    next_record: u64,
    /// The object that was sent to `next_n` while it is not known whether it is there (rule 4), and its last record.
    pending: Option<(Vec<u8>, u64)>,
    dead: Option<Error>,
    counts: Counts,
}

impl Writer {
    /// The number of the next record that `append` takes.
    pub fn next_record(&self) -> u64 {
        self.next_record
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Puts whole records of the engine's log (the next numbers, no gap) into the row as one object.
    ///
    /// - `Ok(n)`: they are in the row, in object n, and so is every record before them: the caller may answer their writes.
    /// - `Fenced`: another writer has the row. Nothing that was not in the row may be answered, now or later.
    /// - `Unreachable`: not known. The bytes are bound to their number: call `retry` until it says something else.
    pub fn append(&mut self, records: &[u8]) -> Result<u64, Error> {
        if let Some(e) = &self.dead {
            return Err(e.clone());
        }
        if self.pending.is_some() {
            return Err(Error::Invalid("the records before these are not in the row yet".into()));
        }
        let (first, last) = wal::records(records).map_err(Error::Invalid)?;
        if first != self.next_record {
            return Err(Error::Invalid(format!("record {first}; the next record of the row is {}", self.next_record)));
        }
        self.pending = Some((wal::encode_records(self.epoch, &self.id, records).map_err(Error::Invalid)?, last));
        self.retry()
    }

    /// Sends the records of the last `append` again: the same bytes to the same number.
    pub fn retry(&mut self) -> Result<u64, Error> {
        if let Some(e) = &self.dead {
            return Err(e.clone());
        }
        let Some((body, last)) = self.pending.take() else { return Err(Error::Invalid("no record waits".into())) };
        let mut n = self.next_n;
        loop {
            match self.row.put(n, &body, &mut self.counts) {
                Ok(Put::Mine) => break,
                Ok(Put::Other(_)) if plant("skip-fence-check") => n += 1,
                Ok(Put::Other(h)) => {
                    let e = Error::Fenced { at: n, by_epoch: h.writer_epoch };
                    self.dead = Some(e.clone());
                    return Err(e);
                }
                Err(e) => {
                    self.pending = Some((body, last));
                    if plant("retry-takes-a-new-number") {
                        self.next_n = n + 1;
                    }
                    return Err(e);
                }
            }
        }
        (self.next_n, self.next_record) = (n + 1, last + 1);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fault, Faulty};
    use crate::wal::tests::record;
    use object_store::{ObjectMeta, ObjectStore, ObjectStoreExt, PutOptions};

    fn row() -> (Row, Arc<Faulty>) {
        let (s3, bucket) = Faulty::bucket();
        (Row::new(&bucket), s3)
    }

    /// The row as another process sees it: nothing in its memory.
    fn fresh(row: &Row) -> Row {
        Row::new(&row.bucket)
    }

    fn recs(from: u64, n: u64) -> Vec<u8> {
        (from..from + n).flat_map(|s| record(s, format!("{{\"r\":{s}}}").as_bytes())).collect()
    }

    /// Both fences of a start whose store holds everything that its tail ends at.
    fn begin(row: &Row, epoch: u64, id: &str, manifest: u64) -> (Writer, Tail) {
        let (taker, tail) = fresh(row).close(epoch, id, manifest, false).unwrap();
        let held = tail.last_record();
        (taker.start(held).unwrap(), tail)
    }

    fn numbers_of(tail: &Tail) -> Vec<u64> {
        tail.objects.iter().map(|o| o.0).collect()
    }

    fn put_raw(s3: &Faulty, n: u64, bytes: Vec<u8>) {
        futures::executor::block_on(s3.inner.put_opts(&Key::from(format!("{FOLDER}/{n:020}.log")), bytes.into(), PutOptions::default())).unwrap();
    }

    fn delete_raw(s3: &Faulty, n: u64) {
        futures::executor::block_on(s3.inner.delete(&Key::from(format!("{FOLDER}/{n:020}.log")))).unwrap();
    }

    fn raw(s3: &Faulty, n: u64) -> Vec<u8> {
        s3.bytes(&format!("{FOLDER}/{n:020}.log")).unwrap()
    }

    fn fenced(at: u64, by_epoch: u64) -> Option<Error> {
        Some(Error::Fenced { at, by_epoch })
    }

    #[test]
    fn a_new_writer_fences_the_old_one_and_reads_all_it_answered() {
        let (row, _) = row();
        let (mut a, tail) = begin(&row, 1, "a", 0);
        assert!(tail.objects.is_empty() && (a.next_n, a.next_record()) == (3, 1));
        assert_eq!(a.append(&recs(1, 3)), Ok(3));
        assert_eq!(a.append(&recs(4, 1)), Ok(4));
        // Not the next records: refused before a request.
        assert!(matches!(a.append(&recs(9, 1)), Err(Error::Invalid(_))));
        let (b, tail) = fresh(&row).close(2, "b", 0, false).unwrap();
        assert_eq!((b.fence, numbers_of(&tail), tail.next_record), (5, vec![3, 4], 5), "read down to the object that covers the manifest");
        // The old writer's next create is refused already, before the new one has started: it is fenced, for ever.
        assert_eq!(a.append(&recs(5, 1)).err(), fenced(5, 2));
        assert_eq!(a.append(&recs(5, 1)).err(), fenced(5, 2));
        // A start after a manifest that does not hold the tail is refused.
        let (b2, _) = fresh(&row).close(3, "b2", 0, false).unwrap();
        assert!(matches!(b2.start(3), Err(Error::Invalid(_))));
        // The start fence goes at the close fence plus 1 and nowhere else: another start's fence is there.
        assert_eq!(b.start(4).err(), fenced(6, 3));
        let (mut c, tail) = begin(&row, 4, "c", 0);
        assert_eq!((c.next_n, numbers_of(&tail)), (9, vec![3, 4, 5, 6]));
        assert_eq!(c.append(&recs(5, 2)), Ok(9));
        assert_eq!(row.numbers().unwrap(), (1..=9).collect::<Vec<_>>());
        // With a manifest that holds record 4, the newest records object covers it.
        assert_eq!(numbers_of(&row.tail(4).unwrap()), [9]);
        assert_eq!(numbers_of(&row.tail(0).unwrap()), (3..=9).collect::<Vec<_>>());
        // A start with an older epoch than an object of the row gives up.
        assert_eq!(fresh(&row).close(1, "old", 0, false).err(), fenced(9, 4));
    }

    /// A first start (no manifest yet, so every start has epoch 1) that ended after its close fence does not lock the
    /// row: the next first start passes over its fence, and the dead one can never start.
    #[test]
    fn a_first_start_passes_over_the_close_fence_of_a_dead_first_start() {
        let (row, _) = row();
        let (dead, _) = fresh(&row).close(1, "dead", 0, true).unwrap(); // 1
        assert_eq!(fresh(&row).close(1, "not first", 0, false).err(), fenced(1, 1)); // 2
        let (next, tail) = fresh(&row).close(1, "next", 0, true).unwrap(); // 3
        assert_eq!((numbers_of(&tail), tail.next_record), (vec![1, 2], 1));
        let mut w = next.start(0).unwrap(); // 4
        assert_eq!(w.append(&recs(1, 2)), Ok(5));
        assert_eq!(dead.start(0).err(), fenced(2, 1));
        // A start fence or records of the same epoch are a live writer: a first start gives up.
        assert_eq!(fresh(&row).close(1, "late", 0, true).err(), fenced(5, 1));
        assert!(fresh(&row).tail(0).is_ok(), "the row is good for the next start");
    }

    /// The read back: only the same bytes are this writer's object, never the id alone.
    #[test]
    fn an_object_with_the_own_id_and_other_bytes_is_a_fence() {
        let (row, s3) = row();
        let (mut a, _) = begin(&row, 1, "a", 0);
        a.append(&recs(1, 1)).unwrap(); // 3
        put_raw(&s3, 4, wal::encode_records(1, "a", &recs(2, 2)).unwrap());
        assert_eq!(a.append(&recs(2, 1)).err(), fenced(4, 1));
        assert!(matches!(a.append(&recs(3, 1)), Err(Error::Fenced { .. })), "fenced is for ever");
        let (b, _) = fresh(&row).close(2, "b", 0, false).unwrap(); // 5
        put_raw(&s3, 6, wal::encode_start(2, "b", 9));
        assert_eq!(b.start(3).err(), fenced(6, 2));
    }

    /// Two starts between their fences at the same time: only the one with the later close fence can start.
    #[test]
    fn of_two_starts_only_the_later_close_fence_goes_on() {
        for (first, second) in [(2, 3), (3, 2)] {
            let (row, _) = row();
            let (mut a, _) = begin(&row, 1, "a", 0);
            a.append(&recs(1, 2)).unwrap(); // 3
            let (b, _) = fresh(&row).close(first, "b", 0, false).unwrap(); // 4
            let c = fresh(&row).close(second, "c", 0, false); // 5
            assert_eq!(b.start(2).err(), fenced(5, second), "the earlier start put a start fence");
            match c {
                // The later start has the newer claim: it goes on, and its records follow the row.
                Ok((c, tail)) => {
                    assert!(second > first);
                    assert_eq!(tail.next_record, 3);
                    assert_eq!(c.start(2).unwrap().append(&recs(3, 1)), Ok(7));
                }
                // The later start has the older claim: it reads the newer close fence and gives up.
                Err(e) => assert_eq!((second < first, Some(e)), (true, fenced(4, 3))),
            }
            assert!(fresh(&row).tail(0).is_ok(), "the row is good for the next start");
        }
    }

    /// The list of a new writer does not show the last object of the old one: the create of the fence finds it.
    #[test]
    fn an_object_that_lands_before_the_fence_is_in_the_tail() {
        let (row, s3) = row();
        let (mut a, _) = begin(&row, 1, "a", 0);
        a.append(&recs(1, 1)).unwrap(); // 3
        let old = listed(&s3);
        a.append(&recs(2, 2)).unwrap(); // 4
        *s3.old_list.lock().unwrap() = Some(old);
        let (b, tail) = fresh(&row).close(2, "b", 0, false).unwrap();
        assert_eq!((b.fence, numbers_of(&tail), tail.next_record), (5, vec![3, 4], 4));
    }

    fn listed(s3: &Faulty) -> Vec<ObjectMeta> {
        futures::executor::block_on(s3.inner.list(None).try_collect()).unwrap()
    }

    #[test]
    fn a_hole_or_a_damaged_object_above_the_manifest_stops_the_start() {
        let (row, s3) = row();
        let dir = std::env::temp_dir().join(format!("magpie-row-{}", std::process::id()));
        let (mut a, _) = begin(&row, 1, "a", 0);
        for r in 1..=3 {
            a.append(&recs(r, 1)).unwrap(); // 3, 4, 5
        }
        delete_raw(&s3, 4);
        for manifest in [0, 1] {
            assert!(matches!(fresh(&row).close(2, "b", manifest, false), Err(Error::Damaged { n: 4, .. })));
        }
        assert!(matches!(fresh(&row).tail(1), Err(Error::Damaged { n: 4, .. })));
        // Below the manifest the object is not needed.
        let (_, tail) = fresh(&row).close(2, "b", 2, false).unwrap();
        assert_eq!(numbers_of(&tail), [5, 6, 7], "object 5 and the close fences of the two starts that stopped");
        assert_eq!(row.download(&tail, 2, &dir), Ok(1));
        assert_eq!(std::fs::read(dir.join("00000000000000000003.log")).unwrap(), recs(3, 1));
        assert_eq!(row.download(&tail, 3, &dir), Ok(0));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "a file of the download before stayed");
        // One changed bit of a record: the head is whole, and the download sees it.
        let mut bytes = raw(&s3, 5);
        let at = bytes.len() - 2;
        bytes[at] ^= 1;
        put_raw(&s3, 5, bytes);
        assert!(matches!(row.download(&tail, 2, &dir), Err(Error::Damaged { n: 5, .. })));
        // An object whose name this build does not know is never passed over.
        futures::executor::block_on(s3.inner.put_opts(&Key::from(format!("{FOLDER}/7.log2")), "x".into(), PutOptions::default())).unwrap();
        assert!(matches!(row.numbers(), Err(Error::Damaged { .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An old writer sleeps with records ready, a new one takes the store and writes, the cleanup runs, the old one wakes.
    #[test]
    fn the_cleanup_keeps_every_fence_and_a_woken_writer_is_refused() {
        let (row, _) = row();
        let (mut a, _) = begin(&row, 1, "a", 0);
        for r in 1..=3 {
            a.append(&recs(r, 1)).unwrap(); // objects 3, 4, 5
        }
        let (b, tail) = fresh(&row).close(2, "b", 3, false).unwrap();
        assert_eq!((b.fence, numbers_of(&tail)), (6, vec![5]));
        let mut b = b.start(3).unwrap(); // object 7
        b.append(&recs(4, 1)).unwrap(); // 8
        b.append(&recs(5, 1)).unwrap(); // 9
        // A manifest holds record 4: objects 3, 4, 5 and 8 are not needed. 9 covers it and stays.
        assert_eq!(b.row.cleanup(4), Ok(4));
        assert_eq!(row.numbers().unwrap(), [1, 2, 6, 7, 9], "the fences 1, 2, 6, 7 stay");
        assert_eq!(b.row.cleanup(5), Ok(0), "the highest object is never deleted");
        // The old writer wakes: its number is the close fence of b, still there.
        assert_eq!(a.append(&recs(4, 1)).err(), fenced(6, 2));
        // A new writer at the newest manifest starts from what is left.
        let (c, tail) = fresh(&row).close(3, "c", 5, false).unwrap();
        assert_eq!((c.fence, numbers_of(&tail), tail.next_record), (10, vec![9], 6));
        // A reader at a manifest that is older than the cleanup's gets an error, never a part of the records.
        assert!(matches!(fresh(&row).tail(3), Err(Error::Damaged { n: 8, .. })));
    }

    /// A start whose list is old makes its close fence in a part of the row that the cleanup emptied. It must see the
    /// newer writer above it and give up.
    #[test]
    fn a_start_with_an_old_list_gives_up_in_a_cleaned_part() {
        let (row, s3) = row();
        let (mut a, _) = begin(&row, 1, "a", 0);
        a.append(&recs(1, 1)).unwrap(); // 3
        let old = listed(&s3);
        a.append(&recs(2, 1)).unwrap(); // 4
        a.append(&recs(3, 1)).unwrap(); // 5
        let (mut b, _) = begin(&row, 3, "b", 3); // 6, 7
        b.append(&recs(4, 1)).unwrap(); // 8
        assert_eq!(fresh(&row).cleanup(4), Ok(3));
        *s3.old_list.lock().unwrap() = Some(old);
        assert_eq!(fresh(&row).close(2, "late", 0, false).err(), fenced(6, 3));
        assert_eq!(wal::decode(&raw(&s3, 4)).unwrap().0.kind, Kind::Close, "the late fence is in the cleaned part");
        // The row is still good for the next writer.
        assert_eq!(numbers_of(&fresh(&row).close(4, "c", 4, false).unwrap().1), [8]);
    }

    /// Each answer that is not a plain success, on each of the three creates of a start and a write.
    #[test]
    fn an_answer_that_is_not_a_plain_success_is_read_back() {
        use Fault::*;
        for fault in [DoneThenError, DoneThenLost, DoneThenTaken, NotDone, Conflict] {
            for at in 0..3 {
                let (row, s3) = row();
                let mut script = vec![None; 3];
                script[at] = Some(fault);
                *s3.creates.lock().unwrap() = script.into();
                let (mut w, _) = begin(&row, 1, "a", 0);
                assert_eq!(w.append(&recs(1, 2)), Ok(3), "{fault:?} on create {at}");
                let want = match fault {
                    DoneThenError | DoneThenLost | DoneThenTaken => (2, 1, 0),
                    NotDone => (3, 0, 1),
                    Conflict => (3, 0, 0), // `Bucket::create` sends it again by itself
                };
                let c = w.counts();
                assert_eq!((c.created, c.read_back, c.sent_again), want, "{fault:?} on create {at}");
                assert_eq!(row.numbers().unwrap(), [1, 2, 3]);
                assert_eq!(fresh(&row).tail(0).unwrap().next_record, 3);
            }
        }
    }

    #[test]
    fn a_retry_sends_the_same_bytes_at_the_same_number() {
        let (row, s3) = row();
        let (mut w, _) = begin(&row, 1, "a", 0);
        let away = || *s3.creates.lock().unwrap() = vec![Some(Fault::NotDone); TRIES].into();
        away();
        assert!(matches!(w.append(&recs(1, 2)), Err(Error::Unreachable(_))));
        assert_eq!(row.numbers().unwrap(), [1, 2]);
        // No other records before these are in the row.
        assert!(matches!(w.append(&recs(1, 3)), Err(Error::Invalid(_))));
        // The create that was given up lands now: the retry finds its own bytes.
        put_raw(&s3, 3, wal::encode_records(1, "a", &recs(1, 2)).unwrap());
        assert_eq!((w.retry(), w.next_record()), (Ok(3), 3));
        assert!(matches!(w.retry(), Err(Error::Invalid(_))), "no record waits");
        assert_eq!(w.append(&recs(3, 1)), Ok(4));
        // Another writer's fence at the number of records that wait: fenced, and they are never answered.
        away();
        assert!(matches!(w.append(&recs(4, 1)), Err(Error::Unreachable(_))));
        let (b, tail) = fresh(&row).close(2, "b", 0, false).unwrap();
        assert_eq!((b.fence, tail.next_record), (5, 4));
        assert_eq!(w.retry().err(), fenced(5, 2));
        assert_eq!(w.append(&recs(4, 1)).err(), fenced(5, 2));
    }

    /// A records object that lands again after the cleanup deleted it (a create that was given up) is deleted again, by
    /// the same writer and by a new one: it can hold the text of a deleted trace.
    #[test]
    fn a_records_object_that_comes_back_is_deleted_again() {
        let (row, s3) = row();
        let (mut a, _) = begin(&row, 1, "a", 0);
        for r in 1..=4 {
            a.append(&recs(r, 1)).unwrap(); // objects 3, 4, 5, 6
        }
        let four = raw(&s3, 4);
        // A manifest holds record 3: object 6 (record 4) covers it; 3, 4 and 5 go.
        assert_eq!(a.row.cleanup(3), Ok(3));
        assert_eq!(row.numbers().unwrap(), [1, 2, 6]);
        put_raw(&s3, 4, four.clone());
        assert_eq!(a.row.cleanup(3), Ok(1), "the same writer deletes it again");
        put_raw(&s3, 4, four);
        assert_eq!(fresh(&row).cleanup(3), Ok(1));
        assert_eq!(row.numbers().unwrap(), [1, 2, 6], "the fences and the covering object stay");
        // The newest records object stays, whatever a manifest holds: the next start reads down to it.
        assert_eq!((fresh(&row).cleanup(4), row.numbers().unwrap()), (Ok(0), vec![1, 2, 6]));
    }
}
