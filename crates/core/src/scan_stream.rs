//! The STREAMING scan search of pieces (gate 6, step 4; the gate 6 design of 2026-12-04, sections 2.1, 2.4, 2.6): THE
//! scan of the store, with a byte budget. `scan::ScanWeight` calls it (`Part`) for the candidates of a segment that
//! the fast search does not answer. Its reference in `tests/gate6_scan.rs` is the scan of whole texts
//! (scan_reference.rs: the scan of the store until gate 6, in no build of the product now): the same answers.
//!
//! WHAT IS DIFFERENT FROM THE REFERENCE. The reference puts the whole text of each candidate together as a
//! `String`, puts the texts of a batch into a small index in memory and runs today's query on it: its memory follows
//! the texts (F67: 115 MB for one text of 6 MB). Here, for each candidate:
//! - owner_stream.rs gives the bytes of the text in order, in parts, from blocks of the document store whose size
//!   was reserved before they were unpacked (a block with no room is read as a stream: store_stream.rs);
//! - `Words` makes the words of those bytes with the store's own tokenizer, a window of 32 KiB at a time;
//! - `Matcher` tests the words against the requirements of the query part (`Need`), with a ring of counts as long
//!   as the part has positions.
//! No text, no list of words and no small index is held. What IS held is reserved from `Workspace`, the byte lease
//! of the scan of one store (S: 64 MiB, `WORKSPACE`), before it is allocated; a reservation that does not fit takes
//! the slower way that needs less (a stream for a block, a walk of the columns for a map), or is an error that names
//! the workspace. Never a part of an answer.
//!
//! THE RULE OF A MATCH is the rule of the queries that `Store::build` makes (query.rs, contains.rs), stated on
//! words: a part is a list of requirements (an offset, a word, and for `contains` / `prefix` if letters may come
//! before or after it); a text matches when there is a position P such that for every requirement the text has a
//! word that meets it at position P + offset. That is `TermQuery` (one requirement), `PhraseQuery::new_with_offset`
//! (two words at one position are two requirements), `RegexQuery` and `RegexPhraseQuery` with the patterns of
//! `contains::query`. The words and positions of the text are those of `tokenizer::analyzer()` on the whole text:
//! the small index of the reference has the text as ONE value.
//!
//! THE WORD LIMIT of `contains` and `prefix` with several pieces (`contains::MAX_WORDS`) is not counted here: this
//! matcher opens no pattern to a list of words, so it has no such limit of its own. Who asks before the scan
//! decides: `expand::walk` counts the limit on the own words and W before any scan (gate 5, D320), and today's
//! query is asked first for the segment (scan.rs `answer`). The reference can also refuse in the middle, when the
//! small index of ONE BATCH has more words than the limit (a refusal that depends on which texts share a batch);
//! this scan answers there. See D-g6s-3.
//!
//! ONE SCAN IN WORK FOR A STORE: the scan lock of the store (`ScanState::turn`). A scan takes it for a run of texts
//! (until it has read 4 MiB of text, `RUN_BYTES`; one text at least), and lets go of everything in its workspace
//! before the lock goes: a waiting scan holds its place in the segment and the matches it found so far, nothing
//! else.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

use tantivy::columnar::Column;
use tantivy::fastfield::AliveBitSet;
use tantivy::query::{BitSetDocSet, Scorer};
use tantivy::tokenizer::{TextAnalyzer, TokenStream, Tokenizer};
use tantivy::{BitSet, DocId, DocSet, Searcher, SegmentReader, TERMINATED};

use crate::contains::closed;
use crate::span::{f, Fields};
use crate::store::ScanState;
use crate::tokenizer::WordTokenizer;
use crate::{Error, Result};

#[path = "owner_stream.rs"]
pub(crate) mod owner_stream;
#[path = "store_stream.rs"]
pub(crate) mod store_stream;

/// The places of the counts of a workspace (`Workspace::counts`, `NAMES`).
pub(crate) mod ct {
    pub const TEXTS: usize = 0;
    pub const TEXT_BYTES: usize = 1;
    pub const PIECES: usize = 2;
    pub const POINTERS: usize = 3;
    pub const BLOCKS_UNPACKED: usize = 4;
    pub const BYTES_UNPACKED: usize = 5;
    pub const BLOCK_HITS: usize = 6;
    pub const BLOCKS_DROPPED: usize = 7;
    pub const FAR_DOCS: usize = 8;
    pub const STREAM_STARTS: usize = 9;
    pub const OWNER_DOCS: usize = 10;
    pub const MAPS: usize = 11;
    pub const MAPS_REFUSED: usize = 12;
    pub const WALKS: usize = 13;
    pub const COLUMN_VISITS: usize = 14;
    pub const TURNS: usize = 15;
    pub const REFUSED: usize = 16;
    pub const RESULTS_AS_BITS: usize = 17;
    pub const LONG_WORDS: usize = 18;
    pub const SLOW_CUTS: usize = 19;
}

/// The names of the counts of a workspace, in the order of `Workspace::counts`.
pub const NAMES: [&str; 20] = [
    "texts read as a stream",
    "bytes of those texts",
    "pieces of recipes walked",
    "pointer pieces among them",
    "blocks of the document store unpacked whole",
    "bytes of those blocks, unpacked",
    "a block asked for that the pool held",
    "blocks dropped from the pool for room",
    "documents read as a stream (their block had no room)",
    "streams of a block started",
    "owner documents listed",
    "maps of a trace and hour made",
    "maps with no room (owners found by a walk)",
    "walks of the columns for one owner",
    "column visits for maps and walks",
    "turns of the scan lock",
    "reservations refused",
    "results of a segment kept as a bit set",
    "long words passed with no byte kept",
    "rounds of the tokenizer pass with no plain sign near the end",
];

/// The byte lease of the scan search of one store (design 2.1: the account S, proposed 64 MiB). Every byte that
/// the streaming scan holds is taken here BEFORE it is allocated (`take`, `Lease`), and given back when the buffer
/// is dropped. The count never passes the limit: a reservation that does not fit is refused.
///
/// Two parts in one limit. The WORK of the one scan that has the scan lock: blocks of the document store, lists,
/// the map of a trace, the buffers of the tokenizer pass and of the matcher. The RESULTS: the matches of a segment
/// that a scorer keeps for its query after its scan ended (`Found`); they may take at most half of the limit, so the
/// scan in work always has the other half, whatever the queries that hold results.
pub struct Workspace {
    limit: usize,
    used: AtomicUsize,
    results: AtomicUsize,
    peak: AtomicUsize,
    counts: [AtomicU64; NAMES.len()],
    /// The scans that hold a part of the workspace now (each under the scan lock of its store), and the most at one
    /// time.
    in_work: AtomicU64,
    most_in_work: AtomicU64,
    /// Test hooks: the reservation with this number is refused (0: none); the reservations so far; the window of
    /// the tokenizer pass (0: `WINDOW`); the matches of a segment stay a list (never the bits).
    fail_at: AtomicU64,
    takes: AtomicU64,
    window: AtomicUsize,
    list_only: std::sync::atomic::AtomicBool,
}

/// One scan that holds a part of a workspace: counted from when it has the scan lock until it has let go of
/// everything.
pub(crate) struct InWork(Arc<Workspace>);

impl Drop for InWork {
    fn drop(&mut self) {
        self.0.in_work.fetch_sub(1, Relaxed);
    }
}

/// The scan workspace of a store (the design's proposal, D157's start value). Not a measured default.
pub const WORKSPACE: usize = 64 << 20;

impl Default for Workspace {
    fn default() -> Workspace {
        Arc::into_inner(Workspace::new(WORKSPACE)).expect("made here")
    }
}

impl Workspace {
    pub fn new(limit: usize) -> Arc<Workspace> {
        Arc::new(Workspace {
            limit,
            used: AtomicUsize::new(0),
            results: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            counts: Default::default(),
            in_work: AtomicU64::new(0),
            most_in_work: AtomicU64::new(0),
            fail_at: AtomicU64::new(0),
            takes: AtomicU64::new(0),
            window: AtomicUsize::new(0),
            list_only: Default::default(),
        })
    }
    pub fn limit(&self) -> usize {
        self.limit
    }
    /// The bytes reserved now.
    pub fn used(&self) -> usize {
        self.used.load(Relaxed)
    }
    /// The most bytes reserved at one time since the last `reset_peak`.
    pub fn peak(&self) -> usize {
        self.peak.load(Relaxed)
    }
    pub fn reset_peak(&self) {
        self.peak.store(self.used(), Relaxed);
    }
    /// The counts, in the order of `NAMES`.
    pub fn counts(&self) -> [u64; NAMES.len()] {
        std::array::from_fn(|i| self.counts[i].load(Relaxed))
    }
    /// The reservations refused so far (no room, or a test hook).
    pub fn refusals(&self) -> u64 {
        self.counts[ct::REFUSED].load(Relaxed)
    }
    /// The reservations asked for so far (refused ones too).
    pub fn takes(&self) -> u64 {
        self.takes.load(Relaxed)
    }
    /// Test hook: the reservation with this number (the first is 1) is refused, whatever the room. 0: none.
    pub fn fail_at(&self, n: u64) {
        self.takes.store(0, Relaxed);
        self.fail_at.store(n, Relaxed);
    }
    /// Test hook: the window of the tokenizer pass, in bytes (0: `WINDOW`).
    pub fn set_window(&self, bytes: usize) {
        self.window.store(bytes, Relaxed);
    }
    /// Test hook: the matches that a scorer keeps stay a list, also where the bits are smaller (a small segment has
    /// the bits from its first match on, and no test of small stores would walk a list).
    pub fn set_list_only(&self, on: bool) {
        self.list_only.store(on, Relaxed);
    }
    /// The most scans that held a part of this workspace at one time. One scan is in work for a store at a time
    /// (`ScanState::turn`), so for the workspace of one store this is 1.
    pub fn most_at_once(&self) -> u64 {
        self.most_in_work.load(Relaxed)
    }

    /// A scan starts to use the workspace (it has the scan lock of its store).
    pub(crate) fn work(self: &Arc<Self>) -> InWork {
        self.most_in_work.fetch_max(self.in_work.fetch_add(1, Relaxed) + 1, Relaxed);
        InWork(self.clone())
    }

    pub(crate) fn count(&self, at: usize, n: usize) {
        self.counts[at].fetch_add(n as u64, Relaxed);
    }

    /// Reserves `bytes`. False: no room (nothing is reserved).
    pub(crate) fn take(&self, bytes: usize) -> bool {
        let number = self.takes.fetch_add(1, Relaxed) + 1;
        let mut now = self.used.load(Relaxed);
        loop {
            let next = now.checked_add(bytes).filter(|n| *n <= self.limit && number != self.fail_at.load(Relaxed));
            let Some(next) = next else {
                self.count(ct::REFUSED, 1);
                return false;
            };
            match self.used.compare_exchange_weak(now, next, Relaxed, Relaxed) {
                Ok(_) => {
                    self.peak.fetch_max(next, Relaxed);
                    return true;
                }
                Err(seen) => now = seen,
            }
        }
    }

    pub(crate) fn give(&self, bytes: usize) {
        self.used.fetch_sub(bytes, Relaxed);
    }

    /// Reserves `bytes` of results: they fit the limit, and all results together half of it.
    fn take_result(&self, bytes: usize) -> bool {
        let mut now = self.results.load(Relaxed);
        loop {
            let Some(next) = now.checked_add(bytes).filter(|n| *n <= self.limit / 2) else {
                self.takes.fetch_add(1, Relaxed);
                self.count(ct::REFUSED, 1);
                return false;
            };
            match self.results.compare_exchange_weak(now, next, Relaxed, Relaxed) {
                Ok(_) => break,
                Err(seen) => now = seen,
            }
        }
        if !self.take(bytes) {
            self.results.fetch_sub(bytes, Relaxed);
            return false;
        }
        true
    }

    pub(crate) fn lease(self: &Arc<Self>, bytes: usize) -> Option<Lease> {
        self.take(bytes).then(|| Lease { ws: self.clone(), bytes, result: false })
    }
}

/// Bytes reserved in a workspace: they go back when the lease is dropped. A lease lives in the thing that holds
/// the bytes, and moves with it.
pub(crate) struct Lease {
    ws: Arc<Workspace>,
    bytes: usize,
    result: bool,
}

impl Lease {
    pub(crate) fn none(ws: &Arc<Workspace>) -> Lease {
        Lease { ws: ws.clone(), bytes: 0, result: false }
    }
    fn result(ws: &Arc<Workspace>) -> Lease {
        Lease { ws: ws.clone(), bytes: 0, result: true }
    }
    /// Reserves `more` bytes more. False: no room (the lease is as it was).
    pub(crate) fn grow(&mut self, more: usize) -> bool {
        let ok = if self.result { self.ws.take_result(more) } else { self.ws.take(more) };
        if ok {
            self.bytes += more;
        }
        ok
    }
    pub(crate) fn shrink(&mut self, less: usize) {
        let less = less.min(self.bytes);
        self.bytes -= less;
        self.ws.give(less);
        if self.result {
            self.ws.results.fetch_sub(less, Relaxed);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.shrink(self.bytes);
    }
}

/// The error of a reservation that has no room and no slower way: it names the workspace. Never an answer.
pub(crate) fn no_room(what: &str, bytes: usize, ws: &Workspace) -> Error {
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::OutOfMemory,
        format!("the scan search has no room for {what} ({bytes} bytes; its workspace of {} bytes holds {})", ws.limit, ws.used()),
    ))
}

pub(crate) fn error(e: Error) -> tantivy::TantivyError {
    match e {
        Error::Index(e) => e,
        e => tantivy::TantivyError::InternalError(e.to_string()),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The words of a text that comes in parts.

/// The bytes of a text that the tokenizer pass takes at a time.
const WINDOW: usize = 32 << 10;
/// With a plain sign this near the end of the window, the bytes after it wait for the next window (`Words::round`).
const NEAR: usize = 512;
/// A word in work of this many bytes is too long to index (`tokenizer::MAX_WORD_BYTES`, 256), whatever follows:
/// the three case rules of the tokenizer make a word at most half as long (`İ`, two bytes, is `i`), and the form of
/// a word without its JSON escape is at most 5 bytes shorter.
const LONG: usize = 1024;
/// What stands for the start of a long word in work: one letter. How a word goes on depends on the next
/// character only (`tokenizer::WordTokenStream::advance`), never on the letters it has.
const STUB: u8 = b'a';
const ZWSP: &str = "\u{200B}";

/// The words of a text that comes in parts of any size, cut at any byte (inside a word, inside a character, after
/// a backslash): (position, word) as `tokenizer::analyzer()` gives them for the whole text. It holds a window of the
/// text, never the text.
///
/// HOW. The words come from the store's tokenizer (`tokenizer::field_analyzer()`: no second copy of the word rules),
/// run on the start of the window up to a CUT; the bytes after the cut wait for the next window. A cut is sound
/// where the tokenizer is in its start state and every word before it is whole. The tokenizer has two things that
/// reach back (the run of backslashes right before a word; the second character of a pair of Thai, Korean, ..) and
/// three that reach forward (a word goes on while letters come; a character of a pair script looks for the next one
/// over zero width spaces; a pair overlaps the next pair). So:
/// - right after a PLAIN SIGN (an ASCII byte that is no letter, no digit and no backslash): always sound;
/// - else the words of the window are made once with the bare tokenizer, to see the last one. It touches the end
///   (but for zero width spaces): it may go on, so the cut is before it and before the backslashes in front of it.
///   It does not: every word is whole, and only a run of backslashes at the very end waits.
/// - a run of backslashes that waits is kept as one (odd) or two (even): only that reaches a word. A run of zero
///   width spaces after the last word is kept as one.
/// - a word in work of `LONG` bytes or more is too long to index whatever follows. Its bytes are thrown away and
///   one letter stands for it (`STUB`); the word that this letter starts is dropped when it ends, and keeps its
///   position.
pub(crate) struct Words {
    buf: Vec<u8>,
    /// The bytes that wait, while the window is cut.
    keep: Vec<u8>,
    /// A round starts when `buf` has this many bytes.
    fill: usize,
    window: usize,
    /// The positions of the text before `buf`.
    base: u64,
    /// `buf` starts with the letter that stands for a long word.
    stub: bool,
    field: TextAnalyzer,
    bare: WordTokenizer,
    ws: Arc<Workspace>,
    _lease: Lease,
}

impl Words {
    /// What a pass with this window reserves: its two buffers, and the words that the tokenizers hold. A tokenizer
    /// keeps the text of its last word in a `String` that it never makes smaller: the bare tokenizer one, the
    /// analyzer of the field two (the word, and its copy for the marks). No word is longer than the window with
    /// its rest, and a `String` that grows has at most twice the bytes it holds.
    fn bytes(window: usize) -> usize {
        let cap = window + LONG + 64;
        cap + (LONG + 64) + 3 * 2 * cap
    }

    pub(crate) fn new(ws: &Arc<Workspace>) -> Result<Words> {
        let window = match ws.window.load(Relaxed) {
            0 => WINDOW,
            n => n,
        };
        let lease = ws.lease(Words::bytes(window)).ok_or_else(|| no_room("the buffers of the tokenizer pass", Words::bytes(window), ws))?;
        Ok(Words {
            buf: Vec::with_capacity(window + LONG + 64),
            keep: Vec::with_capacity(LONG + 64),
            fill: window,
            window,
            base: 0,
            stub: false,
            field: crate::tokenizer::field_analyzer(),
            bare: WordTokenizer::default(),
            ws: ws.clone(),
            _lease: lease,
        })
    }

    pub(crate) fn reset(&mut self) {
        self.buf.clear();
        (self.fill, self.base, self.stub) = (self.window, 0, false);
    }

    /// The next bytes of the text.
    pub(crate) fn push(&mut self, mut bytes: &[u8], word: &mut dyn FnMut(u64, &str)) -> Result<()> {
        while !bytes.is_empty() {
            // The rest of a round is shorter than `LONG + 64`: there is room for the bytes up to `fill`, or for more.
            let n = bytes.len().min(self.buf.capacity() - self.buf.len());
            self.buf.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.buf.len() >= self.fill || self.buf.len() == self.buf.capacity() {
                self.round(false, word)?;
            }
        }
        Ok(())
    }

    /// The end of the text: the words of what waits.
    pub(crate) fn finish(&mut self, word: &mut dyn FnMut(u64, &str)) -> Result<()> {
        self.round(true, word)
    }

    fn round(&mut self, end: bool, word: &mut dyn FnMut(u64, &str)) -> Result<()> {
        let Words { buf, keep, fill, window, base, stub, field, bare, ws, .. } = self;
        // A part can end inside a character: those bytes wait.
        let whole = match std::str::from_utf8(buf) {
            Ok(_) => buf.len(),
            Err(e) if e.error_len().is_none() && !end => e.valid_up_to(),
            Err(_) => return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, "the store is damaged: a stored text is not UTF-8"))),
        };
        let text = std::str::from_utf8(&buf[..whole]).expect("checked above");
        let b = text.as_bytes();
        keep.clear();
        // The words of `part` at the positions under `under` go out, at `base` on. `skip`: `part` starts with the
        // letter that stands for a long word, and the word it starts has its position and nothing else. Returns the
        // positions of `part`.
        let mut out = |part: &str, under: usize, skip: bool, base: u64| -> u64 {
            if part.is_empty() {
                return 0;
            }
            let mut stream = field.token_stream(part);
            let mut last = None;
            while stream.advance() {
                let t = stream.token();
                last = Some(t.position);
                // The end mark of the field's analyzer is no word; it says where a long last word stands.
                if t.position >= under || t.text == crate::tokenizer::END_MARK || (skip && t.position == 0) {
                    continue;
                }
                word(base + t.position as u64, &t.text);
            }
            last.map_or(0, |p| p as u64 + 1)
        };
        let mut next_stub = false;
        // The last plain sign: the words before it are whole, and the tokenizer is in its start state after it.
        let plain = b.iter().rposition(|c| *c < 0x80 && !c.is_ascii_alphanumeric() && *c != b'\\').map(|i| i + 1);
        match plain {
            _ if end => *base += out(text, usize::MAX, *stub, *base),
            Some(p) if b.len() - p <= NEAR => {
                keep.extend_from_slice(&b[p..]);
                *base += out(&text[..p], usize::MAX, *stub, *base);
            }
            _ => {
                ws.count(ct::SLOW_CUTS, 1);
                let from = plain.unwrap_or(0);
                *base += out(&text[..from], usize::MAX, *stub, *base);
                // The words after the last plain sign, made once with the bare tokenizer to see the last one: where
                // it starts (a word and its form without a JSON escape are one position), where it ends, its position.
                let (rest, stub) = (&text[from..], *stub && from == 0);
                let mut last: Option<(usize, usize, usize)> = None;
                let mut stream = bare.token_stream(rest);
                while stream.advance() {
                    let t = stream.token();
                    last = Some((last.filter(|l| l.2 == t.position).map_or(t.offset_from, |l| l.0), t.offset_to, t.position));
                }
                let slashes = |upto: usize| b[..upto].iter().rev().take_while(|c| **c == b'\\').count();
                let waiting = |keep: &mut Vec<u8>, n: usize| keep.extend_from_slice(&b"\\\\"[..if n == 0 { 0 } else { 2 - n % 2 }]);
                let stripped = rest.trim_end_matches(ZWSP).len();
                match last {
                    Some((start, to, position)) if to == stripped => {
                        // The last word touches the end (but for zero width spaces): it can go on. It waits; the
                        // words before it are whole, and they are made from ALL of `rest`: a pair of a pair script
                        // has a character of the next pair.
                        if (stub && start == 0) || to - start >= LONG {
                            ws.count(ct::LONG_WORDS, usize::from(!(stub && start == 0)));
                            keep.push(STUB);
                            next_stub = true;
                        } else {
                            waiting(keep, slashes(from + start));
                            keep.extend_from_slice(&b[from + start..from + to]);
                        }
                        // A zero width space ends a word: one stays, or the next letters would go on with it.
                        if stripped < rest.len() {
                            keep.extend_from_slice(ZWSP.as_bytes());
                        }
                        out(rest, position, stub, *base);
                        *base += position as u64;
                    }
                    _ => {
                        // Every word is whole; only a run of backslashes at the very end reaches the next word.
                        let n = slashes(b.len());
                        waiting(keep, n);
                        *base += out(&rest[..rest.len() - n], usize::MAX, stub, *base);
                    }
                }
            }
        }
        // What waits: `keep`, then the bytes of a character that is not whole yet.
        let tail = buf.len() - whole;
        let mut part = [0u8; 4];
        part[..tail].copy_from_slice(&buf[whole..]);
        buf.clear();
        buf.extend_from_slice(keep);
        buf.extend_from_slice(&part[..tail]);
        (*stub, *fill) = (next_stub, buf.len() + *window);
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The requirements of a query part, and the test of a text against them.

/// One requirement of a query part: a word at an offset from the first position of the part. For `contains` and
/// `prefix`: letters may come before the word (`before`) or after it (`after`) in the word of the text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Need {
    pub off: u32,
    pub word: Box<str>,
    pub before: bool,
    pub after: bool,
}

/// The requirements of the words of a query part ((position, word) of `query::tokenize`; not empty), as
/// `Store::build` and `contains::query` make its query. `inside`: None for a word or a phrase; `Some(true)` for
/// `contains` (the first word may be the end of a longer word), `Some(false)` for `prefix`; for both the last word
/// may be the start of a longer one.
pub(crate) fn needs_of(words: &[(usize, String)], inside: Option<bool>) -> Vec<Need> {
    let first = words.iter().map(|w| w.0).min().unwrap_or(0);
    let last = words.iter().map(|w| w.0).max().unwrap_or(0);
    words
        .iter()
        .map(|(pos, word)| Need {
            off: (pos - first) as u32,
            word: word.as_str().into(),
            before: inside == Some(true) && *pos == first && !closed(word),
            after: inside.is_some() && *pos == last && !closed(word),
        })
        .collect()
}

/// The requirements of one query part, ready for the matcher.
pub(crate) struct Needs {
    all: Vec<Need>,
    /// A word of the text -> the requirements that are this word and no other (`before` and `after` false).
    exact: HashMap<Box<str>, Vec<u32>>,
    /// The requirements with `before` or `after`.
    open: Vec<u32>,
    /// The largest offset.
    span: u32,
    /// What the part holds: each word twice (the list and the map), each entry of the list and of the map, and the
    /// table of the map (at most two slots for an entry, a byte each). A query holds its parts from when it is made,
    /// scan or no scan; a scan reserves them in its workspace for as long as it is in work (`Part::candidates`).
    bytes: usize,
}

impl Needs {
    pub(crate) fn new(all: Vec<Need>) -> Needs {
        let words: usize = all.iter().map(|n| n.word.len()).sum();
        let per = std::mem::size_of::<Need>() + std::mem::size_of::<(Box<str>, Vec<u32>)>() * 2 + 2 + 2 * std::mem::size_of::<u32>() * 4;
        let bytes = 2 * words + all.len() * per + 64;
        let (mut exact, mut open): (HashMap<Box<str>, Vec<u32>>, Vec<u32>) = (HashMap::new(), Vec::new());
        for (i, n) in all.iter().enumerate() {
            match n.before || n.after {
                true => open.push(i as u32),
                false => exact.entry(n.word.clone()).or_default().push(i as u32),
            }
        }
        let span = all.iter().map(|n| n.off).max().unwrap_or(0);
        Needs { all, exact, open, span, bytes }
    }
}

/// The test of one text: its words come in the order of their positions (`token`).
pub(crate) struct Matcher {
    /// For a first position P of the part, at P modulo the length: (P + 1, the requirements met so far).
    ring: Vec<(u64, u32)>,
    /// The requirements that a word of the position in work meets: each once.
    hits: Vec<u32>,
    marks: Vec<bool>,
    at: Option<u64>,
    pub found: bool,
    _lease: Lease,
}

impl Matcher {
    fn bytes(needs: &Needs) -> usize {
        (needs.span as usize + 1) * std::mem::size_of::<(u64, u32)>() + needs.all.len() * (std::mem::size_of::<u32>() + 1)
    }

    pub(crate) fn new(needs: &Needs, ws: &Arc<Workspace>) -> Result<Matcher> {
        let lease = ws.lease(Matcher::bytes(needs)).ok_or_else(|| no_room("the matcher of a query part", Matcher::bytes(needs), ws))?;
        Ok(Matcher { ring: vec![(0, 0); needs.span as usize + 1], hits: Vec::with_capacity(needs.all.len()), marks: vec![false; needs.all.len()], at: None, found: false, _lease: lease })
    }

    pub(crate) fn reset(&mut self) {
        self.ring.fill((0, 0));
        self.hits.clear();
        self.marks.fill(false);
        (self.at, self.found) = (None, false);
    }

    /// The requirements that the words of one position met: each counts for the first position it asks for.
    fn close(&mut self, needs: &Needs) {
        let Some(at) = self.at else { return };
        for i in self.hits.drain(..) {
            self.marks[i as usize] = false;
            let Some(first) = at.checked_sub(u64::from(needs.all[i as usize].off)) else { continue };
            let len = self.ring.len() as u64;
            let slot = &mut self.ring[(first % len) as usize];
            if slot.0 != first + 1 {
                *slot = (first + 1, 0);
            }
            slot.1 += 1;
            self.found |= slot.1 as usize == needs.all.len();
        }
    }

    pub(crate) fn token(&mut self, needs: &Needs, position: u64, word: &str) {
        if self.found {
            return;
        }
        if self.at != Some(position) {
            self.close(needs);
            self.at = Some(position);
        }
        let mut hit = |i: u32| {
            if !std::mem::replace(&mut self.marks[i as usize], true) {
                self.hits.push(i);
            }
        };
        if let Some(list) = needs.exact.get(word) {
            list.iter().copied().for_each(&mut hit);
        }
        for &i in &needs.open {
            let n = &needs.all[i as usize];
            let ok = match (n.before, n.after) {
                (true, true) => word.contains(&*n.word),
                (true, false) => word.ends_with(&*n.word),
                (false, true) => word.starts_with(&*n.word),
                (false, false) => word == &*n.word,
            };
            if ok {
                hit(i);
            }
        }
    }

    pub(crate) fn finish(&mut self, needs: &Needs) {
        self.close(needs);
        self.at = None;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The query.

/// The candidates of a segment: the live spans with a pointer in the field; with the test
/// switch of the scan, with a cut text in the field. Asked from the two columns, a document at a time: no list.
#[derive(Clone)]
pub(crate) struct Cands {
    r: Column<u64>,
    p: Column<u64>,
    every: bool,
    alive: Option<AliveBitSet>,
    max_doc: DocId,
}

impl Cands {
    /// None: the segment has no recipe in the field (with the switch: no piece).
    fn open(seg: &SegmentReader, which: usize, every: bool) -> tantivy::Result<Option<Cands>> {
        let ff = seg.fast_fields();
        let r = ff.u64(f::PIECE_COLUMNS[4 + which])?;
        let p = if every || r.values.num_vals() > 0 { Some(ff.u64(f::PIECE_COLUMNS[which])?) } else { None };
        let Some(p) = p.filter(|p| r.values.num_vals() > 0 || (every && p.values.num_vals() > 0)) else { return Ok(None) };
        Ok(Some(Cands { r, p, every, alive: seg.alive_bitset().cloned(), max_doc: seg.max_doc() }))
    }

    fn is(&self, doc: DocId) -> bool {
        self.alive.as_ref().is_none_or(|a| a.is_alive(doc))
            && match self.every {
                true => self.r.values_for_doc(doc).next().is_some() || self.p.values_for_doc(doc).next().is_some(),
                false => self.r.values_for_doc(doc).next().is_some() && !self.r.values_for_doc(doc).eq(self.p.values_for_doc(doc)),
            }
    }

    /// The first candidate at or after `from`.
    fn next(&self, from: DocId) -> Option<DocId> {
        (from..self.max_doc).find(|doc| self.is(*doc))
    }
}

/// The candidates of a segment that matched, in the order of the documents: a list, and from the size on where a
/// bit for each document of the segment is smaller, the bits. It grows in steps that are reserved first; it is
/// counted as a RESULT of the workspace, and its lease lives as long as the scorer that holds it.
struct Found {
    ws: Arc<Workspace>,
    list: Vec<DocId>,
    bits: Option<BitSet>,
    max_doc: DocId,
    lease: Lease,
}

impl Found {
    fn new(ws: &Arc<Workspace>, max_doc: DocId) -> Found {
        Found { ws: ws.clone(), list: Vec::new(), bits: None, max_doc, lease: Lease::result(ws) }
    }

    /// `room`: lets a block of the scan in work go (false: none can go). A step that has no room asks it first.
    fn push(&mut self, doc: DocId, room: &mut dyn FnMut() -> bool) -> Result<()> {
        if let Some(bits) = &mut self.bits {
            bits.insert(doc);
            return Ok(());
        }
        if self.list.len() == self.list.capacity() {
            let old = self.list.capacity() * 4;
            let new = (self.list.capacity() * 2).max(64);
            let as_bits = (self.max_doc as usize).div_ceil(64) * 8;
            if new * 4 >= as_bits && !self.ws.list_only.load(Relaxed) {
                while !self.lease.grow(as_bits) {
                    if !room() {
                        return Err(no_room("the matches of a segment", as_bits, &self.ws));
                    }
                }
                self.ws.count(ct::RESULTS_AS_BITS, 1);
                let mut bits = BitSet::with_max_value(self.max_doc);
                for d in &self.list {
                    bits.insert(*d);
                }
                bits.insert(doc);
                (self.list, self.bits) = (Vec::new(), Some(bits));
                self.lease.shrink(old);
                return Ok(());
            }
            while !self.lease.grow(new * 4) {
                if !room() {
                    return Err(no_room("the matches of a segment", new * 4, &self.ws));
                }
            }
            let mut next = Vec::with_capacity(new);
            next.extend_from_slice(&self.list);
            self.list = next;
            self.lease.shrink(old);
        }
        self.list.push(doc);
        Ok(())
    }
}

/// The answer of a segment with candidates, as a scorer: today's answer for the spans that are no candidates, and
/// the candidates that the scan found.
struct Merged {
    today: Box<dyn Scorer>,
    cands: Cands,
    list: Vec<DocId>,
    at: usize,
    bits: Option<BitSetDocSet>,
    /// The document of today's answer in work (no candidate), and the found one.
    t: DocId,
    f: DocId,
    boost: tantivy::Score,
    _lease: Lease,
}

impl Merged {
    fn new(mut today: Box<dyn Scorer>, cands: Cands, found: Found, boost: tantivy::Score) -> Merged {
        let mut t = today.doc();
        while t != TERMINATED && cands.is(t) {
            t = today.advance();
        }
        let Found { list, bits, lease, .. } = found;
        let bits = bits.map(BitSetDocSet::from);
        let f = match &bits {
            Some(b) => b.doc(),
            None => list.first().copied().unwrap_or(TERMINATED),
        };
        Merged { today, cands, list, at: 0, bits, t, f, boost, _lease: lease }
    }

    fn found_seek(&mut self, target: DocId) -> DocId {
        match &mut self.bits {
            Some(b) => b.seek(target),
            None => {
                self.at += self.list[self.at..].partition_point(|d| *d < target);
                self.list.get(self.at).copied().unwrap_or(TERMINATED)
            }
        }
    }
}

impl DocSet for Merged {
    fn advance(&mut self) -> DocId {
        let doc = self.doc();
        if doc == TERMINATED {
            return TERMINATED;
        }
        if self.t == doc {
            self.t = self.today.advance();
            while self.t != TERMINATED && self.cands.is(self.t) {
                self.t = self.today.advance();
            }
        }
        if self.f == doc {
            self.f = match &mut self.bits {
                Some(b) => b.advance(),
                None => {
                    self.at += 1;
                    self.list.get(self.at).copied().unwrap_or(TERMINATED)
                }
            };
        }
        self.doc()
    }

    fn seek(&mut self, target: DocId) -> DocId {
        if self.t < target {
            self.t = self.today.seek(target);
            while self.t != TERMINATED && self.cands.is(self.t) {
                self.t = self.today.advance();
            }
        }
        if self.f < target {
            self.f = self.found_seek(target);
        }
        self.doc()
    }

    fn doc(&self) -> DocId {
        self.t.min(self.f)
    }

    fn size_hint(&self) -> u32 {
        self.today.size_hint().saturating_add(match &self.bits {
            Some(b) => b.size_hint(),
            None => self.list.len() as u32,
        })
    }
}

impl Scorer for Merged {
    fn score(&mut self) -> tantivy::Score {
        self.boost
    }
}

/// The streaming scan of one query part on one text field of the segments of one searcher: what a weight needs of
/// it. The weight of scan.rs is such a weight (it asks the word limit and the fast search first, and gives the
/// scorer of today's answer that it chose: `scorer`, `count`, the three `for_each`); `StreamWeight` is one for the
/// tests, with nothing in front of the scan.
pub(crate) struct Part {
    pub needs: Arc<Needs>,
    pub which: usize,
    pub fields: Fields,
    pub searcher: Option<Searcher>,
    pub state: Arc<ScanState>,
    pub every: bool,
    pub ws: Arc<Workspace>,
}

/// What one scan in work holds, all of it from the workspace: made when it takes the scan lock, dropped before the
/// lock goes.
struct Scanner<'a> {
    needs: &'a Needs,
    words: Words,
    matcher: Matcher,
    texts: owner_stream::Resolver<'a>,
}

impl Part {
    /// The candidates of the segment and the first of them. None: today's query answers the segment, in every way
    /// Tantivy asks a weight (a store with no pieces searches as before).
    pub(crate) fn first(&self, seg: &SegmentReader) -> tantivy::Result<Option<(Cands, DocId)>> {
        let Some(cands) = Cands::open(seg, self.which, self.every)? else { return Ok(None) };
        Ok(cands.next(0).map(|first| (cands, first)))
    }

    /// Reads the text of every candidate from `first` on, in the order of the documents, and says for each if it
    /// matches (`each`: the document, if it matches, and a way to ask this scan for room). One run of texts at a
    /// time under the scan lock of the store.
    fn candidates(&self, seg: &SegmentReader, cands: &Cands, first: DocId, each: &mut dyn FnMut(DocId, bool, &mut dyn FnMut() -> bool) -> tantivy::Result<()>) -> tantivy::Result<()> {
        let Some(searcher) = &self.searcher else {
            return Err(tantivy::TantivyError::InternalError("the scan search of a text with a pointer needs the searcher of its query (a text condition in a delete of the index writer)".into()));
        };
        let limit = match self.state.batch_bytes.load(Relaxed) {
            0 => RUN_BYTES,
            n => n as u64,
        };
        let mut next = Some(first);
        while let Some(mut doc) = next {
            let _turn = self.state.turn(); // ONE scan in work in the store; let go at the end of this run of texts
            let _work = self.ws.work(); // counted until the scanner below is gone, and before the lock goes
            self.ws.count(ct::TURNS, 1);
            let _needs = self.ws.lease(self.needs.bytes).ok_or_else(|| error(no_room("the requirements of a query part", self.needs.bytes, &self.ws)))?;
            let mut scanner = Scanner { needs: &self.needs, words: Words::new(&self.ws).map_err(error)?, matcher: Matcher::new(&self.needs, &self.ws).map_err(error)?, texts: owner_stream::Resolver::new(self.fields, searcher, &self.ws) };
            let ord = scanner.texts.ord(seg.segment_id()).map_err(error)?;
            let mut read = 0u64;
            loop {
                let (hit, bytes) = self.text(&mut scanner, ord, doc).map_err(error)?;
                // What `each` keeps (the matches of a scorer) can ask a block of this scan to go, for room.
                each(doc, hit, &mut || scanner.texts.drop_one())?;
                read += bytes;
                next = cands.next(doc + 1);
                match next {
                    Some(d) if read < limit => doc = d,
                    _ => break,
                }
            }
            // `scanner` goes here, before `_turn`: a waiting scan holds nothing of the workspace.
        }
        Ok(())
    }

    /// Reads one text and tests it: (it matches, its bytes).
    fn text(&self, scanner: &mut Scanner<'_>, ord: u32, doc: DocId) -> Result<(bool, u64)> {
        let needs: &Needs = scanner.needs;
        let Scanner { words, matcher, texts, .. } = scanner;
        words.reset();
        matcher.reset();
        let (mut len, mut sum) = (0u64, 0xcbf2_9ce4_8422_2325u64);
        texts.text(ord, doc, self.which, &mut |part| {
            len += part.len() as u64;
            sum = part.iter().fold(sum, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)); // `testing::text_sum`
            match matcher.found {
                true => Ok(()),
                false => words.push(part, &mut |position, word| matcher.token(needs, position, word)),
            }
        })?;
        if !matcher.found {
            words.finish(&mut |position, word| matcher.token(needs, position, word))?;
            matcher.finish(needs);
        }
        // What the scan counts for each text it reads (`testing::scan_read`): as the reference does.
        for (count, n) in self.state.read.iter().zip([1, len, sum]) {
            count.fetch_add(n, Relaxed);
        }
        self.ws.count(ct::TEXTS, 1);
        self.ws.count(ct::TEXT_BYTES, len as usize);
        Ok((matcher.found, len))
    }

    /// The answer of a segment with candidates, in the order of the documents, with no list of it: today's answer
    /// (`today`: its scorer, made BEFORE this call, so what today's query refuses is refused before a text is read)
    /// for the spans that are no candidates, and each candidate that matches.
    pub(crate) fn stream(&self, seg: &SegmentReader, cands: &Cands, first: DocId, mut today: Box<dyn Scorer>, emit: &mut dyn FnMut(DocId) -> tantivy::Result<()>) -> tantivy::Result<()> {
        let mut t = today.doc();
        self.candidates(seg, cands, first, &mut |c, hit, _| {
            while t < c {
                emit(t)?;
                t = today.advance();
            }
            if t == c {
                t = today.advance(); // the scan answers alone for a candidate
            }
            match hit {
                true => emit(c),
                false => Ok(()),
            }
        })?;
        while t != TERMINATED {
            emit(t)?;
            t = today.advance();
        }
        Ok(())
    }

    /// The answer of a segment with candidates as a scorer (`today`: as in `stream`). A scorer cannot fail while it
    /// is walked, so the scan runs here, and the scorer keeps the candidates that matched (`Found`).
    pub(crate) fn scorer(&self, seg: &SegmentReader, cands: Cands, first: DocId, today: Box<dyn Scorer>, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        let mut found = Found::new(&self.ws, seg.max_doc());
        self.candidates(seg, &cands, first, &mut |c, hit, room| match hit {
            true => found.push(c, room).map_err(error),
            false => Ok(()),
        })?;
        Ok(Box::new(Merged::new(today, cands, found, boost)))
    }

    // The ways Tantivy asks a weight with no scorer, for a segment with candidates (`today` as in `stream`, made
    // with the boost 1): the answer goes to the caller as the texts are read, and no list of it is kept.

    /// `Weight::count`: the live documents of the answer.
    pub(crate) fn count(&self, seg: &SegmentReader, cands: &Cands, first: DocId, today: Box<dyn Scorer>) -> tantivy::Result<u32> {
        let (alive, mut n) = (seg.alive_bitset(), 0u32);
        self.stream(seg, cands, first, today, &mut |doc| {
            n += u32::from(alive.is_none_or(|a| a.is_alive(doc)));
            Ok(())
        })?;
        Ok(n)
    }

    /// `Weight::for_each`.
    pub(crate) fn for_each(&self, seg: &SegmentReader, cands: &Cands, first: DocId, today: Box<dyn Scorer>, callback: &mut dyn FnMut(DocId, tantivy::Score)) -> tantivy::Result<()> {
        self.stream(seg, cands, first, today, &mut |doc| {
            callback(doc, 1.0);
            Ok(())
        })
    }

    /// `Weight::for_each_no_score`: in blocks of Tantivy's size.
    pub(crate) fn for_each_no_score(&self, seg: &SegmentReader, cands: &Cands, first: DocId, today: Box<dyn Scorer>, callback: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        let (mut block, mut n) = ([0 as DocId; tantivy::COLLECT_BLOCK_BUFFER_LEN], 0);
        self.stream(seg, cands, first, today, &mut |doc| {
            block[n] = doc;
            n += 1;
            if n == block.len() {
                callback(&block);
                n = 0;
            }
            Ok(())
        })?;
        if n > 0 {
            callback(&block[..n]);
        }
        Ok(())
    }

    /// `Weight::for_each_pruning`.
    pub(crate) fn for_each_pruning(&self, threshold: tantivy::Score, seg: &SegmentReader, cands: &Cands, first: DocId, today: Box<dyn Scorer>, callback: &mut dyn FnMut(DocId, tantivy::Score) -> tantivy::Score) -> tantivy::Result<()> {
        let mut threshold = threshold;
        self.stream(seg, cands, first, today, &mut |doc| {
            if 1.0 > threshold {
                threshold = callback(doc, 1.0);
            }
            Ok(())
        })
    }
}

/// The text that a scan reads under one turn of the scan lock, at least (one text is never cut):
/// `testing::scan_batch_bytes` sets another number for one store.
const RUN_BYTES: u64 = 4 << 20;

/// The streaming scan ALONE, for the tests (`testing::query`): only in a build with the test feature
/// `test-pieces-by-hand` and in the unit tests.
#[cfg(any(test, feature = "test-pieces-by-hand"))]
mod alone {
    use std::sync::Arc;

    use tantivy::query::{EnableScoring, Explanation, Query, Scorer, Weight};
    use tantivy::{DocId, DocSet, SeekDangerResult, SegmentReader};

    use super::{Need, Needs, Part, Workspace};
    use crate::span::Fields;
    use crate::store::ScanState;

    /// The streaming scan of one part of a text condition on one text field ALONE, on a workspace that a test gives:
    /// nothing in front of it (no count of the word limit, no fast search), so a test of the scan reads every candidate.
    /// For the tests only (`testing::query`); the weight of the product is `scan::ScanWeight`, which calls the same
    /// `Part`.
    pub(crate) struct StreamScan {
        pub today: Box<dyn Query>,
        pub needs: Arc<Needs>,
        pub which: usize,
        pub fields: Fields,
        /// Of the store: the scan lock, the counts of what the scan read.
        pub state: Arc<ScanState>,
        /// The test switch `testing::SCAN_SEARCH`: every cut text is a candidate.
        pub every: bool,
        pub ws: Arc<Workspace>,
    }

    impl StreamScan {
        pub(crate) fn new(today: Box<dyn Query>, needs: Vec<Need>, which: usize, fields: Fields, state: Arc<ScanState>, every: bool, ws: &Arc<Workspace>) -> StreamScan {
            StreamScan { today, needs: Arc::new(Needs::new(needs)), which, fields, state, every, ws: ws.clone() }
        }
    }

    impl Clone for StreamScan {
        fn clone(&self) -> StreamScan {
            StreamScan { today: self.today.box_clone(), needs: self.needs.clone(), which: self.which, fields: self.fields, state: self.state.clone(), every: self.every, ws: self.ws.clone() }
        }
    }

    impl std::fmt::Debug for StreamScan {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "StreamScan({}, {:?})", ["input", "output"][self.which], self.today)
        }
    }

    impl Query for StreamScan {
        fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
            Ok(Box::new(StreamWeight {
                today: self.today.weight(scoring)?,
                // The owners of a text are looked for in the segments of the searcher that the query runs on.
                part: Part { needs: self.needs.clone(), which: self.which, fields: self.fields, searcher: scoring.searcher().cloned(), state: self.state.clone(), every: self.every, ws: self.ws.clone() },
            }))
        }
    }

    struct StreamWeight {
        today: Box<dyn Weight>,
        part: Part,
    }

    impl Weight for StreamWeight {
        // Today's query is asked first for a segment with candidates: a query that today's search refuses
        // for the segment is refused here too, before a text is read.

        fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
            match self.part.first(seg)? {
                None => self.today.scorer(seg, boost),
                Some((cands, first)) => self.part.scorer(seg, cands, first, self.today.scorer(seg, boost)?, boost),
            }
        }

        fn scorer_danger(&self, seg: &SegmentReader, target: DocId, boost: tantivy::Score) -> tantivy::Result<(SeekDangerResult, Box<dyn Scorer>)> {
            let Some((cands, first)) = self.part.first(seg)? else { return self.today.scorer_danger(seg, target, boost) };
            let mut scorer = self.part.scorer(seg, cands, first, self.today.scorer(seg, boost)?, boost)?;
            let doc = scorer.doc();
            let found = match doc.cmp(&target) {
                std::cmp::Ordering::Less => scorer.seek_danger(target),
                std::cmp::Ordering::Equal => SeekDangerResult::Found,
                std::cmp::Ordering::Greater => SeekDangerResult::SeekLowerBound(doc),
            };
            Ok((found, scorer))
        }

        fn count(&self, seg: &SegmentReader) -> tantivy::Result<u32> {
            let Some((cands, first)) = self.part.first(seg)? else { return self.today.count(seg) };
            self.part.count(seg, &cands, first, self.today.scorer(seg, 1.0)?)
        }

        fn for_each(&self, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score)) -> tantivy::Result<()> {
            let Some((cands, first)) = self.part.first(seg)? else { return self.today.for_each(seg, callback) };
            self.part.for_each(seg, &cands, first, self.today.scorer(seg, 1.0)?, callback)
        }

        fn for_each_no_score(&self, seg: &SegmentReader, callback: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
            let Some((cands, first)) = self.part.first(seg)? else { return self.today.for_each_no_score(seg, callback) };
            self.part.for_each_no_score(seg, &cands, first, self.today.scorer(seg, 1.0)?, callback)
        }

        fn for_each_pruning(&self, threshold: tantivy::Score, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score) -> tantivy::Score) -> tantivy::Result<()> {
            let Some((cands, first)) = self.part.first(seg)? else { return self.today.for_each_pruning(threshold, seg, callback) };
            self.part.for_each_pruning(threshold, seg, &cands, first, self.today.scorer(seg, 1.0)?, callback)
        }

        fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
            match self.scorer(seg, 1.0)?.seek(doc) == doc {
                true => Ok(Explanation::new("the scan search of a text", 1.0)),
                false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
            }
        }
    }
}

/// The test hooks of the streaming scan: the scan alone on a workspace of the test (`query`), and its reference, the
/// scan of whole texts (`reference`, scan_reference.rs). For `tests/gate6_scan.rs`. Only in a build with the test
/// feature `test-pieces-by-hand` (the tests of this crate turn it on), never in a release.
#[cfg(any(test, feature = "test-pieces-by-hand"))]
pub mod testing {
    use std::collections::VecDeque;
    use std::sync::Arc;

    use tantivy::query::{BooleanQuery, EnableScoring, PhraseQuery, Query};
    use tantivy::{DocSet, Term, TERMINATED};

    pub use super::{Workspace, NAMES};
    use super::alone::StreamScan;
    use super::needs_of;
    use crate::{Error, Filter, Result, Store, Text};

    /// How Tantivy is asked for the answer of each segment.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Way {
        /// A collector of documents: `Weight::for_each_no_score`.
        Collect,
        /// `Weight::scorer`, walked with `advance`.
        Scorer,
        /// `Weight::scorer`, walked with `seek`.
        Seek,
        /// `Weight::for_each`.
        Each,
        /// `Weight::for_each_pruning`.
        Pruning,
        /// `Weight::scorer_danger` with this target.
        Danger(u32),
    }

    type Part = (Vec<(usize, String)>, Option<bool>, usize);

    fn mismatch() -> Error {
        Error::Io(std::io::Error::other("scan_stream::testing: the text parts of the filter and the scans of its query do not agree"))
    }

    /// The parts of the text conditions of a filter, one for each `scan::Scan` that `Store::build` makes for it and
    /// in the order of the query it makes: the parts of `text` (the input, then the output), of `input_text` (the
    /// input) and of `output_text` (the output), then the filters of `and`, of `or`, and `not`.
    fn parts(fl: &Filter, out: &mut VecDeque<Part>) {
        for (text, fields) in [(&fl.text, 0..2), (&fl.input_text, 0..1), (&fl.output_text, 1..2)] {
            let Some(text) = text else { continue };
            let (list, inside): (Vec<&str>, Option<bool>) = match text {
                Text::Words(t) => (t.split_whitespace().collect(), None),
                Text::Phrase(t) => (vec![t], None),
                Text::Contains(t) => (vec![t], Some(true)),
                Text::Prefix(t) => (vec![t], Some(false)),
            };
            for part in list {
                let mut a = crate::tokenizer::analyzer();
                let mut stream = a.token_stream(part);
                let mut words = Vec::new();
                while stream.advance() {
                    words.push((stream.token().position, stream.token().text.clone()));
                }
                if !words.is_empty() {
                    fields.clone().for_each(|which| out.push_back((words.clone(), inside, which)));
                }
            }
        }
        fl.and.iter().for_each(|c| parts(c, out));
        fl.or.iter().flatten().for_each(|c| parts(c, out));
        fl.not.iter().for_each(|c| parts(c, out));
    }

    /// The query with each `scan::Scan` changed to a `StreamScan` with the requirements of its part.
    fn change(q: &dyn Query, parts: &mut VecDeque<Part>, ws: &Arc<Workspace>) -> Result<Box<dyn Query>> {
        if let Some(scan) = q.downcast_ref::<crate::scan::Scan>() {
            let (words, inside, which) = parts.pop_front().ok_or_else(mismatch)?;
            // The part is the one of this scan: the query that `Store::build` makes from it for this field prints
            // as the query that the scan holds.
            let field = [scan.fields.input, scan.fields.output][scan.which];
            let today: Box<dyn Query> = match (&words[..], inside) {
                (_, Some(inside)) => crate::contains::query(field, &words, inside, crate::contains::MAX_WORDS)?,
                ([(_, w)], None) => crate::query::term(field, w),
                ([(first, _), ..], None) => Box::new(PhraseQuery::new_with_offset(words.iter().map(|(pos, w)| (pos - first, Term::from_field_text(field, w))).collect())),
                ([], None) => return Err(mismatch()),
            };
            if which != scan.which || format!("{today:?}") != format!("{:?}", scan.today) {
                return Err(mismatch());
            }
            return Ok(Box::new(StreamScan::new(scan.today.box_clone(), needs_of(&words, inside), scan.which, scan.fields, scan.state.clone(), scan.every, ws)));
        }
        if let Some(not) = q.downcast_ref::<crate::excluded::Excluded>() {
            return Ok(Box::new(crate::excluded::Excluded(change(&*not.0, parts, ws)?)));
        }
        if let Some(words) = q.downcast_ref::<crate::word::Words>() {
            // A level of words alone (word.rs): the query that it takes the place of.
            return change(&*words.old()?, parts, ws);
        }
        if let Some(narrow) = q.downcast_ref::<crate::narrow::Narrow>() {
            // A narrowed level (gate 4b): today's query of the level, with the streaming scan in it.
            return change(&*narrow.whole, parts, ws);
        }
        if let Some(b) = q.downcast_ref::<BooleanQuery>() {
            let clauses = b.clauses().iter().map(|(occur, sub)| Ok((*occur, change(&**sub, parts, ws)?))).collect::<Result<Vec<_>>>()?;
            return Ok(Box::new(BooleanQuery::with_minimum_required_clauses(clauses, b.get_minimum_number_should_match())));
        }
        Ok(q.box_clone())
    }

    /// The query that the store makes for a filter (`Store::build`), with the streaming scan ALONE in the place of
    /// every scan of the store (`StreamScan`: nothing in front of it), on this workspace.
    pub fn query(store: &Store, filter: &Filter, ws: &Arc<Workspace>) -> Result<Box<dyn Query>> {
        filter.check_depth()?;
        let built = store.build_live(filter)?;
        let mut list = VecDeque::new();
        parts(filter, &mut list);
        let out = change(&*built, &mut list, ws)?;
        match list.is_empty() {
            true => Ok(out),
            false => Err(mismatch()),
        }
    }

    /// The query with every narrowed level (`narrow::Narrow`, gate 4b) as today's query of the level, and every scan
    /// of the store as the reference scan of its part and field (scan_reference.rs): whole texts in a small index,
    /// with nothing in front of it and no way around it. The count of gate 5 answers "no span" from the own words
    /// and W of a segment, with no text read, and the fast search of gate 4 searches piece by piece; both hold for
    /// the pieces that the writer makes (a piece ends between two words), not for a store laid out by hand with a
    /// piece cut inside a word, and the reference of a scan of whole texts is a scan of whole texts.
    fn plain(q: &dyn Query, counts: &crate::owners::Counts) -> Box<dyn Query> {
        if let Some(words) = q.downcast_ref::<crate::word::Words>() {
            return plain(&*words.old().expect("the query of a level of words"), counts);
        }
        if let Some(narrow) = q.downcast_ref::<crate::narrow::Narrow>() {
            return plain(&*narrow.whole, counts);
        }
        if let Some(not) = q.downcast_ref::<crate::excluded::Excluded>() {
            return Box::new(crate::excluded::Excluded(plain(&*not.0, counts)));
        }
        if let Some(scan) = q.downcast_ref::<crate::scan::Scan>() {
            return Box::new(crate::scan_reference::Reference::of(scan, counts.clone()));
        }
        if let Some(b) = q.downcast_ref::<BooleanQuery>() {
            let clauses = b.clauses().iter().map(|(occur, sub)| (*occur, plain(&**sub, counts))).collect();
            return Box::new(BooleanQuery::with_minimum_required_clauses(clauses, b.get_minimum_number_should_match()));
        }
        q.box_clone()
    }

    /// The query that the store makes for a filter, with the reference scan in the place of every scan (`plain`):
    /// the reference of the streaming scan. It reads the whole text of every candidate.
    pub fn reference(store: &Store, filter: &Filter) -> Result<Box<dyn Query>> {
        Ok(plain(&*crate::store::testing::query(store, filter)?, &store.owner_counts))
    }

    /// The first scan of field `which` (0 the input, 1 the output) of the query of a filter, alone: the reference
    /// scan (`ws` None), or the streaming scan on this workspace. Then Tantivy asks the weight of the scan itself, not a
    /// weight around it.
    pub fn scan_alone(store: &Store, filter: &Filter, which: usize, ws: Option<&Arc<Workspace>>) -> Result<Box<dyn Query>> {
        fn find(q: &dyn Query, which: usize, stream: bool) -> Option<Box<dyn Query>> {
            let is = match stream {
                true => q.downcast_ref::<StreamScan>().is_some_and(|s| s.which == which),
                false => q.downcast_ref::<crate::scan_reference::Reference>().is_some_and(|s| s.which == which),
            };
            if is {
                return Some(q.box_clone());
            }
            if let Some(not) = q.downcast_ref::<crate::excluded::Excluded>() {
                return find(&*not.0, which, stream);
            }
            q.downcast_ref::<BooleanQuery>()?.clauses().iter().find_map(|(_, sub)| find(&**sub, which, stream))
        }
        let q = match ws {
            Some(ws) => query(store, filter, ws)?,
            None => reference(store, filter)?,
        };
        find(&*q, which, ws.is_some()).ok_or_else(mismatch)
    }

    /// The scan of THE STORE for field `which` of the query of a filter, alone (scan.rs `Scan`, as `Store::build`
    /// makes it: the count of the word limit and the fast search in front of the streaming scan, on the workspace of
    /// the store). Then Tantivy asks the weight of the scan itself, not the weight of the two fields around it
    /// (which asks each field for a scorer).
    pub fn store_scan(store: &Store, filter: &Filter, which: usize) -> Result<Box<dyn Query>> {
        fn find(q: &dyn Query, which: usize) -> Option<Box<dyn Query>> {
            if q.downcast_ref::<crate::scan::Scan>().is_some_and(|s| s.which == which) {
                return Some(q.box_clone());
            }
            if let Some(words) = q.downcast_ref::<crate::word::Words>() {
                return find(&*words.old().ok()?, which);
            }
            if let Some(narrow) = q.downcast_ref::<crate::narrow::Narrow>() {
                return find(&*narrow.whole, which);
            }
            if let Some(not) = q.downcast_ref::<crate::excluded::Excluded>() {
                return find(&*not.0, which);
            }
            q.downcast_ref::<BooleanQuery>()?.clauses().iter().find_map(|(_, sub)| find(&**sub, which))
        }
        find(&*crate::store::testing::query(store, filter)?, which).ok_or_else(mismatch)
    }

    /// The live documents that a query finds on the searcher of the store, as (segment, document) in order.
    pub fn docs(store: &Store, q: &dyn Query, way: Way) -> Result<Vec<(u32, u32)>> {
        let s = store.searcher();
        if way == Way::Collect {
            let mut out: Vec<(u32, u32)> = s.search(q, &tantivy::collector::DocSetCollector)?.into_iter().map(|a| (a.segment_ord, a.doc_id)).collect();
            out.sort_unstable();
            return Ok(out);
        }
        let weight = q.weight(EnableScoring::disabled_from_searcher(&s))?;
        let mut out = Vec::new();
        for (ord, seg) in s.segment_readers().iter().enumerate() {
            let mut got = Vec::new();
            match way {
                Way::Collect => unreachable!(),
                Way::Scorer => {
                    let mut scorer = weight.scorer(seg, 1.0)?;
                    while scorer.doc() != TERMINATED {
                        got.push(scorer.doc());
                        scorer.advance();
                    }
                }
                Way::Seek => {
                    // The same targets for every scorer with the same documents: after each document found, the
                    // next target is one to three documents on.
                    let (mut scorer, mut target) = (weight.scorer(seg, 1.0)?, 0);
                    loop {
                        let doc = if scorer.doc() >= target { scorer.doc() } else { scorer.seek(target) };
                        if doc == TERMINATED {
                            break;
                        }
                        got.push(doc);
                        target = doc + 1 + doc % 3;
                    }
                }
                Way::Each => weight.for_each(seg, &mut |doc, _| got.push(doc))?,
                Way::Pruning => weight.for_each_pruning(f32::MIN, seg, &mut |doc, _| {
                    got.push(doc);
                    f32::MIN
                })?,
                Way::Danger(target) => {
                    let (found, mut scorer) = weight.scorer_danger(seg, target, 1.0)?;
                    // What the call says about the target, as a document that cannot be: one for each kind.
                    got.push(match found {
                        tantivy::SeekDangerResult::Found => u32::MAX - 1,
                        tantivy::SeekDangerResult::SeekLowerBound(d) => u32::MAX - 2 - (d == TERMINATED) as u32,
                    });
                    while scorer.doc() != TERMINATED {
                        got.push(scorer.doc());
                        scorer.advance();
                    }
                }
            }
            out.extend(got.into_iter().filter(|doc| *doc >= u32::MAX - 3 || !seg.is_deleted(*doc)).map(|doc| (ord as u32, doc)));
        }
        Ok(out)
    }

    /// The count of a query on the searcher of the store (`Weight::count` of each segment); with `threads` above 1,
    /// the segments spread over that many search threads.
    pub fn count(store: &Store, q: &dyn Query, threads: usize) -> Result<u64> {
        let s = store.searcher();
        if threads <= 1 {
            return Ok(s.search(q, &tantivy::collector::Count)? as u64);
        }
        let pool = tantivy::Executor::multi_thread(threads, "magpie-test-search-")?;
        Ok(s.search_with_executor(q, &tantivy::collector::Count, &pool, EnableScoring::disabled_from_searcher(&s))? as u64)
    }

    /// What the workspace holds while the scorer of every segment of a query is kept (the matches of each segment
    /// that the scan found), and after the scorers are dropped.
    pub fn held(store: &Store, q: &dyn Query, ws: &Arc<Workspace>) -> Result<[usize; 2]> {
        let s = store.searcher();
        let weight = q.weight(EnableScoring::disabled_from_searcher(&s))?;
        let scorers = s.segment_readers().iter().map(|seg| weight.scorer(seg, 1.0)).collect::<tantivy::Result<Vec<_>>>()?;
        let held = ws.used();
        drop(scorers);
        Ok([held, ws.used()])
    }

    /// The words of a text that comes in these parts, from the tokenizer pass of the streaming scan (`Words`) with
    /// this window: (position, word).
    pub fn words(parts: &[&[u8]], window: usize) -> Result<Vec<(u64, String)>> {
        let ws = Workspace::new(64 << 20);
        ws.set_window(window);
        let mut words = super::Words::new(&ws)?;
        let mut out = Vec::new();
        for part in parts {
            words.push(part, &mut |position, word| out.push((position, word.to_string())))?;
        }
        words.finish(&mut |position, word| out.push((position, word.to_string())))?;
        Ok(out)
    }

    /// The words of a text from the analyzer of queries on the whole text: what `words` must give.
    pub fn whole_words(text: &str) -> Vec<(u64, String)> {
        let mut a = crate::tokenizer::analyzer();
        let mut stream = a.token_stream(text);
        let mut out = Vec::new();
        while stream.advance() {
            out.push((stream.token().position as u64, stream.token().text.clone()));
        }
        out
    }

    /// A text given in parts matches one part of a text condition, by the matcher of the streaming scan alone (no
    /// store): `inside` as `needs_of`. For the tests of the matcher against a small index.
    pub fn matches(parts: &[&[u8]], query: &str, inside: Option<bool>, window: usize) -> Result<bool> {
        let ws = Workspace::new(64 << 20);
        ws.set_window(window);
        let query: Vec<(usize, String)> = whole_words(query).into_iter().map(|(p, w)| (p as usize, w)).collect();
        if query.is_empty() {
            return Ok(false);
        }
        let needs = super::Needs::new(needs_of(&query, inside));
        let (mut words, mut matcher) = (super::Words::new(&ws)?, super::Matcher::new(&needs, &ws)?);
        for part in parts {
            words.push(part, &mut |position, word| matcher.token(&needs, position, word))?;
        }
        words.finish(&mut |position, word| matcher.token(&needs, position, word))?;
        matcher.finish(&needs);
        Ok(matcher.found)
    }
}
