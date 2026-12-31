//! The packs of a store (ANU-157, gate 3 of docs/pack-design.md section 13: reading documents).
//!
//! `pack/` is one pack FILE: its reader, its writer, its check. This file is what a STORE has of them:
//!
//! - `Named`: one pack as the commit payload of the span index names it (section 4).
//! - `Set`: the packs of one snapshot, each open as a file (section 7.1). A snapshot is a searcher and its `Set`, and
//!   the two change in one step (`store::Snapshot`).
//! - `Set::texts`: the two texts of a row, for `owners::Texts` (section 7.2).
//! - `Unpacked`: "and the document has no `pk_row`", for a delete of the span index (6.2, step 8).
//! - `rule`: rule I4 of 6.2, for tests and for a later check tool.
//!
//! The two columns (`pk_pack`, `pk_row`) and a payload with packs are in the format from 15 on (the format step of
//! gate 10). A store that never made a pack names none in its payload, and nothing here reads a file. A segment that
//! a store of format 14 wrote has neither column (the step from 14 is a relink): read them with `column`, never with
//! `fast_fields().u64(..)`. The facts for a builder: docs/agent-pack-docs.md.
//!
//! A lost or a damaged pack is an ERROR, never an empty text (section 0, rule 5).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tantivy::columnar::Column;
use tantivy::directory::error::OpenReadError;
use tantivy::directory::{Directory, FileHandle};
use tantivy::query::{EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{DocId, DocSet, Score, SegmentReader, TantivyDocument, Term, TERMINATED};

use crate::pack::format::{Footer, BLOCKS, DIRECTORY, KEY_PAGES, MAX_FOOTER, START, TAIL, WORD_PAGES};
use crate::pack::read::{Pack, Source, Unpacked as Unpack};
use crate::pack::util::Fault;
use crate::span::{f, Fields};
use crate::{Error, Result};

/// The search of a store with packs (gate 6b): the glue between a snapshot and `pack::search`.
mod ask;
/// The memory of the packs of the process (gate 7, 8.6).
pub(crate) mod account;
pub use account::{State as MemoryState, FLOOR as MEMORY_FLOOR, LIMIT as MEMORY_LIMIT, NAMES as MEMORY_NAMES};
pub(crate) use ask::{fact_key, forget_segments, joined, limit_error, At, Joined, Kept as KeptSegments, PackRows};
pub use ask::{FIRST_GROUP, LARGEST_GROUP, MAX_HELPERS, SEARCH_NAMES, SETS as SEARCH_SETS, TOP_MOST};
pub(crate) use ask::{FACTS as SEARCH_FACTS, LATER as SEARCH_LATER, ORDER as SEARCH_ORDER, PLANT as SEARCH_PLANT, SEARCHED, THREADS as SEARCH_THREADS};
pub use ask::LATER_NAMES as SEARCH_LATER_NAMES;

/// The folder of the pack files, in the folder of the span index.
pub(crate) const DIR: &str = "packs";

/// One pack, as the commit payload of the span index names it (section 4). Every later commit carries the list on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub id: u64,
    pub generation: u32,
    /// The name of the file in `packs/`: `<id>-<generation>-<16 hex digits>.pack`. Never a path (D-pack-3-4).
    pub file: String,
    /// Bytes of the file.
    pub len: u64,
    /// The checksum of its footer, as its tail has it.
    pub crc: u32,
    /// Rows that this generation holds EMPTY because no live document named them when it was made (design 3.14, gate
    /// 8). They are not "dead" any more: the rows of a pack less its live rows less these are the dead rows that
    /// still hold a text. 0, and left out, in a generation 0.
    #[serde(default, skip_serializing_if = "no_row")]
    pub emptied: u32,
}

fn no_row(n: &u32) -> bool {
    *n == 0
}

impl Named {
    /// The name has the one form of section 4, with this id and generation. A name comes from a file of the store and
    /// is joined onto a folder: nothing else passes.
    pub(crate) fn check(&self) -> Result<()> {
        let hex = self.file.strip_prefix(&format!("{}-{}-", self.id, self.generation)).and_then(|rest| rest.strip_suffix(".pack"));
        if hex.is_some_and(|h| h.len() == 16 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))) {
            return Ok(());
        }
        Err(wrong(format!("the commit names the pack {} generation {} with the file name {:?}, which is not of the form <id>-<generation>-<16 hex digits>.pack", self.id, self.generation, self.file)))
    }

    /// Where the file is, from the folder of the span index.
    pub(crate) fn path(&self) -> PathBuf {
        Path::new(DIR).join(&self.file)
    }
}

/// A new file name for a pack: never used twice (memory maps are kept by name).
pub(crate) fn file_name(id: u64, generation: u32) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    format!("{id}-{generation}-{:016x}.pack", h.finish())
}

fn wrong(what: String) -> Error {
    Error::Io(io::Error::new(io::ErrorKind::InvalidData, format!("the store is damaged: {what}")))
}

/// The bytes of a pack file through the folder of the engine (a map, a bucket, a test folder: section 7.1).
struct Handle(Arc<dyn FileHandle>);

impl Source for Handle {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read(&self, at: u64, to: &mut [u8]) -> io::Result<()> {
        let short = || io::Error::new(io::ErrorKind::UnexpectedEof, "a read after the end of a pack file");
        let from = usize::try_from(at).map_err(|_| short())?;
        let end = from.checked_add(to.len()).filter(|end| *end <= self.0.len()).ok_or_else(short)?;
        let bytes = self.0.read_bytes(from..end)?;
        // A folder can give fewer bytes than asked with no error (a cut file of a disk cache): never a part of a text.
        if bytes.len() != to.len() {
            return Err(short());
        }
        to.copy_from_slice(&bytes);
        Ok(())
    }
}

/// What the readers of the packs of a store did: `testing::pack_counts`, `COUNT_NAMES`.
/// After those four: the plain bytes of the frames that were unpacked (`testing::pack_unpacked_bytes`).
pub(crate) type Counts = Arc<[AtomicU64; 5]>;
pub const COUNT_NAMES: [&str; 4] = ["packs opened (start text, directory, tables)", "frames unpacked", "rows read", "bytes of texts given"];

thread_local! {
    /// `testing::FRAMES_OPENED`. When Some: each frame that a reader on this thread unpacks goes into it, as (pack,
    /// frame, plain bytes). So a test sees a frame that was unpacked twice.
    pub static FRAMES_OPENED: std::cell::RefCell<Option<Vec<(u64, usize, usize)>>> = const { std::cell::RefCell::new(None) };
}

/// Bytes that the reader of a pack holds next to what `Pack::memory` counts (`Open::read`).
const READER_MORE: usize = 4 << 10;

/// One pack of a snapshot: its file, open, and its reader, made at the first read (D-pack-3-6). The reader is
/// memory of the account of the process (gate 7, `account.rs`): it goes when room is needed and nobody uses it, and
/// the next read makes it again.
pub(crate) struct Open {
    pub named: Named,
    file: Arc<dyn FileHandle>,
    slot: Mutex<Slot>,
    /// `footer_facts`.
    facts: OnceLock<(u64, bool)>,
    /// The start text was read once with no fault (3.11: a damaged one is found at the first open).
    start_seen: AtomicBool,
}

#[derive(Default)]
struct Slot {
    held: Option<Arc<Held>>,
    /// The tick of its last use in the list of the account.
    tick: u64,
    /// The start text, apart from the reader: it goes first when room is needed.
    start: Option<Arc<Start>>,
    start_tick: u64,
}

/// The start text of a pack, and the bytes of the account that pay for it.
pub(crate) struct Start {
    pub text: Vec<u8>,
    _lease: account::Lease,
}
/// Start texts read since the process began (`testing::pack_starts_read`).
pub(crate) static STARTS_READ: AtomicU64 = AtomicU64::new(0);

/// The reader of a pack and the bytes of the account that pay for it. The reader is freed before its bytes are given
/// back (the order of the fields).
pub(crate) struct Held {
    pack: Pack,
    _lease: account::Lease,
}

/// An open pack in the hands of one user. While it lives, the pack does not leave memory. A pack that had no room
/// in the wide part of the account was opened in the lane: then this holds the lane too, and nobody else gets the
/// reader.
pub(crate) struct Loaded {
    held: Arc<Held>,
    _lane: Option<account::Lane>,
}

impl std::ops::Deref for Loaded {
    type Target = Pack;
    fn deref(&self) -> &Pack {
        &self.held.pack
    }
}

impl Open {
    fn damaged(&self, what: impl std::fmt::Display) -> Error {
        wrong(format!("pack file {DIR}/{}: {what}", self.named.file))
    }

    /// A fault of the reader of gate 1: a wrong file is damage of the store, a folder that could not give its bytes
    /// stays an error of the folder.
    fn fault(&self, e: Fault) -> Error {
        match e {
            Fault::Io(e) => Error::Io(io::Error::new(e.kind(), format!("pack file {DIR}/{}: {e}", self.named.file))),
            other => self.damaged(other),
        }
    }

    /// The rows of the pack, and "its words are of an older tokenizer" (3.12), from its footer alone: one small read
    /// of the end of the file, kept. For the rule that says which packs are made again (gate 8): it must not load
    /// the start text and the tables of every pack of a store.
    pub(crate) fn footer_facts(&self) -> Result<(u64, bool)> {
        if let Some(facts) = self.facts.get() {
            return Ok(*facts);
        }
        let src = Handle(self.file.clone());
        let foot = crate::pack::format::Footer::read(self.named.len, |at, n| {
            let mut bytes = vec![0; n];
            src.read(at, &mut bytes)?;
            Ok(bytes)
        })
        .map_err(|e| self.fault(e))?;
        if (foot.id, foot.generation) != (self.named.id, self.named.generation) {
            return Err(self.damaged(format!("its footer says pack {} generation {}", foot.id, foot.generation)));
        }
        Ok(*self.facts.get_or_init(|| (u64::from(foot.rows), foot.old_words())))
    }

    /// The reader of the file, with no start text (`Open::start`). The first call compares the footer with the commit
    /// (D-pack-3-7) and reads the directory and the tables, and the start text to find a fault in it. An error is not
    /// kept: the next call reads again.
    ///
    /// The bytes of the reader are reserved in the account of the process before they are read (`open_bound`). With
    /// no room the reader is made in the lane, for this caller alone, and it goes with the `Loaded`.
    pub(crate) fn pack(self: &Arc<Self>, counts: &Counts) -> Result<Loaded> {
        let acct = account::account();
        let _phase = crate::piece_memory::enter(crate::piece_memory::Phase::Packs);
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = &slot.held {
            let held = held.clone();
            acct.used(self, true, &mut slot.tick);
            return Ok(Loaded { held, _lane: None });
        }
        let need = self.open_bound()?;
        if let Some(lease) = acct.take(need) {
            // In the lane the bytes can be of the floor: such a reader is for this caller alone.
            let keep = !lease.of_floor();
            let held = Arc::new(self.read(lease, counts)?);
            if keep {
                slot.held = Some(held.clone());
                acct.used(self, true, &mut slot.tick);
            } else {
                acct.count(account::OPENED_NARROW);
            }
            return Ok(Loaded { held, _lane: None });
        }
        // No room: alone, in the lane. The lock of the slot is not held over the wait.
        drop(slot);
        let lane = acct.lane();
        let lease = acct.take(need).expect("the holder of the lane gets its bytes");
        acct.count(account::OPENED_NARROW);
        Ok(Loaded { held: Arc::new(self.read(lease, counts)?), _lane: Some(lane) })
    }

    /// A reader of the file for work that is not a search: a pack that is made again (gate 8), and an upgrade in place
    /// that reads rows (`Set::apart`). It is of its caller alone. It takes nothing of the account and never the lane (D-pack-int3-1): such work writes and checks a whole
    /// pack, and with the lane in its hands every search with no room would wait for it.
    pub(crate) fn apart(&self, counts: &Counts) -> Result<Pack> {
        // Compares the footer with the commit, as `pack` does.
        self.open_bound()?;
        let pack = Pack::open(Box::new(Handle(self.file.clone())), self.named.id, self.named.generation).map_err(|e| self.fault(e))?;
        counts[0].fetch_add(1, Relaxed);
        Ok(pack)
    }

    fn read(&self, mut lease: account::Lease, counts: &Counts) -> Result<Held> {
        let pack = Pack::open_no_start(Box::new(Handle(self.file.clone())), self.named.id, self.named.generation).map_err(|e| self.fault(e))?;
        if !self.start_seen.load(Relaxed) {
            pack.read_start().map_err(|e| self.fault(e))?;
            STARTS_READ.fetch_add(1, Relaxed);
            self.start_seen.store(true, Relaxed);
        }
        counts[0].fetch_add(1, Relaxed);
        account::account().count(account::OPENED);
        // `Pack::memory` counts the lists of the reader. Next to them: the handle of the file, the two `Arc`, and
        // what the allocator rounds up of each small list.
        lease.shrink(pack.memory() + READER_MORE);
        Ok(Held { pack, _lease: lease })
    }

    /// The start text of the pack `pack` of this file: kept, or read now. None: the account has no room for it, and this
    /// thread does not hold the lane. Bytes of the floor are for this caller alone, as in `pack`.
    pub(crate) fn start(self: &Arc<Self>, pack: &Pack) -> Result<Option<Arc<Start>>> {
        let acct = account::account();
        let _phase = crate::piece_memory::enter(crate::piece_memory::Phase::Packs);
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(start) = &slot.start {
            let start = start.clone();
            acct.used(self, false, &mut slot.start_tick);
            return Ok(Some(start));
        }
        let part = pack.footer().part(START).map_or(0, |p| (p.len + p.plain) as usize);
        let Some(mut lease) = acct.take(part + size_of::<Start>() + 16) else { return Ok(None) };
        let keep = !lease.of_floor();
        let text = pack.read_start().map_err(|e| self.fault(e))?;
        STARTS_READ.fetch_add(1, Relaxed);
        lease.shrink(text.capacity() + size_of::<Start>() + 16);
        let start = Arc::new(Start { text, _lease: lease });
        if keep {
            slot.start = Some(start.clone());
            acct.used(self, false, &mut slot.start_tick);
        }
        Ok(Some(start))
    }

    /// The texts of one frame of the pack. With no room for the start text it is read in the lane, for this frame alone.
    fn frame(self: &Arc<Self>, pack: &Pack, frame: usize) -> Result<Unpack> {
        let read = |start: Arc<Start>| pack.frame_with(&start.text, frame).map_err(|e| self.fault(e));
        if let Some(start) = self.start(pack)? {
            return read(start);
        }
        let _lane = account::account().lane();
        read(self.start(pack)?.expect("the holder of the lane gets its bytes"))
    }

    /// The most bytes that the open of this file holds at once, from its footer alone: the packed and the plain
    /// bytes of the start text, the directory, the tables and the blocks, and what the reader makes of them. It
    /// compares the footer with the commit (D-pack-3-7).
    fn open_bound(&self) -> Result<usize> {
        let src = Handle(self.file.clone());
        let from = self.named.len.saturating_sub((MAX_FOOTER + TAIL) as u64);
        let mut end = vec![0; (self.named.len - from) as usize];
        src.read(from, &mut end).map_err(|e| self.fault(Fault::Io(e)))?;
        let crc = u32::from_le_bytes(end[end.len() - TAIL + 4..end.len() - TAIL + 8].try_into().expect("4 bytes"));
        if crc != self.named.crc {
            return Err(self.damaged(format!("its footer has the checksum {crc:08x}, and the commit names a file with {:08x}", self.named.crc)));
        }
        let foot = Footer::read(self.named.len, |at, n| {
            let b = at.checked_sub(from).and_then(|a| end.get(a as usize..)?.get(..n));
            Ok(b.ok_or(crate::pack::util::Short)?.to_vec())
        })
        .map_err(|e| self.fault(e))?;
        let part = |kind: u16| foot.part(kind).map_or((0, 0), |p| (p.len as usize, p.plain as usize));
        let start = if self.start_seen.load(Relaxed) { (0, 0) } else { part(START) };
        let (dir, words, keys, blocks) = (part(DIRECTORY), part(WORD_PAGES), part(KEY_PAGES), part(BLOCKS));
        // A frame of the directory is 48 bytes in memory and a run 8. A page of a table takes 10 plain bytes or
        // more and is 64 bytes in a list that can have grown to twice its length.
        let made = 48 * foot.frames as usize + 8 * (foot.runs as usize + 1) + 16 * (words.1 + keys.1) + 2 * blocks.1;
        let read = [start, dir, words, keys, blocks].iter().map(|(len, plain)| len + plain).sum::<usize>();
        Ok(read.saturating_add(made).saturating_add(end.len() + (64 << 10)))
    }

    /// For the account: lets go of the reader (true) or of the start text when nobody uses it and it was last used at the
    /// tick.
    fn let_go(&self, (reader, tick): (bool, u64)) -> Option<Gone> {
        let mut slot = self.slot.try_lock().ok()?;
        match (&slot.held, &slot.start) {
            (Some(held), _) if reader && slot.tick == tick && Arc::strong_count(held) == 1 => Some((slot.held.take(), None)),
            (_, Some(start)) if !reader && slot.start_tick == tick && Arc::strong_count(start) == 1 => Some((None, slot.start.take())),
            _ => None,
        }
    }
}

/// What `Open::let_go` gives to be freed after the locks: a reader or a start text.
type Gone = (Option<Arc<Held>>, Option<Arc<Start>>);

/// The most bytes of unpacked frames that one reader keeps (D-pack-4-1): a page, `get_trace`, `get_span`, a diff, one
/// thread of `why`.
pub(crate) const CALL_FRAMES: usize = 4 << 20;
/// The same for an export. Its rows come in the order of time, and the runs of that time lie in many frames.
pub(crate) const EXPORT_FRAMES: usize = 32 << 20;

/// The frames that a reader keeps between its rows (gate 4, docs/agent-pack-pages.md). Those used longest ago go
/// first, BEFORE the next one is read. What it holds, with the packed bytes of the frame that is being read, is never
/// over `limit`, or it is one frame alone: a frame larger than the limit is still read.
///
/// For the packs of ONE snapshot: a frame is told by the id of its pack and its number.
pub(crate) struct Frames {
    limit: usize,
    held: usize,
    tick: u64,
    kept: HashMap<(u64, usize), Kept>,
    /// tick -> the frame that was used then, the oldest first.
    used: BTreeMap<u64, (u64, usize)>,
}

struct Kept {
    texts: Unpack,
    /// The tick of its last use.
    at: u64,
}

impl Frames {
    pub(crate) fn new(limit: usize) -> Frames {
        Frames { limit, held: 0, tick: 0, kept: HashMap::new(), used: BTreeMap::new() }
    }

    fn get(&mut self, open: &Arc<Open>, pack: &RowReader, frame: usize, counts: &Counts) -> Result<&Unpack> {
        let key = (open.named.id, frame);
        self.tick += 1;
        if let Some(k) = self.kept.get_mut(&key) {
            self.used.remove(&k.at);
            k.at = self.tick;
        } else {
            let need = pack.frame_memory(frame);
            while self.held.saturating_add(need) > self.limit {
                let Some((_, oldest)) = self.used.pop_first() else { break };
                self.held -= self.kept.remove(&oldest).map_or(0, |k| k.texts.memory());
            }
            let texts = match pack {
                RowReader::Shared(pack) => open.frame(pack, frame)?,
                RowReader::Own(pack) => pack.frame(frame).map_err(|e| open.fault(e))?,
            };
            self.held += texts.memory();
            self.kept.insert(key, Kept { texts, at: self.tick });
            let plain = pack.frames()[frame].plain as usize;
            counts[1].fetch_add(1, Relaxed);
            counts[4].fetch_add(plain as u64, Relaxed);
            FRAMES_OPENED.with_borrow_mut(|log| log.iter_mut().for_each(|log| log.push((key.0, frame, plain))));
        }
        self.used.insert(self.tick, key);
        Ok(&self.kept[&key].texts)
    }
}

/// The first `most` bytes of the input of a row (all of it when it is shorter), as `Unpacked::input` puts it together:
/// its own rest, then of each earlier row what is under it. None: the frame has no such row.
fn input_start(texts: &Unpack, row: usize, most: usize) -> Option<Vec<u8>> {
    let first = texts.rows().start;
    let (mut at, mut need) = (row, texts.input_len(row)?.min(most));
    let mut out = vec![0; need];
    while need > 0 {
        let r = texts.row(at)?;
        let keep = r.keep as usize;
        if need > keep {
            out[keep..need].copy_from_slice(&texts.rest(at)?[..need - keep]);
            need = keep;
        }
        at = first + r.up as usize; // not read when `keep` was 0
    }
    Some(out)
}

/// The first `chars` characters of a text from its first bytes. `whole`: these bytes are the whole text; else they
/// can end inside a character. None: not UTF-8.
fn text_start(bytes: &[u8], whole: bool, chars: usize) -> Option<String> {
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) if !whole && e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    let end = text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i);
    Some(text[..end].to_string())
}

/// The packs of one snapshot (section 7.1), by id. Each is open as a file, so a pack that leaves the folder stays
/// readable until the last reader of the snapshot is gone.
pub(crate) struct Set {
    packs: Vec<Arc<Open>>,
    pub counts: Counts,
    /// Some: the set of a copy of the store (`Set::apart`), with the readers that it keeps, the last used last.
    apart: Option<Mutex<Vec<(u64, Arc<Pack>)>>>,
    /// What the searches keep of the segments of this store (`ask::Kept`). It goes on from set to set, as the
    /// counts do, and goes when the last set of the store does.
    pub(crate) kept: Arc<KeptSegments>,
}

/// The readers that a set of `Set::apart` keeps. Its rows come in the order of time, and packs overlap in time only
/// where a late span was packed.
const APART_KEPT: usize = 4;

/// The reader of one row: of the account of the process, or of a set that is apart.
enum RowReader {
    Shared(Loaded),
    Own(Arc<Pack>),
}

impl std::ops::Deref for RowReader {
    type Target = Pack;
    fn deref(&self) -> &Pack {
        match self {
            RowReader::Shared(pack) => pack,
            RowReader::Own(pack) => pack,
        }
    }
}

impl Set {
    /// No pack: every store of a build with no packs, and a reader that has no store (the source of an upgrade).
    pub(crate) fn none() -> Arc<Set> {
        static NONE: OnceLock<Arc<Set>> = OnceLock::new();
        NONE.get_or_init(|| Arc::new(Set { packs: Vec::new(), counts: Arc::default(), apart: None, kept: Arc::default() })).clone()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.packs.is_empty()
    }

    pub(crate) fn named(&self) -> Vec<Named> {
        self.packs.iter().map(|p| p.named.clone()).collect()
    }

    /// Opens the files of the packs that a commit names, through the folder of its span index. A pack that `had` has
    /// open under the same name is taken from it. A file that is not there is `NotFound`; a file of another length
    /// than the commit says is damage. Nothing of a file is read.
    pub(crate) fn open(dir: &dyn Directory, named: &[Named], had: &Set) -> Result<Arc<Set>> {
        if named.is_empty() {
            return Ok(Set::none());
        }
        let mut packs: Vec<Arc<Open>> = Vec::with_capacity(named.len());
        for n in named {
            if packs.last().is_some_and(|last| last.named.id >= n.id) {
                return Err(wrong(format!("the commit names its packs out of order, or one twice (pack {})", n.id)));
            }
            n.check()?;
            if let Some(old) = had.packs.iter().find(|p| p.named == *n) {
                packs.push(old.clone());
                continue;
            }
            let file = dir.get_file_handle(&n.path()).map_err(|e| match e {
                OpenReadError::FileDoesNotExist(_) => Error::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("the store is damaged: pack file {DIR}/{} is not there, and the commit names it (pack {} generation {}). The texts of its spans cannot be read. Nothing was changed.", n.file, n.id, n.generation),
                )),
                other => Error::Index(other.into()),
            })?;
            let open = Open { named: n.clone(), file, slot: Mutex::default(), facts: OnceLock::new(), start_seen: AtomicBool::new(false) };
            if open.file.len() as u64 != n.len || n.len < TAIL as u64 {
                return Err(open.damaged(format!("it has {} bytes, and the commit names a file of {} bytes", open.file.len(), n.len)));
            }
            packs.push(Arc::new(open));
        }
        // The counts of a store go on from set to set, and what its searches kept of its segments.
        let (counts, kept) = if had.packs.is_empty() { (Arc::default(), KeptSegments::new()) } else { (had.counts.clone(), had.kept.clone()) };
        Ok(Arc::new(Set { packs, counts, apart: None, kept }))
    }

    /// `open` for a COPY of the store that reads rows (the source of an upgrade in place, D-pack-int4-2): its readers
    /// are of `Open::apart`. It takes no byte of the account and never the lane, so the searches of other stores of
    /// the process do not wait for it, and it does not open a pack again for each row when the account has no room.
    /// What the searches keep of its segments is its own too (`Set::open` after no set makes a new table): a copy has the
    /// segment ids of the store it was made from, and counts its own deletes.
    pub(crate) fn apart(dir: &dyn Directory, named: &[Named]) -> Result<Arc<Set>> {
        let set = Set::open(dir, named, &Set::none())?;
        if set.is_empty() {
            return Ok(set);
        }
        Ok(Arc::new(Set { packs: set.packs.clone(), counts: set.counts.clone(), apart: Some(Mutex::default()), kept: set.kept.clone() }))
    }

    fn reader(&self, open: &Arc<Open>) -> Result<RowReader> {
        let Some(kept) = &self.apart else { return Ok(RowReader::Shared(open.pack(&self.counts)?)) };
        let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
        let had = kept.iter().position(|(id, _)| *id == open.named.id).map(|at| kept.remove(at).1);
        let pack = match had {
            Some(pack) => pack,
            None => {
                // The oldest goes before the next one is read.
                if kept.len() >= APART_KEPT {
                    kept.remove(0);
                }
                Arc::new(open.apart(&self.counts)?)
            }
        };
        kept.push((open.named.id, pack.clone()));
        Ok(RowReader::Own(pack))
    }

    /// For tests: how many packs have their reader in memory now, the bytes of the largest of them, and the
    /// largest bound of an open of a pack of this set (`Open::open_bound`).
    pub(crate) fn loaded(&self) -> Result<(usize, usize, usize)> {
        let (mut n, mut most, mut bound) = (0, 0, 0);
        for open in &self.packs {
            if let Some(held) = open.slot.lock().unwrap_or_else(|e| e.into_inner()).held.as_ref() {
                (n, most) = (n + 1, most.max(held.pack.memory()));
            }
            bound = bound.max(open.open_bound()?);
        }
        Ok((n, most, bound))
    }

    pub(crate) fn get(&self, id: u64) -> Result<&Arc<Open>> {
        match self.packs.binary_search_by_key(&id, |p| p.named.id) {
            Ok(i) => Ok(&self.packs[i]),
            Err(_) if self.packs.is_empty() => Err(wrong(format!("a document names pack {id}, and this reader has no pack: it reads the index with no store (`Export::spans_of`), or the commit names none"))),
            Err(_) => Err(wrong(format!("a document names pack {id}, and the commit of this snapshot names no such pack ({} packs)", self.packs.len()))),
        }
    }

    /// The input and the output of row `row` of pack `id`: whole, or the first `chars` characters of each.
    /// `kept`: the frames that the caller keeps between its rows.
    pub(crate) fn texts(&self, id: u64, row: u64, chars: Option<usize>, kept: &mut Frames) -> Result<[String; 2]> {
        let open = self.get(id)?;
        let pack = self.reader(open)?;
        let Some((row, frame)) = usize::try_from(row).ok().and_then(|r| Some((r, pack.frame_of(r)?))) else {
            return Err(open.damaged(format!("a document names its row {row}, and it has {} rows", pack.rows())));
        };
        let texts = kept.get(open, &pack, frame, &self.counts)?;
        // A character has at most 4 bytes: so many bytes have the first `chars` characters for sure.
        let most = chars.map_or(usize::MAX, |n| n.saturating_mul(4));
        let (Some(input), Some(output), Some(input_len)) = (input_start(texts, row, most), texts.output(row), texts.input_len(row)) else {
            return Err(open.damaged(format!("frame {frame} does not have row {row}")));
        };
        let utf8 = |which: &str| open.damaged(format!("the {which} of row {row} is not UTF-8"));
        let out = match chars {
            None => [String::from_utf8(input).map_err(|_| utf8("input"))?, std::str::from_utf8(output).map_err(|_| utf8("output"))?.to_string()],
            Some(n) => [
                text_start(&input, input.len() == input_len, n).ok_or_else(|| utf8("input"))?,
                text_start(&output[..output.len().min(most)], output.len() <= most, n).ok_or_else(|| utf8("output"))?,
            ],
        };
        self.counts[2].fetch_add(1, Relaxed);
        self.counts[3].fetch_add((out[0].len() + out[1].len()) as u64, Relaxed);
        Ok(out)
    }
}

/// `testing::read_packed`: reads these rows (pack, row) in this order through the kept frames of one reader with this
/// limit. Gives the bytes of the texts, and the most bytes that one of their frames needs alone (`Pack::frame_memory`).
pub(crate) fn read_rows(set: &Set, rows: &[(u64, u64)], limit: usize) -> Result<(u64, usize)> {
    let mut kept = Frames::new(limit);
    let (mut bytes, mut largest) = (0, 0);
    for &(id, row) in rows {
        let [input, output] = set.texts(id, row, None, &mut kept)?;
        bytes += (input.len() + output.len()) as u64;
        let pack = set.get(id)?.pack(&set.counts)?;
        largest = largest.max(pack.frame_of(row as usize).map_or(0, |frame| pack.frame_memory(frame)));
    }
    Ok((bytes, largest))
}

/// One of the two columns of a packed span (`f::PACK_COLUMNS`) in a segment. A segment that a store of format 14
/// wrote has no such column (the step from 14 links its files as they are, upgrade.rs `relink`), and
/// `fast_fields().u64(..)` is an error for it: here it is a column with no value, as in a segment with no packed
/// document. Every read of the two columns goes through here (`tests/upgrade_relink.rs`).
pub(crate) fn column(seg: &SegmentReader, name: &str) -> tantivy::Result<Column<u64>> {
    Ok(seg.fast_fields().column_opt::<u64>(name)?.unwrap_or_else(|| Column::build_empty_column(seg.max_doc())))
}

/// The column `pk_row` of a segment. None: the schema has no packs, or no document of the segment is packed.
pub(crate) fn row_column(fs: &Fields, seg: &SegmentReader) -> Result<Option<Column<u64>>> {
    if fs.pk.is_none() {
        return Ok(None);
    }
    let column = crate::packs::column(seg, f::PK_ROW)?;
    Ok((column.values.num_vals() > 0).then_some(column))
}

/// The documents of a query that are not packed: "and the document has no `pk_row`" (6.2, step 8). For a delete of the
/// span index that must leave the packed documents of a trace alone. Never around a query in a build with no packs.
#[derive(Debug)]
pub(crate) struct Unpacked(pub(crate) Box<dyn Query>);

impl Clone for Unpacked {
    fn clone(&self) -> Self {
        Unpacked(self.0.box_clone())
    }
}

impl Query for Unpacked {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(UnpackedWeight(self.0.weight(scoring)?)))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        self.0.query_terms(visitor)
    }
}

struct UnpackedWeight(Box<dyn Weight>);

impl Weight for UnpackedWeight {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let inner = self.0.scorer(seg, boost)?;
        let rows = crate::packs::column(seg, f::PK_ROW)?;
        if rows.values.num_vals() == 0 {
            return Ok(inner);
        }
        let mut s = UnpackedScorer { inner, rows };
        s.settle();
        Ok(Box::new(s))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.0.explain(seg, doc)
    }
}

struct UnpackedScorer {
    inner: Box<dyn Scorer>,
    rows: Column<u64>,
}

impl UnpackedScorer {
    /// Moves on to the next document that is not packed.
    fn settle(&mut self) -> DocId {
        let mut doc = self.inner.doc();
        while doc != TERMINATED && self.rows.first(doc).is_some() {
            doc = self.inner.advance();
        }
        doc
    }
}

impl DocSet for UnpackedScorer {
    fn advance(&mut self) -> DocId {
        self.inner.advance();
        self.settle()
    }

    fn seek(&mut self, target: DocId) -> DocId {
        self.inner.seek(target);
        self.settle()
    }

    fn doc(&self) -> DocId {
        self.inner.doc()
    }

    fn size_hint(&self) -> u32 {
        self.inner.size_hint()
    }
}

impl Scorer for UnpackedScorer {
    fn score(&mut self) -> Score {
        self.inner.score()
    }
}

/// What `rule` counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    /// Live span documents of the snapshot.
    pub documents: u64,
    /// Of them, with `pk_row`.
    pub packed: u64,
    /// Packs that the commit names.
    pub packs: u64,
    /// Rows of those packs.
    pub rows: u64,
    /// Rows that no live document names (section 9).
    pub dead_rows: u64,
}

/// Rule I4 (docs/pack-design.md 6.2): a document with `pk_row` has `pk_pack` too, and none of the fields of text and
/// of pieces: no stored value, no value of a column, no entry of a word list. Its pack is in the payload, its row is
/// in the pack, and no other live document names that row. It reads every word list of the text fields: for tests
/// and a check tool, never for a query.
pub(crate) fn rule(fs: &Fields, s: &tantivy::Searcher, packs: &Set) -> Result<Rule> {
    let mut out = Rule { packs: packs.packs.len() as u64, ..Rule::default() };
    let Some([pk_pack, pk_row]) = fs.pk else {
        if !packs.is_empty() {
            return Err(wrong("the commit names packs, and the schema has no column for them".to_string()));
        }
        out.documents = s.num_docs();
        return Ok(out);
    };
    let schema = s.schema();
    let (name_pack, name_row) = (schema.get_field_name(pk_pack), schema.get_field_name(pk_row));
    let mut named: HashSet<(u64, u64)> = HashSet::new();
    let stored_fields: Vec<(tantivy::schema::Field, &str)> = [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]].into_iter().map(|field| (field, schema.get_field_name(field))).collect();
    let columns: Vec<&str> = f::PIECE_COLUMNS.to_vec();
    let listed: Vec<(tantivy::schema::Field, &str)> = [fs.input, fs.output, fs.w[0], fs.w[1], fs.x[0], fs.x[1], fs.r_piece].into_iter().map(|field| (field, schema.get_field_name(field))).collect();
    for seg in s.segment_readers() {
        let ff = seg.fast_fields();
        let (packs_of, rows_of) = (column(seg, name_pack)?, column(seg, name_row)?);
        let stored = seg.get_store_reader(1)?;
        let mut packed_here: HashSet<DocId> = HashSet::new();
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            out.documents += 1;
            let at = (packs_of.values_for_doc(doc).collect::<Vec<u64>>(), rows_of.values_for_doc(doc).collect::<Vec<u64>>());
            let (pack, row) = match (at.0.as_slice(), at.1.as_slice()) {
                ([], []) => continue,
                ([pack], [row]) => (*pack, *row),
                _ => return Err(wrong(format!("I4: document {doc} of segment {} has {} values of {name_pack} and {} of {name_row}: a document has one of each, or none", seg.segment_id().short_uuid_string(), at.0.len(), at.1.len()))),
            };
            out.packed += 1;
            packed_here.insert(doc);
            let what = format!("I4: document {doc} of segment {} (pack {pack}, row {row})", seg.segment_id().short_uuid_string());
            let d: TantivyDocument = stored.get(doc)?;
            for (field, name) in &stored_fields {
                if d.get_first(*field).is_some() {
                    return Err(wrong(format!("{what} is packed and has a stored value of {name}")));
                }
            }
            for name in &columns {
                if ff.u64(name)?.values_for_doc(doc).next().is_some() {
                    return Err(wrong(format!("{what} is packed and has a value in the column {name}")));
                }
            }
            let open = packs.get(pack)?;
            let rows = open.pack(&packs.counts)?.rows() as u64;
            if row >= rows {
                return Err(wrong(format!("{what}: the pack has {rows} rows")));
            }
            if !named.insert((pack, row)) {
                return Err(wrong(format!("{what}: another live document names the same row")));
            }
            // The facts of a packed span stay as they were: a span with a text says so.
            let has = [ff.bool(f::HAS_INPUT)?.first(doc), ff.bool(f::HAS_OUTPUT)?.first(doc)];
            if has.contains(&None) {
                return Err(wrong(format!("{what} has no value of has_input or has_output")));
            }
        }
        if packed_here.is_empty() {
            continue;
        }
        // No entry of a word list of a text field or of a field of pieces names a packed document.
        for (field, name) in &listed {
            let inv = seg.inverted_index(*field)?;
            let mut terms = inv.terms().stream()?;
            while terms.advance() {
                let mut list = inv.read_postings_from_terminfo(terms.value(), tantivy::schema::IndexRecordOption::Basic)?;
                let mut doc = list.doc();
                while doc != TERMINATED {
                    if packed_here.contains(&doc) {
                        return Err(wrong(format!("I4: document {doc} of segment {} is packed and is in a word list of {name}", seg.segment_id().short_uuid_string())));
                    }
                    doc = list.advance();
                }
            }
        }
    }
    for open in &packs.packs {
        out.rows += open.pack(&packs.counts)?.rows() as u64;
    }
    out.dead_rows = out.rows - named.len() as u64;
    Ok(out)
}
