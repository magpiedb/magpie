//! Writes a pack file from texts, with a bound on memory (`docs/pack-design.md`, sections 3 and 5.2).
//!
//! The texts come trace by trace, row by row (`Writer::row`). The writer holds the last 8 inputs and the open run,
//! and puts each finished run into a temporary file. `Writer::finish` then makes the file in passes over that
//! file: the frames (each one zstd frame with the start text as its dictionary), list 1 (words), lists 2 to 8 (keys
//! of common words that follow each other, with the exact rows of the common keys: layout C), the popular blocks,
//! the tables and the footer. A list is made from sorted files on the disk, so no pass holds more than one run, one
//! page and `Shape::chunk` bytes of list entries; of a longer list also the different keys of one run (`Once`), and
//! the common keys of the lists before it. Both have a bound (`Shape::room`): over it a key is not marked as common,
//! or the lists end. What that is in bytes, counted: `docs/pack-join-fixes.md`.
//!
//! What is free in the format is chosen here as the trial chose it (`pack-trial/src/write.rs`, `runs.rs`): the
//! size numbers of that trial stand on these choices. `docs/agent-pack-write.md` says where they differ.
//!
//! The writer tests every limit that a reader tests (section 3.10): a file that no reader takes is never made.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::fs::File;
use std::hash::Hash;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::format::*;
use crate::tokenizer::{each_word, Words};

/// What is free in the format, and how much memory the lists may hold.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// New text of a frame, at least: a frame takes whole runs until it has this many bytes.
    pub frame: usize,
    /// Bytes of the start text, at most. It is also at most 1/16 of the new text.
    pub start_text: usize,
    /// Plain bytes of a page of a list: a page ends after the key that fills it.
    pub page: usize,
    /// A key in at least 1 of `every` frames is common.
    pub every: usize,
    /// The last list: 1 = words only, 8 = keys of up to 8 words. At most 16.
    pub depth: usize,
    /// Plain bytes of the popular blocks, at most.
    pub blocks: usize,
    /// A trace of many bytes becomes several runs: a run is cut before the row that takes it over this many bytes.
    pub cut: usize,
    /// The level of zstd, for every packed block.
    pub level: i32,
    /// Bytes of entries of a list that are held in memory before they go to a sorted file.
    pub chunk: usize,
    /// How many common keys the writer marks at most, and how much of one run it holds.
    pub room: Room,
}
/// The room of the writer for what grows with the keys of a pack and not with its text. `ROOM` is what the check
/// before a publish holds too (`format.rs`): the check refuses a pack that was made with more room and used it.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    /// `COMMON_WORDS`: the common words, as bytes.
    pub common_words: usize,
    /// `COMMON_KEYS`: the common keys of all longer lists together.
    pub common_keys: usize,
    /// `RUN_ENTRIES`: the entries that the pass of a longer list holds of one run.
    pub run_entries: usize,
    /// `RUN_KEYS`: the different keys of all longer lists together that one run has.
    pub run_keys: usize,
}
pub const ROOM: Room = Room { common_words: COMMON_WORDS, common_keys: COMMON_KEYS, run_entries: RUN_ENTRIES, run_keys: RUN_KEYS };
/// The choices of the trial (64 KiB frames, lists 2 to 8, a key in 1 of 5 frames is common, zstd 19).
pub const SHAPE: Shape = Shape { frame: 64 << 10, start_text: MAX_START, page: 32 << 10, every: 5, depth: 8, blocks: MAX_TABLE, cut: CUT, level: LEVEL, chunk: 32 << 20, room: ROOM };
pub const LEVEL: i32 = 19;
/// A run is cut at this many plain bytes, or later when one row alone is large.
pub const CUT: usize = 1 << 20;

/// The limits of one trace (section 5.1). A trace over one is not packed: it stays live.
pub const MAX_ROWS: u64 = 1 << 16;
pub const MAX_NEW: u64 = 16 << 20;
pub const MAX_WHOLE: u64 = 1 << 30;
/// The most bytes that a frame has before its rows, and that a row has in the heads of a frame.
const FRAME_HEAD: usize = 16;
const ROW_HEAD: usize = 20;
/// The largest row (input and output) that a frame takes: 4 MiB less 36 bytes.
pub const MAX_ROW: usize = MAX_FRAME - FRAME_HEAD - ROW_HEAD;
/// A row is compared with this many rows before it, and shares at least this many bytes or nothing.
const BACK: usize = 8;
const LEAST: usize = 32;
/// Bytes that a popular block takes over on each side, at most: longer than a phrase that a person asks for.
const AROUND: usize = 1024;
/// The first bytes of an input in which lines of popular blocks are looked for, and the most that is read of it.
const LINES: usize = 256 << 10;
const FIRST: usize = 2 * LINES + AROUND;
/// Bytes of the sets of rows of the popular blocks that are tried, at most.
const BLOCK_SETS: usize = 32 << 20;

/// Why a trace is not in the pack. The writer has dropped every row of it; the pack goes on with the next trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// One row has more than `MAX_ROW` bytes.
    Row,
    /// More than `MAX_ROWS` rows.
    Rows,
    /// More than `MAX_NEW` bytes of new text.
    NewText,
    /// More than `MAX_WHOLE` bytes of whole text.
    WholeText,
    /// The trace is under its limits, and the pack has no room for its rows (`MAX_PACK_ROWS`): close the pack.
    Pack,
}

/// What `finish` made.
#[derive(Clone, Debug, Default)]
pub struct Made {
    pub rows: u32,
    pub runs: u32,
    pub frames: u32,
    /// Bytes of the rests of inputs and of the outputs.
    pub new_text: u64,
    /// Bytes of the file.
    pub bytes: u64,
    pub packed_frames: u64,
    pub largest_frame: usize,
    pub start_text: usize,
    pub words: u64,
    pub common_words: u64,
    /// (word, run) pairs of list 1.
    pub word_runs: u64,
    /// For list 2, 3, ..: its keys, its common keys, its (key, run) pairs.
    pub lists: Vec<[u64; 3]>,
    /// A list had more keys than list 2: it and all later lists are left out.
    pub lists_left_out: bool,
    /// A list had more entries in one run than the writer may hold (`RUN_ENTRIES`, `RUN_KEYS`): it and all later
    /// lists are left out. `lists_left_out` is true then too.
    pub lists_over_room: bool,
    /// Keys that the rule of the frames makes common and that are not marked so, because the pack has as many common
    /// keys as the writer and the check may hold (`COMMON_WORDS`, `COMMON_KEYS`): words, keys of longer lists.
    pub common_left_out: [u64; 2],
    pub blocks: u32,
    /// Bytes of each part in the file, by kind (index 1 to 10).
    pub parts: [u64; 11],
}

/// For tests only: a wrong writer, to see that the check before a publish finds it. Only in a build with the test
/// feature `test-pieces-by-hand` (the tests of this crate turn it on), never in a release. Not an API.
#[cfg(any(test, feature = "test-pieces-by-hand"))]
#[doc(hidden)]
pub mod testing {
    use std::cell::Cell;
    thread_local! {
        static PLANT: Cell<u32> = const { Cell::new(0) };
    }
    /// The writers of this thread have the bug `n` from now on (0: none). The bugs: `tests/pack_write.rs`.
    pub fn plant(n: u32) {
        PLANT.with(|p| p.set(n));
    }
    #[inline]
    pub(super) fn planted(n: u32) -> bool {
        PLANT.with(|p| p.get()) == n
    }
}
#[cfg(any(test, feature = "test-pieces-by-hand"))]
use testing::planted;
/// A release has no wrong writer: each line with `planted` is the right one.
#[cfg(not(any(test, feature = "test-pieces-by-hand")))]
#[inline(always)]
fn planted(_: u32) -> bool {
    false
}

fn limit<T>(m: impl std::fmt::Display) -> Res<T> {
    Err(Fault::Limit(m.to_string()))
}
/// A limit of the format: over it, the pack is not made.
fn within(n: usize, most: usize, what: &str) -> Res<()> {
    if n > most {
        return limit(format!("a pack would have {n} {what}, over the limit of {most}"));
    }
    Ok(())
}
fn vlen(n: u64) -> usize {
    (64 - (n | 1).leading_zeros() as usize).div_ceil(7)
}

pub(super) fn lcp(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut i = 0;
    while i + 256 <= n && a[i..i + 256] == b[i..i + 256] {
        i += 256;
    }
    while i < n && a[i] == b[i] {
        i += 1;
    }
    i
}
/// How much of `new` can be taken from `old`: up to right after a shared plain sign (the tokenizer starts anew there
/// on both sides), or all of two equal texts.
fn shared(old: &str, new: &str) -> usize {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let n = lcp(a, b);
    if n == a.len() && n == b.len() {
        return n;
    }
    b[..n].iter().rposition(|c| plain(*c)).map_or(0, |i| i + 1)
}
/// The bits of the mask of a frame that this text needs: characters whose small form has an ASCII letter.
pub(super) fn special(s: &str) -> u8 {
    if s.is_ascii() {
        return 0;
    }
    s.chars().fold(0, |m, c| m | match c { 'ß' | 'ẞ' => 1, 'İ' => 2, '\u{212A}' => 4, _ => 0 })
}
/// A hash of 128 bits of some bytes: the groups of runs whose first inputs start alike (popular blocks).
fn hash128(b: &[u8]) -> u128 {
    let mut h = [0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4];
    for c in b {
        h[0] = (h[0] ^ *c as u64).wrapping_mul(0x0000_0100_0000_01B3);
        h[1] = (h[1].rotate_left(5) ^ *c as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    (h[0] as u128) << 64 | h[1] as u128
}

// ---- a temporary file ----

/// A file that grows at its end, can be cut back, and is read again later.
struct Spill {
    file: File,
    buf: Vec<u8>,
    /// Bytes that are in the file; `buf` comes after them.
    flushed: u64,
}
impl Spill {
    fn new(path: &Path) -> Res<Spill> {
        Ok(Spill { file: std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(path)?, buf: vec![], flushed: 0 })
    }
    fn len(&self) -> u64 {
        self.flushed + self.buf.len() as u64
    }
    fn write(&mut self, b: &[u8]) -> Res<()> {
        self.buf.extend_from_slice(b);
        if self.buf.len() >= 1 << 20 {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Res<()> {
        self.file.seek(SeekFrom::Start(self.flushed))?;
        self.file.write_all(&self.buf)?;
        self.flushed += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }
    /// Forgets every byte from `len` on.
    fn truncate(&mut self, len: u64) -> Res<()> {
        if len >= self.flushed {
            self.buf.truncate((len - self.flushed) as usize);
        } else {
            self.buf.clear();
            self.file.set_len(len)?;
            self.flushed = len;
        }
        Ok(())
    }
    fn read(&mut self, at: u64, to: &mut [u8]) -> Res<()> {
        self.flush()?;
        self.file.seek(SeekFrom::Start(at))?;
        Ok(self.file.read_exact(to)?)
    }
}

// ---- pass 1: the rows of a trace become runs ----

/// A run in the temporary file: its heads, its rests, its outputs, one after the other from `at` on.
#[derive(Clone)]
struct Run {
    at: u64,
    head: u32,
    tails: u32,
    outs: u32,
    rows: u32,
    /// The first row of its main tree, and where the input of that row is in the rests.
    main: u32,
    root_at: u32,
    root_len: u32,
    /// A hash of the first 256 bytes of that input, when it has them.
    group: u128,
    /// Has a row of another tree an input?
    other_roots: bool,
    /// The earliest and the latest start of its rows.
    first: i64,
    last: i64,
    special: u8,
}
impl Run {
    fn bytes(&self) -> usize {
        (self.head + self.tails + self.outs) as usize
    }
}

/// A row of the open run. `up`: the earlier row of the run that it shares `n` bytes with.
struct RowIn {
    up: Option<u32>,
    n: u32,
    input: u32,
    /// Its rest and its output in `Open::texts`.
    rest: (u32, u32),
    out: (u32, u32),
}
/// The trace that is given now.
#[derive(Default)]
struct Open {
    given: u32,
    new_text: u64,
    whole: u64,
    /// The row in the pack of each row that was given.
    numbers: Vec<u32>,
    /// The open run: its first row in the trace, its bytes so far, its rows, their rests and outputs.
    from: u32,
    size: usize,
    run: Vec<RowIn>,
    texts: Vec<u8>,
    times: (i64, i64),
    /// The inputs of the last rows of the open run, at most `BACK`.
    recent: VecDeque<String>,
    /// Where the trace began: runs, bytes of the temporary file.
    runs_before: usize,
    bin_before: u64,
    /// Rows of the trace that are in closed runs.
    placed: u32,
    ended: bool,
}

pub struct Writer {
    shape: Shape,
    dir: PathBuf,
    bin: Spill,
    runs: Vec<Run>,
    /// Rows and new text of the traces that have ended.
    rows: u32,
    new_text: u64,
    trace: Open,
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Writer {
    /// A writer that keeps its temporary files in a new folder of its own below `tmp`, and removes that folder when
    /// it is dropped.
    pub fn new(tmp: &Path, shape: Shape) -> Res<Writer> {
        if shape.depth == 0 || shape.depth > MAX_LISTS + 1 {
            return limit(format!("a pack has lists 1 to at most {}, not to {}", MAX_LISTS + 1, shape.depth));
        }
        if shape.every == 0 || shape.page == 0 {
            return limit("a pack needs a share of the frames for a common key, and a size of a page");
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = tmp.join(format!("pack-{}-{}-{nanos:x}.tmp", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(tmp)?;
        std::fs::create_dir(&dir)?;
        let bin = Spill::new(&dir.join("runs"))?;
        Ok(Writer { shape, dir, bin, runs: vec![], rows: 0, new_text: 0, trace: Open::default() })
    }
    /// Rows of the traces that have ended.
    pub fn rows(&self) -> u32 {
        self.rows
    }
    /// New text of the traces that have ended: a pack is closed by this number (section 5.1).
    pub fn new_text(&self) -> u64 {
        self.new_text
    }

    /// The next row of the open trace: its whole input, its output, its start. The rows of a trace come in the
    /// order of their start. `Some`: the trace is over a limit, and the writer has dropped all its rows.
    pub fn row(&mut self, input: &str, output: &str, started_at: i64) -> Res<Option<Over>> {
        if self.trace.ended {
            self.trace = Open { numbers: std::mem::take(&mut self.trace.numbers), texts: std::mem::take(&mut self.trace.texts), recent: std::mem::take(&mut self.trace.recent), ..Open::default() };
            self.trace.numbers.clear();
            self.trace.recent.clear();
        }
        if self.trace.given == 0 {
            (self.trace.runs_before, self.trace.bin_before) = (self.runs.len(), self.bin.len());
        }
        // A wrong writer (a test): an output loses a space at its end.
        let output = if planted(13) { output.strip_suffix(' ').unwrap_or(output) } else { output };
        let text = input.len() + output.len();
        let t = &self.trace;
        let over = if text > MAX_ROW {
            Some(Over::Row)
        } else if t.given as u64 + 1 > MAX_ROWS {
            Some(Over::Rows)
        } else if t.whole + text as u64 > MAX_WHOLE {
            Some(Over::WholeText)
        } else if self.rows as usize + t.given as usize + 1 > MAX_PACK_ROWS {
            Some(Over::Pack)
        } else {
            None
        };
        if over.is_some() {
            self.drop_trace()?;
            return Ok(over);
        }
        // The earlier row of the open run that shares most: the nearest of those that share the same.
        let (i, mut best) = (t.given, (None, 0));
        for (back, old) in t.recent.iter().rev().enumerate() {
            let s = shared(old, input);
            if s > best.1 && s >= LEAST {
                best = (Some(i - 1 - back as u32 - t.from), s);
            }
        }
        let whole = text + ROW_HEAD;
        if i > t.from && (t.size + whole - best.1 > (4 * whole).max(self.shape.cut).min(MAX_FRAME - FRAME_HEAD) || (i - t.from) as usize == MAX_RUN_ROWS) {
            self.close_run()?;
            best = (None, 0);
        }
        let t = &mut self.trace;
        if t.run.is_empty() {
            (t.from, t.size, t.times) = (i, 0, (started_at, started_at));
            t.texts.clear();
            t.recent.clear();
        }
        t.size += whole - best.1;
        t.times = (t.times.0.min(started_at), t.times.1.max(started_at));
        let at = t.texts.len() as u32;
        t.texts.extend_from_slice(&input.as_bytes()[best.1..]);
        let mid = t.texts.len() as u32;
        t.texts.extend_from_slice(output.as_bytes());
        t.run.push(RowIn { up: best.0, n: best.1 as u32, input: input.len() as u32, rest: (at, mid), out: (mid, t.texts.len() as u32) });
        let mut keep = if t.recent.len() == BACK { t.recent.pop_front().expect("it has rows") } else { String::new() };
        keep.clear();
        keep.push_str(input);
        t.recent.push_back(keep);
        (t.given, t.whole, t.new_text) = (i + 1, t.whole + text as u64, t.new_text + (text - best.1) as u64);
        if t.new_text > MAX_NEW {
            self.drop_trace()?;
            return Ok(Some(Over::NewText));
        }
        Ok(None)
    }

    /// The open trace is whole. Gives the row in the pack of each of its rows, in the order in which they were given.
    pub fn end_trace(&mut self) -> Res<&[u32]> {
        if !self.trace.ended {
            if !self.trace.run.is_empty() {
                self.close_run()?;
            }
            self.rows += self.trace.given;
            self.new_text += self.trace.new_text;
            self.trace.ended = true;
        }
        Ok(&self.trace.numbers)
    }

    /// Forgets every row of the open trace.
    pub fn drop_trace(&mut self) -> Res<()> {
        if !self.trace.ended && self.trace.given > 0 {
            self.runs.truncate(self.trace.runs_before);
            self.bin.truncate(self.trace.bin_before)?;
        }
        self.trace.numbers.clear();
        self.trace.run.clear();
        (self.trace.given, self.trace.ended) = (0, true);
        Ok(())
    }

    /// One run of a pack that is MADE AGAIN (design 3.14): the rows of the run `rows` of the old file, in their order
    /// and with their numbers. `texts`: the unpacked frame of the old file that holds the run. `live(row)`: the start
    /// of the span whose document names the row; None: no live document names it, the row is DEAD and is written
    /// empty. No trace may be open (`row`), and every run of the old file is given, in the order of the file.
    ///
    /// A dead row is `d = 1, cut = the input of the row before, rest 0, output 0`; a dead first row is `0, 0, 0`. A
    /// live row keeps its link when the row it shares with lives. When that row is dead, the text that the two
    /// shared must stay: the live row shares it with the nearest row that still has it (a live row above the dead
    /// one, or the live row that took the text of the dead one before: its STAND-IN), and takes the rest itself.
    /// So each byte of a dead row that a live row needs is written once, and a run does not grow.
    ///
    /// Why each new cut is right (3.5): two rows that share `a` and `b` bytes with one row share `min(a, b)` bytes
    /// with each other, and that place is a cut of the old file: right after a plain sign, or the end of two equal
    /// inputs. The check before the publish reads the file as any reader does and compares every row.
    pub fn again_run(&mut self, texts: &Unpacked, rows: std::ops::Range<usize>, live: &mut dyn FnMut(usize) -> Option<i64>) -> Res<()> {
        if !self.trace.ended && self.trace.given > 0 {
            return limit("a run of a pack that is made again was given inside an open trace");
        }
        let wrong = || Fault::Wrong("a pack that is made again: the frame does not have the rows of its run".into());
        let (base, n) = (rows.start, rows.len());
        within(n, MAX_RUN_ROWS, "rows in a run")?;
        let first = texts.rows().start;
        // For each row of the run: the old link (`up` as a row of the run, `keep`), and if it lives.
        let mut old: Vec<(u32, u32)> = Vec::with_capacity(n);
        let mut starts: Vec<Option<i64>> = Vec::with_capacity(n);
        for row in rows.clone() {
            let r = texts.row(row).ok_or_else(wrong)?;
            let up = match r.keep {
                0 => NONE,
                _ => (r.up as usize + first).checked_sub(base).filter(|u| *u < row - base).ok_or_else(wrong)? as u32,
            };
            old.push((up, r.keep));
            starts.push(if planted(41) { Some(0) } else { live(row) });
        }
        let dead = |i: u32| starts[i as usize].is_none();
        // The stand-in of a dead row: a live row that has its first `.1` bytes.
        let mut stand: Vec<(u32, u32)> = vec![(NONE, 0); n];
        let (mut head, mut tails, mut outs) = (vec![], vec![], vec![]);
        let (mut main, mut root, mut roots) = (0u32, (0u32, 0u32), 0u32);
        let mut times: Option<(i64, i64)> = None;
        // Bytes of the input of the row before, as the new file has it.
        let mut before = 0u64;
        let mut whole = vec![];
        for i in 0..n {
            let Some(at) = starts[i] else {
                match i {
                    0 => {
                        head.extend([0, 0, 0]);
                        (main, root) = (0, (tails.len() as u32, 0));
                    }
                    _ => {
                        vput(&mut head, 1);
                        vput(&mut head, before);
                        head.extend([0, 0]);
                    }
                }
                before = 0;
                continue;
            };
            times = Some(times.map_or((at, at), |t| (t.0.min(at), t.1.max(at))));
            let row = base + i;
            let (up, keep) = old[i];
            // The link in the new file: the row it shares with, and how many bytes.
            let mut link = (NONE, 0u32);
            if keep > 0 && !dead(up) {
                link = (up, keep);
            } else if keep > 0 {
                let (mut p, mut k) = (up, keep);
                loop {
                    if !dead(p) {
                        if k > link.1 {
                            link = (p, k);
                        }
                        break;
                    }
                    let (s, has) = stand[p as usize];
                    if s != NONE && has.min(k) > link.1 && !planted(42) {
                        link = (s, has.min(k));
                    }
                    k = k.min(old[p as usize].1);
                    if k <= link.1 {
                        break;
                    }
                    p = old[p as usize].0;
                }
                // This row stands in for each dead row above it that it has more of than the stand-in so far.
                let (mut p, mut k) = (up, keep);
                while k > 0 && dead(p) {
                    if stand[p as usize].0 == NONE || stand[p as usize].1 < k {
                        stand[p as usize] = (i as u32, k);
                    }
                    k = k.min(old[p as usize].1);
                    p = old[p as usize].0;
                }
            }
            let own = texts.rest(row).ok_or_else(wrong)?;
            let out = texts.output(row).ok_or_else(wrong)?;
            let rest_at = tails.len();
            if link.1 == keep {
                tails.extend_from_slice(own);
            } else {
                // The text that it shared with a dead row and that no live row has before it: its own now.
                whole.clear();
                if !texts.input(row, &mut whole) {
                    return Err(wrong());
                }
                tails.extend_from_slice(&whole[link.1 as usize..]);
            }
            let rest = (tails.len() - rest_at) as u32;
            match link.1 {
                0 => {
                    vput(&mut head, 0);
                    (main, root) = (i as u32, (rest_at as u32, rest));
                    roots += (rest > 0) as u32;
                }
                shared => {
                    let p = link.0 as usize;
                    let of = texts.input_len(base + p).ok_or_else(wrong)? as u64;
                    vput(&mut head, (i - p) as u64);
                    vput(&mut head, of - shared as u64);
                }
            }
            vput(&mut head, rest as u64);
            vput(&mut head, out.len() as u64);
            outs.extend_from_slice(out);
            before = texts.input_len(row).ok_or_else(wrong)? as u64;
        }
        let text = |b: &[u8]| std::str::from_utf8(b).map(special).map_err(|_| Fault::Wrong("a pack that is made again: a rest of a row is cut inside a character".into()));
        let first_input = &tails[root.0 as usize..(root.0 + root.1) as usize];
        // A run with no live row has no time: `first` is after `last`.
        let (lo, hi) = times.unwrap_or((1, 0));
        let run = Run {
            at: self.bin.len(),
            head: head.len() as u32,
            tails: tails.len() as u32,
            outs: outs.len() as u32,
            rows: n as u32,
            main,
            root_at: root.0,
            root_len: root.1,
            group: if first_input.len() >= 256 { hash128(&first_input[..256]) } else { 0 },
            other_roots: roots > (root.1 > 0) as u32,
            first: lo,
            last: hi,
            special: text(&tails)? | text(&outs)?,
        };
        for b in [&head, &tails, &outs] {
            self.bin.write(b)?;
        }
        self.new_text += (tails.len() + outs.len()) as u64;
        self.rows += n as u32;
        self.runs.push(run);
        self.trace.ended = true;
        Ok(())
    }

    /// The order of the rows of the open run in the pack: the tree of the inputs, from the root down. Of two rows
    /// that share with one row, the one that shares more comes first, and the largest tree comes last. So the rows
    /// that have a piece of input are neighbours, and most often the last rows of the run.
    fn tree_order(run: &[RowIn]) -> Vec<u32> {
        let mut below: Vec<Vec<u32>> = vec![vec![]; run.len()];
        let mut size = vec![1u32; run.len()];
        for i in (0..run.len()).rev() {
            if let Some(j) = run[i].up {
                below[j as usize].push(i as u32);
                size[j as usize] += size[i];
            }
        }
        let mut stack: Vec<u32> = (0..run.len() as u32).filter(|i| run[*i as usize].up.is_none()).collect();
        stack.sort_by_key(|i| size[*i as usize]);
        stack.reverse();
        let mut out = Vec::with_capacity(run.len());
        while let Some(i) = stack.pop() {
            out.push(i);
            below[i as usize].sort_by_key(|c| (run[*c as usize].n, Reverse(*c)));
            stack.extend(&below[i as usize]);
        }
        out
    }

    /// Writes the open run to the temporary file: heads, rests, outputs.
    fn close_run(&mut self) -> Res<()> {
        let t = &mut self.trace;
        let order = Self::tree_order(&t.run);
        let (mut head, mut tails, mut outs) = (vec![], vec![], vec![]);
        let mut place = vec![0u32; t.run.len()];
        let (mut main, mut root, mut roots) = (0, (0, 0), 0);
        t.numbers.resize(t.given as usize, 0);
        for (at, &i) in order.iter().enumerate() {
            let r = &t.run[i as usize];
            place[i as usize] = at as u32;
            t.numbers[(t.from + i) as usize] = self.rows + t.placed + at as u32;
            match r.up {
                Some(j) => {
                    vput(&mut head, (at as u32 - place[j as usize]) as u64);
                    vput(&mut head, (t.run[j as usize].input - r.n) as u64);
                }
                None => {
                    vput(&mut head, 0);
                    (main, root) = (at as u32, (tails.len() as u32, r.rest.1 - r.rest.0));
                    roots += (r.rest.1 > r.rest.0) as u32;
                }
            }
            vput(&mut head, (r.rest.1 - r.rest.0) as u64);
            vput(&mut head, (r.out.1 - r.out.0) as u64);
            tails.extend_from_slice(&t.texts[r.rest.0 as usize..r.rest.1 as usize]);
            outs.extend_from_slice(&t.texts[r.out.0 as usize..r.out.1 as usize]);
        }
        let text = |b: &[u8]| special(std::str::from_utf8(b).expect("a rest starts and ends between two characters"));
        let first = &tails[root.0 as usize..(root.0 + root.1) as usize];
        let run = Run {
            at: self.bin.len(),
            head: head.len() as u32,
            tails: tails.len() as u32,
            outs: outs.len() as u32,
            rows: t.run.len() as u32,
            main,
            root_at: root.0,
            root_len: root.1,
            group: if first.len() >= 256 { hash128(&first[..256]) } else { 0 },
            other_roots: roots > (root.1 > 0) as u32,
            first: t.times.0,
            last: t.times.1,
            special: text(&tails) | if planted(11) { 0 } else { text(&outs) },
        };
        for b in [&head, &tails, &outs] {
            self.bin.write(b)?;
        }
        self.runs.push(run);
        t.placed += t.run.len() as u32;
        t.run.clear();
        Ok(())
    }
}

// ---- the tree of a run, read from its heads ----

const NONE: u32 = u32::MAX;
/// A piece of text that nobody cuts: the input of a row is the nodes from a root to its last node. Each cut is right
/// after a plain sign (or shares a whole text), so the words of an input are the words of its nodes, one after the
/// other.
struct Node {
    parent: u32,
    from: u32,
    to: u32,
}
struct Tree {
    nodes: Vec<Node>,
    /// For each row: its last node (NONE: an empty input), and the place of its output in the outputs of the run.
    rows: Vec<(u32, u32, u32)>,
    /// For each row: the distance to the row it shares with (0: none), the bytes it shares, the place and the length
    /// of its rest.
    heads: Vec<(u32, u32, u32, u32)>,
    main: usize,
    /// Words of 64 bits for a set of rows, and for each node the rows that have it.
    w: usize,
    below: Vec<u64>,
}
impl Tree {
    /// The heads of a run of `n` rows that this writer made.
    fn read(mut head: &[u8], n: usize) -> Tree {
        let mut num = || vget(&mut head).expect("made here");
        // per row: the distance, the start of its own rest in its input, the place and length of the rest, the output
        let mut r: Vec<(usize, u64, u32, u32, u32, u32)> = Vec::with_capacity(n);
        let (mut t, mut o) = (0u32, 0u32);
        for i in 0..n {
            let d = num() as usize;
            let start = if d > 0 { r[i - d].1 + r[i - d].3 as u64 - num() } else { 0 };
            let (x, y) = (num() as u32, num() as u32);
            r.push((d, start, t, x, o, y));
            (t, o) = (t + x, o + y);
        }
        // Where each row hangs: a row and a place in its own rest. And where a rest is cut, because a later row stops there.
        let mut hang: Vec<Option<(usize, u32)>> = Vec::with_capacity(n);
        let mut cuts: Vec<Vec<u32>> = vec![vec![]; n];
        for i in 0..n {
            if r[i].0 == 0 || r[i].1 == 0 {
                hang.push(None);
                continue;
            }
            let mut a = i - r[i].0;
            while r[i].1 <= r[a].1 {
                a -= r[a].0; // a row with no earlier row starts at 0, so this ends
            }
            let x = (r[i].1 - r[a].1) as u32;
            if x < r[a].3 {
                cuts[a].push(x);
            }
            hang.push(Some((a, x)));
        }
        let mut nodes: Vec<Node> = Vec::with_capacity(n);
        let mut first = vec![0u32; n];
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            cuts[i].sort_unstable();
            cuts[i].dedup();
            let mut parent = hang[i].map_or(NONE, |(a, x)| first[a] + cuts[a].partition_point(|c| *c < x) as u32);
            first[i] = nodes.len() as u32;
            let mut from = 0;
            if r[i].3 > 0 {
                for to in cuts[i].iter().copied().chain([r[i].3]) {
                    nodes.push(Node { parent, from: r[i].2 + from, to: r[i].2 + to });
                    parent = nodes.len() as u32 - 1;
                    from = to;
                }
            }
            rows.push((parent, r[i].4, r[i].4 + r[i].5));
        }
        let main = r.iter().rposition(|x| x.0 == 0).unwrap_or(0);
        let w = n.div_ceil(64);
        let mut below = vec![0u64; w * nodes.len()];
        for (i, row) in rows.iter().enumerate() {
            if row.0 != NONE {
                below[row.0 as usize * w + (i >> 6)] |= 1 << (i & 63);
            }
        }
        for i in (0..nodes.len()).rev() {
            let p = nodes[i].parent;
            if p != NONE {
                for k in 0..w {
                    let x = below[i * w + k];
                    below[p as usize * w + k] |= x;
                }
            }
        }
        let heads = r.iter().map(|x| (x.0 as u32, x.1 as u32, x.2, x.3)).collect();
        Tree { nodes, rows, heads, main, w, below }
    }
    /// Adds to `set` the rows that have the text of `src`: a node, or (from `nodes.len()` on) the output of a row.
    fn add(&self, src: u32, set: &mut [u64]) {
        let n = self.nodes.len();
        if (src as usize) < n {
            if planted(2) {
                // a wrong writer: only the row whose input ends with this node, not the rows below it
                if let Some(i) = self.rows.iter().position(|r| r.0 == src) {
                    set[i >> 6] |= 1 << (i & 63);
                    return;
                }
            }
            set.iter_mut().zip(&self.below[src as usize * self.w..][..self.w]).for_each(|(a, b)| *a |= b);
        } else {
            let i = src as usize - n + (planted(18) && src as usize + 1 < n + self.rows.len()) as usize;
            set[i >> 6] |= 1 << (i & 63);
        }
    }
    /// For each row how many bytes its input has in common with `text` from their starts. `rests`: of the run.
    fn common(&self, rests: &[u8], text: &[u8]) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::with_capacity(self.heads.len());
        for (i, &(d, start, at, len)) in self.heads.iter().enumerate() {
            let rest = &rests[at as usize..(at + len) as usize];
            let up = if d == 0 { 0 } else { out[i - d as usize].min(start) };
            out.push(if up < start || up as usize >= text.len() { up } else { start + lcp(rest, &text[start as usize..]) as u32 });
        }
        out
    }
}

// ---- the entries of a list, sorted on the disk ----

/// A key of a list: a word, or two numbers of common keys of the list before.
trait Key: Ord + Clone + Hash + Eq {
    fn put(&self, b: &mut Vec<u8>);
    fn get(r: &mut impl Read) -> std::io::Result<Self>;
    fn size(&self) -> usize;
}
fn read_v(r: &mut impl Read) -> std::io::Result<Option<u64>> {
    let (mut n, mut s, mut c) = (0u64, 0, [0u8]);
    loop {
        if r.read(&mut c)? == 0 {
            return if s == 0 { Ok(None) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) };
        }
        n |= ((c[0] & 127) as u64) << s;
        if c[0] < 128 {
            return Ok(Some(n));
        }
        s += 7;
    }
}
fn need_v(r: &mut impl Read) -> std::io::Result<u64> {
    read_v(r)?.ok_or_else(|| std::io::ErrorKind::UnexpectedEof.into())
}
impl Key for Box<[u8]> {
    fn put(&self, b: &mut Vec<u8>) {
        vput(b, self.len() as u64);
        b.extend_from_slice(self);
    }
    fn get(r: &mut impl Read) -> std::io::Result<Self> {
        let mut w = vec![0; need_v(r)? as usize];
        r.read_exact(&mut w)?;
        Ok(w.into())
    }
    fn size(&self) -> usize {
        self.len() + 16
    }
}
impl Key for (u32, u32) {
    fn put(&self, b: &mut Vec<u8>) {
        vput(b, self.0 as u64);
        vput(b, self.1 as u64);
    }
    fn get(r: &mut impl Read) -> std::io::Result<Self> {
        Ok((need_v(r)? as u32, need_v(r)? as u32))
    }
    fn size(&self) -> usize {
        8
    }
}

/// One (key, run): where its ENDS and OTHERS are in `Sorter::buf`.
struct Entry {
    key: u32,
    run: u32,
    at: u32,
    ends: u32,
    others: u32,
}
/// Takes the entries of a list run by run, and gives them back key by key, each key with its runs in order. It
/// holds at most about `room` bytes: a full part is sorted and goes to a file, and the files are merged.
struct Sorter<K: Key> {
    dir: PathBuf,
    room: usize,
    ids: HashMap<K, u32>,
    keys: Vec<K>,
    key_bytes: usize,
    list: Vec<Entry>,
    buf: Vec<u8>,
    files: Vec<PathBuf>,
}
impl<K: Key> Sorter<K> {
    fn new(dir: &Path, room: usize) -> Sorter<K> {
        Sorter { dir: dir.to_path_buf(), room, ids: HashMap::new(), keys: vec![], key_bytes: 0, list: vec![], buf: vec![], files: vec![] }
    }
    /// The number of a key in the part that is in memory.
    fn id<Q: ?Sized + Hash + Eq>(&mut self, key: &Q, own: impl FnOnce() -> K) -> u32
    where
        K: std::borrow::Borrow<Q>,
    {
        if let Some(i) = self.ids.get(key) {
            return *i;
        }
        let (k, i) = (own(), self.keys.len() as u32);
        self.key_bytes += k.size() * 2 + 48;
        self.keys.push(k.clone());
        self.ids.insert(k, i);
        i
    }
    fn add(&mut self, key: u32, run: u32, ends: &[u8], others: &[u8]) {
        self.list.push(Entry { key, run, at: self.buf.len() as u32, ends: ends.len() as u32, others: others.len() as u32 });
        self.buf.extend_from_slice(ends);
        self.buf.extend_from_slice(others);
    }
    /// Called between two runs: a full part goes to its file.
    fn run_done(&mut self) -> Res<()> {
        if self.buf.len() + self.list.len() * std::mem::size_of::<Entry>() + self.key_bytes >= self.room || self.buf.len() >= 1 << 31 {
            self.flush()?;
        }
        Ok(())
    }
    /// Called between two keys of one run, where each key of the run is added right after it got its number: a full
    /// part goes to its file here too, so the sorter holds no more than its room also when one run has many keys. Only
    /// a part of a megabyte or more: the merge has all files open at once, and with a small room each entry would be
    /// a file (the tests have a room of one byte; before, 160 made-up packs ended with "too many open files").
    fn key_done(&mut self) -> Res<()> {
        if self.buf.len() + self.list.len() * std::mem::size_of::<Entry>() + self.key_bytes >= self.room.max(1 << 20) {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Res<()> {
        if self.list.is_empty() {
            return Ok(());
        }
        let mut order: Vec<u32> = (0..self.keys.len() as u32).collect();
        order.sort_unstable_by(|a, b| self.keys[*a as usize].cmp(&self.keys[*b as usize]));
        let mut rank = vec![0u32; order.len()];
        order.iter().enumerate().for_each(|(i, k)| rank[*k as usize] = i as u32);
        self.list.sort_unstable_by_key(|e| (rank[e.key as usize], e.run));
        let path = self.dir.join(format!("sorted-{}", self.files.len()));
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&path)?);
        let mut b = vec![];
        for group in self.list.chunk_by(|a, b| a.key == b.key) {
            b.clear();
            self.keys[group[0].key as usize].put(&mut b);
            vput(&mut b, group.len() as u64);
            for e in group {
                vput(&mut b, e.run as u64);
                vput(&mut b, e.ends as u64);
                vput(&mut b, e.others as u64);
                b.extend_from_slice(&self.buf[e.at as usize..(e.at + e.ends + e.others) as usize]);
            }
            out.write_all(&b)?;
        }
        out.into_inner().map_err(|e| e.into_error())?;
        self.files.push(path);
        (self.ids, self.keys, self.key_bytes, self.list, self.buf) = (HashMap::new(), vec![], 0, vec![], vec![]);
        Ok(())
    }
    /// The list is not made: its files go.
    fn discard(self) -> Res<()> {
        for p in &self.files {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }
    /// Every key in order: `key(k)`, then `entry(run, ends, others)` for each of its runs in order, then `end()`.
    fn merge(mut self, mut key: impl FnMut(&K) -> Res<()>, mut entry: impl FnMut(u32, &[u8], &[u8]) -> Res<()>, mut end: impl FnMut() -> Res<()>) -> Res<()> {
        self.flush()?;
        let room = (self.room / self.files.len().max(1)).clamp(4 << 10, 256 << 10);
        let mut files = Vec::with_capacity(self.files.len());
        let mut heap = BinaryHeap::new();
        for (i, p) in self.files.iter().enumerate() {
            let mut r = BufReader::with_capacity(room, File::open(p)?);
            heap.push(Reverse((K::get(&mut r)?, i)));
            files.push(r);
        }
        let (mut b, mut same) = (vec![], vec![]);
        while let Some(Reverse((k, i))) = heap.pop() {
            same.clear();
            same.push(i);
            while heap.peek().is_some_and(|x| x.0 .0 == k) {
                same.push(heap.pop().expect("peeked").0 .1);
            }
            key(&k)?;
            // The files are in the order of the runs, and so are the entries of a key in each.
            for &i in &same {
                let r = &mut files[i];
                for _ in 0..need_v(r)? {
                    let (run, ends, others) = (need_v(r)? as u32, need_v(r)? as usize, need_v(r)? as usize);
                    b.resize(ends + others, 0);
                    r.read_exact(&mut b)?;
                    entry(run, &b[..ends], &b[ends..])?;
                }
                // The next key of this file, if it has one.
                let mut one = [0u8];
                if r.read(&mut one)? == 1 {
                    let mut both = one.as_slice().chain(&mut *r);
                    heap.push(Reverse((K::get(&mut both)?, i)));
                }
            }
            end()?;
        }
        drop(files);
        for p in &self.files {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }
}

/// The common keys of a list n >= 2: number -> key, and back.
#[derive(Default)]
struct Level {
    keys: Vec<(u32, u32)>,
    nums: HashMap<(u32, u32), u32>,
}
/// What `grams` finds in a text.
enum Found {
    /// A common key of the last known list ends at a position of this text.
    Below(u32),
    /// A key of the next list ends there.
    Key((u32, u32)),
}
/// All words of a position are known: what ends there, list by list.
fn close(prev: &mut [Vec<u32>], cur: &mut [Vec<u32>], levels: &[Level], out: &mut dyn FnMut(Found)) {
    let n = levels.len() + 1;
    for l in 0..n {
        let (a, b) = cur.split_at_mut(l + 1);
        for x in &prev[l] {
            for y in &a[l] {
                // The two parts of n words have n-2 words in common: with two words at one position they can be others.
                if l > 0 && levels[l - 1].keys[*x as usize].1 != levels[l - 1].keys[*y as usize].0 && !planted(6) {
                    continue;
                }
                if l + 1 == n {
                    out(Found::Key((*x, *y)))
                } else if let Some(k) = levels[l].nums.get(&(*x, *y)) {
                    b[0].push(*k);
                    if l + 2 == n {
                        out(Found::Below(*k))
                    }
                }
            }
        }
    }
    prev.swap_with_slice(cur);
    cur.iter_mut().for_each(Vec::clear);
}
/// The one place that says what a key of list 2, 3, .. is. `levels`: the lists that are known, from list 2 on; `out`
/// gets the keys of the next one, and the common keys of the last known one (of list 1: the common words). `last`:
/// in, for each list the common keys that end at the last position before the text; out, those that end at its last
/// position.
fn grams(text: &str, room: &mut [String; 2], last: &mut Vec<Vec<u32>>, common: &HashMap<Box<[u8]>, u32>, levels: &[Level], out: &mut dyn FnMut(Found)) {
    let n = levels.len() + 1;
    last.resize(n, vec![]);
    let (mut prev, mut cur, mut at) = (std::mem::take(last), vec![vec![]; n], 0); // `at`: one more than the position of `cur`
    each_word::<()>(text, room, |p, w| {
        if at != p + 1 {
            if at > 0 {
                close(&mut prev, &mut cur, levels, out)
            }
            if at != p && !planted(5) {
                prev.iter_mut().for_each(Vec::clear)
            }
            at = p + 1;
        }
        if let Some(c) = common.get(w) {
            cur[0].push(*c);
            if n == 1 {
                out(Found::Below(*c))
            }
        }
        Ok(())
    })
    .expect("no error is made here");
    if at > 0 {
        close(&mut prev, &mut cur, levels, out)
    }
    // A word too long to index at the end has a position and is no word.
    let positions = Words::new(text).last().map_or(0, |w| w.position + 1);
    if positions != at {
        prev.iter_mut().for_each(Vec::clear)
    }
    *last = prev;
}

/// The pages of a list as they are made: packed, one after the other in two temporary files, with their table.
struct Pages<'a> {
    shape: Shape,
    names_to: &'a mut Spill,
    rows_to: &'a mut Spill,
    zip: &'a mut zstd::bulk::Compressor<'static>,
    table: Vec<u8>,
    pages: u64,
    first: Vec<u8>,
    names: Vec<u8>,
    s: [Vec<u8>; 3],
    /// Common keys of the list before this page.
    before: usize,
}
impl Pages<'_> {
    fn full(&self) -> bool {
        self.names.len() + self.s.iter().map(Vec::len).sum::<usize>() >= self.shape.page
    }
    fn close(&mut self, commons: usize) -> Res<()> {
        let rows = self.s.concat();
        within(self.names.len().max(rows.len()), MAX_PAGE, "bytes in a page")?;
        let (zn, zr) = (self.zip.compress(&self.names)?, self.zip.compress(&rows)?);
        if zn.len() > packed_bound(self.names.len()) || zr.len() > packed_bound(rows.len()) {
            return limit("a packed page of a pack would be over the bound of zstd");
        }
        self.table.extend_from_slice(&self.first);
        for x in [self.before + planted(19) as usize, zn.len(), self.names.len(), zr.len(), rows.len(), self.s[0].len(), self.s[1].len()] {
            vput(&mut self.table, x as u64);
        }
        for z in [&zn, &zr] {
            self.table.extend(crc32fast::hash(z).to_le_bytes());
        }
        within(self.table.len(), MAX_TABLE, "bytes in a table of pages")?;
        self.names_to.write(&zn)?;
        self.rows_to.write(&zr)?;
        self.pages += 1;
        self.first.clear();
        self.names.clear();
        self.s.iter_mut().for_each(Vec::clear);
        self.before = commons;
        Ok(())
    }
}

/// What a pass over the runs gets for each run.
struct RunText<'a> {
    run: u32,
    tree: Tree,
    tails: &'a str,
    outs: &'a str,
}

/// A frame: its runs, and the bytes of their heads, rests and outputs.
struct Frame {
    runs: std::ops::Range<usize>,
    head: usize,
    tails: usize,
    outs: usize,
}
impl Frame {
    fn plain(&self) -> usize {
        1 + vlen(self.head as u64) + vlen(self.tails as u64) + self.head + self.tails + self.outs
    }
}

/// A set of rows of the pack.
struct Bits(Vec<u64>);
impl Bits {
    fn new(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }
    fn set(&mut self, i: usize) {
        self.0[i >> 6] |= 1 << (i & 63)
    }
    fn has(&self, i: usize) -> bool {
        self.0[i >> 6] >> (i & 63) & 1 != 0
    }
}

impl Writer {
    /// Calls `f` for each run, in order, with its tree and its texts.
    fn each_run(&mut self, mut f: impl FnMut(RunText) -> Res<()>) -> Res<()> {
        self.bin.flush()?;
        self.bin.file.seek(SeekFrom::Start(0))?;
        let mut r = BufReader::with_capacity(1 << 20, &self.bin.file);
        let mut b = vec![];
        for (i, run) in self.runs.iter().enumerate() {
            b.resize(run.bytes(), 0);
            r.read_exact(&mut b)?;
            let (head, texts) = b.split_at(run.head as usize);
            let (tails, outs) = std::str::from_utf8(texts).expect("whole texts").split_at(run.tails as usize);
            f(RunText { run: i as u32, tree: Tree::read(head, run.rows as usize), tails, outs })?;
        }
        Ok(())
    }
    /// The plain bytes of a frame: the mask, the lengths, all heads, all rests, all outputs.
    fn frame(&mut self, f: &Frame, raw: &mut Vec<u8>, to: &mut Vec<u8>) -> Res<()> {
        let runs = &self.runs[f.runs.clone()];
        raw.resize(f.head + f.tails + f.outs, 0);
        self.bin.read(runs[0].at, raw)?;
        to.clear();
        to.push(runs.iter().fold(0, |m, r| m | r.special));
        vput(to, f.head as u64);
        vput(to, f.tails as u64);
        for part in 0..3 {
            let mut at = 0;
            for r in runs {
                let (a, n) = [(0, r.head), (r.head, r.tails), (r.head + r.tails, r.outs)][part];
                to.extend_from_slice(&raw[at + a as usize..][..n as usize]);
                at += r.bytes();
            }
        }
        Ok(())
    }

    /// Writes the pack `id`, generation `generation`, to `path`: written, flushed to the drive, closed. On an
    /// error no file is left. A file that is there already is an error, and that file stays as it is.
    pub fn finish(mut self, path: &Path, id: u64, generation: u32) -> Res<Made> {
        if !self.trace.ended && self.trace.given > 0 {
            self.drop_trace()?;
        }
        // A new file, never one that is there: a name of a pack is never used twice (design 4), and a file that is
        // there can be a published pack. `File::create` cut it to no bytes, and an error then removed it.
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        let made = self.write(file, id, generation);
        if made.is_err() {
            // Only the file that this call made.
            let _ = std::fs::remove_file(path);
        }
        made
    }

    fn write(&mut self, file: File, id: u64, generation: u32) -> Res<Made> {
        let shape = self.shape;
        let mut made = Made { rows: self.rows, runs: self.runs.len() as u32, new_text: self.new_text, ..Made::default() };
        within(self.rows as usize, MAX_PACK_ROWS, "rows")?;
        // 1. The frames: whole runs, until there is enough new text or the next run does not fit.
        let (mut frames, mut from): (Vec<Frame>, usize) = (vec![], 0);
        while from < self.runs.len() {
            let mut f = Frame { runs: from..from, head: 0, tails: 0, outs: 0 };
            while f.runs.end < self.runs.len() && (f.runs.is_empty() || (f.tails + f.outs < shape.frame && f.runs.len() < MAX_FRAME_RUNS)) {
                let r = &self.runs[f.runs.end];
                if !f.runs.is_empty() && FRAME_HEAD + f.head + f.tails + f.outs + r.bytes() > MAX_FRAME {
                    break;
                }
                (f.head, f.tails, f.outs) = (f.head + r.head as usize, f.tails + r.tails as usize, f.outs + r.outs as usize);
                f.runs.end += 1;
            }
            within(f.plain(), MAX_FRAME, "bytes in a frame")?;
            within(f.runs.len(), MAX_FRAME_RUNS, "runs in a frame")?;
            within(self.runs[f.runs.clone()].iter().map(|r| r.rows).max().unwrap_or(0) as usize, MAX_RUN_ROWS, "rows in a run")?;
            from = f.runs.end;
            frames.push(f);
        }
        let n = frames.len();
        made.frames = n as u32;
        made.largest_frame = frames.iter().map(Frame::plain).max().unwrap_or(0);
        // 2. The start text: pieces of frames spread over the pack, from another place each time (the starts of the
        // runs are all alike).
        let size = shape.start_text.min(self.new_text as usize / 16).min(MAX_START);
        let (mut start, mut raw, mut plain) = (vec![], vec![], vec![]);
        if n > 0 {
            let parts = (size / 32768).clamp(1, n);
            for k in 0..parts {
                self.frame(&frames[k * n / parts], &mut raw, &mut plain)?;
                let each = plain.len().min(size / parts);
                let from = (plain.len() - each) * (k * 7 % 16) / 15;
                start.extend_from_slice(&plain[from..from + each]);
            }
        }
        // zstd would read such a start as a dictionary of its own making. What is in the start text is free.
        while start.starts_with(&TRAINED) {
            start.remove(0);
        }
        within(start.len(), MAX_START, "bytes in the start text")?;
        made.start_text = start.len();
        // 3. The frames, packed, straight into the file; and the directory.
        let mut out = Out { file: BufWriter::with_capacity(1 << 20, file), at: 0, foot: Footer { format: FORMAT, schema: crate::span::SCHEMA_VERSION, tokenizer: if planted(40) { TOKENIZER - 1 } else { TOKENIZER }, start_in: START_HERE, id, generation, rows: self.rows, runs: self.runs.len() as u32, frames: n as u32, parts: vec![] } };
        let mut directory = vec![];
        {
            let dictionary = (!start.is_empty()).then(|| zstd::dict::EncoderDictionary::copy(&start, shape.level));
            let mut zip = match &dictionary {
                Some(d) => zstd::bulk::Compressor::with_prepared_dictionary(d)?,
                None => zstd::bulk::Compressor::new(shape.level)?,
            };
            let (mut crc, mut len, mut time) = (crc32fast::Hasher::new(), 0u64, 0i64);
            for f in &frames {
                self.frame(f, &mut raw, &mut plain)?;
                let z = zip.compress(&plain)?;
                if z.len() > packed_bound(plain.len()) {
                    return limit("a packed frame of a pack would be over the bound of zstd");
                }
                crc.update(&z);
                out.file.write_all(&z)?;
                len += z.len() as u64;
                // A run whose rows are all empty has no time (`first` is after `last`).
                let of = &self.runs[if planted(12) { f.runs.start..f.runs.start + 1 } else { f.runs.clone() }];
                let (lo, hi) = of.iter().filter(|r| r.first <= r.last).map(|r| (r.first, r.last)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or((time, time));
                for x in [z.len() as u64, plain.len() as u64, f.runs.len() as u64, zig(lo.wrapping_sub(time)), hi.wrapping_sub(lo) as u64] {
                    vput(&mut directory, x);
                }
                time = lo;
                directory.extend(crc32fast::hash(&z).to_le_bytes());
                within(directory.len(), MAX_TABLE, "bytes in the directory")?;
            }
            out.part(FRAMES, 0, crc.finalize() ^ planted(16) as u32, len, 0);
            made.packed_frames = len;
        }
        drop((raw, plain));
        for r in &self.runs {
            vput(&mut directory, r.rows as u64);
            vput(&mut directory, r.main as u64 + (planted(17) && r.main + 1 < r.rows) as u64);
        }
        within(directory.len(), MAX_TABLE, "bytes in the directory")?;
        let frame_starts: Vec<u32> = frames.iter().map(|f| f.runs.start as u32).collect();
        drop(frames);
        let mut zip = zstd::bulk::Compressor::new(shape.level)?;
        // 4. List 1: every word of every row, with the rows that have it.
        let (mut word_names, mut word_rows) = (Spill::new(&self.dir.join("word-names"))?, Spill::new(&self.dir.join("word-rows"))?);
        let mut sorter: Sorter<Box<[u8]>> = Sorter::new(&self.dir, shape.chunk);
        let mut work = Work::default();
        self.each_run(|r| {
            let n = r.tree.nodes.len() as u32;
            let (mut last, mut occ) = ((NONE, usize::MAX), std::mem::take(&mut work.words));
            let mut word = |p: usize, w: &[u8], src: u32, sorter: &mut Sorter<Box<[u8]>>| {
                // A wrong writer (a test): of two words at one position only the first.
                if planted(14) && (src, p) == last {
                    return;
                }
                last = (src, p);
                occ.push((sorter.id(w, || w.into()), src));
            };
            for (i, node) in r.tree.nodes.iter().enumerate() {
                each_word::<()>(&r.tails[node.from as usize..node.to as usize], &mut work.room, |p, w| Ok(word(p, w, i as u32, &mut sorter))).expect("no error is made here");
            }
            for (i, row) in r.tree.rows.iter().enumerate() {
                if !planted(1) || i % 3 != 2 {
                    each_word::<()>(&r.outs[row.1 as usize..row.2 as usize], &mut work.room, |p, w| Ok(word(p, w, n + i as u32, &mut sorter))).expect("no error is made here");
                }
            }
            occ.sort_unstable();
            occ.dedup();
            let rows = r.tree.rows.len();
            let main = if planted(3) { 0 } else { r.tree.main };
            for of in occ.chunk_by(|a, b| a.0 == b.0) {
                work.set.clear();
                work.set.resize(r.tree.w, 0);
                of.iter().for_each(|o| r.tree.add(o.1, &mut work.set));
                work.has.clear();
                let all = planted(21) && of[0].0 % 7 == 3; // a wrong writer: some words are in every row of their run
                work.has.extend((0..rows).map(|i| all || work.set[i >> 6] >> (i & 63) & 1 != 0));
                work.code(main);
                sorter.add(of[0].0, r.run, &work.ends, &work.others);
            }
            occ.clear();
            work.words = occ;
            sorter.run_done()
        })?;
        let mut common: HashMap<Box<[u8]>, u32> = HashMap::new();
        let mut pages = Pages { shape, names_to: &mut word_names, rows_to: &mut word_rows, zip: &mut zip, table: vec![], pages: 0, first: vec![], names: vec![], s: Default::default(), before: 0 };
        let name = |last: Option<&Box<[u8]>>, w: &Box<[u8]>, out: &mut Vec<u8>| {
            let same = last.map_or(0, |l| lcp(l, w));
            vput(out, same as u64);
            vput(out, (w.len() - same) as u64);
            out.extend_from_slice(&w[same..]);
        };
        let (mut word_bytes, mut full) = (0usize, false);
        let room = |w: &Box<[u8]>| {
            full |= word_bytes + w.len() + COMMON_WORD > shape.room.common_words;
            if full {
                made.common_left_out[0] += 1;
            } else {
                word_bytes += w.len() + COMMON_WORD;
            }
            !full
        };
        let (keys, entries) = list(sorter, &mut pages, &frame_starts, true, name, room, |w, num| {
            within(w.len(), MAX_WORD, "bytes in a word")?;
            if let Some(n) = num {
                common.insert(w.clone(), n);
            }
            Ok(())
        })?;
        (made.words, made.common_words, made.word_runs) = (keys, common.len() as u64, entries);
        let mut word_table = vec![];
        vput(&mut word_table, pages.pages);
        word_table.extend_from_slice(&pages.table);
        within(word_table.len(), MAX_TABLE, "bytes in a table of pages")?;
        if planted(9) && common.len() > 3 {
            // two common words change their numbers after the list is written
            let mut two: Vec<&mut u32> = common.values_mut().filter(|n| **n < 2).collect();
            if let [a, b] = &mut two[..] {
                std::mem::swap(*a, *b);
            }
        }
        // 5. Lists 2, 3, ..: every key of common keys of the list before that follow each other; of a common key the
        // rows, told from the rows that have both of its parts; of every other key the runs.
        let (mut key_names, mut key_rows) = (Spill::new(&self.dir.join("key-names"))?, Spill::new(&self.dir.join("key-rows"))?);
        let (mut levels, mut key_table, mut most): (Vec<Level>, Vec<u8>, u64) = (vec![], vec![], u64::MAX);
        (work.below, work.keys) = (Once::new(shape.room.run_entries), Once::new(shape.room.run_entries));
        // The common keys of all longer lists so far, and for each run its different keys of all longer lists so far.
        let (mut common_keys, mut run_keys) = (0usize, vec![0u32; self.runs.len()]);
        for nth in 2..=shape.depth {
            let mut sorter: Sorter<(u32, u32)> = Sorter::new(&self.dir, shape.chunk);
            let mut over = false;
            self.each_run(|r| {
                if over {
                    return Ok(());
                }
                let n = r.tree.nodes.len() as u32;
                let (mut below, mut keys) = (std::mem::take(&mut work.below), std::mem::take(&mut work.keys));
                // For each node, what ends at its last position.
                let mut ends: Vec<Vec<Vec<u32>>> = Vec::with_capacity(r.tree.nodes.len());
                for (i, node) in r.tree.nodes.iter().enumerate() {
                    let mut last = if node.parent == NONE || planted(4) { vec![] } else { ends[node.parent as usize].clone() };
                    grams(&r.tails[node.from as usize..node.to as usize], &mut work.room, &mut last, &common, &levels, &mut |f| match f {
                        Found::Below(k) => below.push((k, i as u32)),
                        Found::Key(k) => keys.push((k, i as u32)),
                    });
                    ends.push(last);
                }
                for (i, row) in r.tree.rows.iter().enumerate() {
                    grams(&r.outs[row.1 as usize..row.2 as usize], &mut work.room, &mut vec![], &common, &levels, &mut |f| match f {
                        Found::Below(k) => below.push((k, n + i as u32)),
                        Found::Key(k) => keys.push((k, n + i as u32)),
                    });
                }
                drop(ends);
                // A key stands in `keys` once for each position that has it, until the list is full: then its repeats
                // go (`Once`). A run with more different entries than the list may hold ends the lists.
                match (below.sorted(), keys.sorted()) {
                    (Some(below), Some(keys)) => {
                let (rows, w) = (r.tree.rows.len(), r.tree.w);
                // The rows that have a common key of the list before.
                let part = |k: u32, set: &mut Vec<u64>| {
                    set.clear();
                    set.resize(w, 0);
                    let from = below.partition_point(|x| x.0 < k);
                    below[from..].iter().take_while(|x| x.0 == k).for_each(|x| r.tree.add(x.1, set));
                };
                let mut x = u32::MAX;
                for of in keys.chunk_by(|a, b| a.0 == b.0) {
                    let key = of[0].0;
                    work.set.clear();
                    work.set.resize(w, 0);
                    of.iter().for_each(|o| r.tree.add(o.1, &mut work.set));
                    if key.0 != x {
                        x = key.0;
                        part(x, &mut work.first);
                    }
                    part(key.1, &mut work.second);
                    // Of the rows that can have the key (they have both parts): which have it, and how many of them
                    // are before the main tree.
                    let (mut m, bit) = (0, |b: &[u64], i: usize| b[i >> 6] >> (i & 63) & 1 != 0);
                    work.has.clear();
                    for i in (0..rows).filter(|i| planted(7) || (bit(&work.first, *i) && bit(&work.second, *i))) {
                        m += (i < r.tree.main) as usize;
                        work.has.push(bit(&work.set, i) || planted(20));
                    }
                    work.code(m);
                    let id = sorter.id(&key, || key);
                    sorter.add(id, r.run, &work.ends, &work.others);
                    // A full part goes to its file in the middle of a run too: a key comes once in a run.
                    sorter.key_done()?;
                    run_keys[r.run as usize] += 1;
                }
                // The check holds the keys of a run that are not common, of all lists at once.
                over |= run_keys[r.run as usize] as usize > shape.room.run_keys;
                    }
                    _ => over = true,
                }
                (below.clear(), keys.clear());
                (work.below, work.keys) = (below, keys);
                if over {
                    return Ok(());
                }
                sorter.run_done()
            })?;
            if over {
                sorter.discard()?;
                (made.lists_left_out, made.lists_over_room) = (true, true);
                break;
            }
            let (names_before, rows_before) = (key_names.len(), key_rows.len());
            let mut pages = Pages { shape, names_to: &mut key_names, rows_to: &mut key_rows, zip: &mut zip, table: vec![], pages: 0, first: vec![], names: vec![], s: Default::default(), before: 0 };
            let name = |last: Option<&(u32, u32)>, k: &(u32, u32), out: &mut Vec<u8>| {
                let l = last.copied().unwrap_or((0, 0));
                vput(out, (k.0 - l.0) as u64);
                vput(out, if k.0 == l.0 { k.1 - l.1 } else { k.1 } as u64);
            };
            let mut level = Level::default();
            let room = |_: &(u32, u32)| {
                if common_keys >= shape.room.common_keys {
                    made.common_left_out[1] += 1;
                    return false;
                }
                common_keys += 1;
                true
            };
            let (keys, entries) = list(sorter, &mut pages, &frame_starts, false, name, room, |k, num| {
                if let Some(n) = num {
                    level.nums.insert(*k, n);
                    level.keys.push(*k);
                }
                Ok(())
            })?;
            // A word after the letters `\n` stands there twice, with and without the `n`. In a text of such words
            // alone each list has twice the keys of the one before. So a list with more keys than list 2 is left
            // out, and all later ones.
            if nth == 2 {
                most = keys
            } else if keys > most {
                key_names.truncate(names_before)?;
                key_rows.truncate(rows_before)?;
                made.lists_left_out = true;
                break;
            }
            vput(&mut key_table, pages.pages);
            key_table.extend_from_slice(&pages.table);
            within(key_table.len(), MAX_TABLE, "bytes in a table of pages")?;
            made.lists.push([keys, level.keys.len() as u64, entries]);
            levels.push(level);
        }
        within(levels.len(), MAX_LISTS, "lists")?;
        let mut head = vec![];
        vput(&mut head, levels.len() as u64);
        vput(&mut head, KEY_KIND);
        key_table.splice(..0, head);
        within(key_table.len(), MAX_TABLE, "bytes in a table of pages")?;
        drop((levels, common, work));
        // 6. The popular blocks. A block that has no room is left out: the answers are right without it, and a pack
        // must not fail for it.
        let (mut blocks, mut count) = (vec![], 0u32);
        let first_rows: Vec<u32> = self.runs.iter().scan(0, |at, r| Some(std::mem::replace(at, *at + r.rows))).collect();
        for (text, of) in self.popular(&first_rows)? {
            let mut one = vec![];
            vput(&mut one, text.len() as u64);
            one.extend_from_slice(&text);
            let (mut s, mut runs, mut next): ([Vec<u8>; 3], u64, usize) = (Default::default(), 0, 0);
            for (r, run) in self.runs.iter().enumerate() {
                let has: Vec<bool> = (0..run.rows).map(|i| of.has((first_rows[r] + i) as usize)).collect();
                if !has.contains(&true) {
                    continue;
                }
                vput(&mut s[0], (r - next) as u64);
                (next, runs) = (r + 1, runs + 1);
                let [_, x, y] = &mut s;
                code(&has, run.main as usize, x, y);
            }
            for x in [runs as usize, s[0].len(), s[1].len(), s[2].len()] {
                vput(&mut one, x as u64);
            }
            s.iter().for_each(|x| one.extend_from_slice(x));
            if count as usize == MAX_BLOCKS || 2 + blocks.len() + one.len() > shape.blocks.min(MAX_TABLE) {
                continue;
            }
            blocks.extend_from_slice(&one);
            count += 1;
        }
        let mut head = vec![];
        vput(&mut head, count as u64);
        blocks.splice(..0, head);
        made.blocks = count;
        // 7. The other parts, in the order of section 3.2: one read of the end of the file has all that an open needs.
        out.copy(WORD_NAMES, 0, &mut word_names)?;
        out.copy(WORD_ROWS, 0, &mut word_rows)?;
        if shape.depth > 1 {
            out.copy(KEY_NAMES, SKIP, &mut key_names)?;
            out.copy(KEY_ROWS, SKIP, &mut key_rows)?;
            out.block(KEY_PAGES, SKIP, &key_table, MAX_TABLE, &mut zip)?;
        }
        if count > 0 {
            out.block(BLOCKS, SKIP, &blocks, MAX_TABLE, &mut zip)?;
        }
        out.block(START, 0, &start, MAX_START, &mut zip)?;
        out.block(WORD_PAGES, 0, &word_table, MAX_TABLE, &mut zip)?;
        out.block(DIRECTORY, 0, &directory, MAX_TABLE, &mut zip)?;
        let foot = out.foot.bytes();
        within(foot.len() - TAIL, MAX_FOOTER, "bytes in the footer")?;
        out.file.write_all(&foot)?;
        out.file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        for p in &out.foot.parts {
            made.parts[p.kind as usize] = p.len;
        }
        made.bytes = out.at + foot.len() as u64;
        Ok(made)
    }
}

/// Buffers of a pass over the runs, used again for each run.
#[derive(Default)]
struct Work {
    room: [String; 2],
    words: Vec<(u32, u32)>,
    below: Once<(u32, u32)>,
    keys: Once<((u32, u32), u32)>,
    set: Vec<u64>,
    first: Vec<u64>,
    second: Vec<u64>,
    has: Vec<bool>,
    ends: Vec<u8>,
    others: Vec<u8>,
}
impl Work {
    /// `has` as ENDS and OTHERS.
    fn code(&mut self, m: usize) {
        self.ends.clear();
        self.others.clear();
        code(&self.has, m, &mut self.ends, &mut self.others);
    }
}

/// One list from its sorted entries: its pages go to `pages`. `found(key, its number if it is common)` for each
/// key in order. Gives the keys and the (key, run) pairs.
///
/// A page of names: for each key its name (`name`: told from the key before it on the page), then (how many runs have
/// it) * 2 + (it is common). A page of rows: three streams, each with all keys of the page: the distance to the next
/// run with the key, ENDS, OTHERS; of a longer key that is not common only the first.
///
/// `room(key)`: may one more key be common? Which keys are common is free (3.7), so the writer marks no more than it
/// and the check can hold: from the first key in the order of the list that has no room, no key is common.
fn list<K: Key>(sorter: Sorter<K>, pages: &mut Pages, frame_starts: &[u32], words: bool, name: impl Fn(Option<&K>, &K, &mut Vec<u8>), mut room: impl FnMut(&K) -> bool, mut found: impl FnMut(&K, Option<u32>) -> Res<()>) -> Res<(u64, u64)> {
    // The state of the key that is read now; `pages` and `st` are shared by the three steps of the merge.
    struct State<K> {
        last: Option<K>,
        key: Option<K>,
        s: [Vec<u8>; 3],
        next: u32,
        runs: u64,
        frames: usize,
        frame: usize,
        commons: u32,
        keys: u64,
        entries: u64,
    }
    let st = std::cell::RefCell::new(State::<K> { last: None, key: None, s: Default::default(), next: 0, runs: 0, frames: 0, frame: usize::MAX, commons: 0, keys: 0, entries: 0 });
    let pages = std::cell::RefCell::new(pages);
    sorter.merge(
        |k| {
            let st = &mut *st.borrow_mut();
            (st.key, st.next, st.runs, st.frames, st.frame) = (Some(k.clone()), 0, 0, 0, usize::MAX);
            st.s.iter_mut().for_each(Vec::clear);
            Ok(())
        },
        |run, ends, others| {
            let st = &mut *st.borrow_mut();
            vput(&mut st.s[0], (run - st.next) as u64);
            (st.next, st.runs) = (run + 1, st.runs + 1);
            let f = frame_starts.partition_point(|s| *s <= run) - 1;
            if f != st.frame {
                (st.frame, st.frames) = (f, st.frames + 1);
            }
            st.s[1].extend_from_slice(ends);
            st.s[2].extend_from_slice(others);
            Ok(())
        },
        || {
            let st = &mut *st.borrow_mut();
            let pages = &mut **pages.borrow_mut();
            let key = st.key.take().expect("a key was read");
            let is = st.frames * pages.shape.every >= frame_starts.len() && room(&key);
            // A wrong writer: a key that is not common and in one run only is left out of its list.
            if planted(8) && !words && !is && st.runs == 1 && st.keys % 3 == 1 {
                st.keys += 1;
                return Ok(());
            }
            if pages.names.is_empty() {
                name(None, &key, &mut pages.first);
            }
            name(st.last.as_ref(), &key, &mut pages.names);
            vput(&mut pages.names, st.runs * 2 + is as u64);
            if planted(10) && !words && !is && st.runs > 1 {
                // a run of a key that is not common is left out
                let mut b = st.s[0].as_slice();
                let first = vget(&mut b).expect("made here");
                let second = vget(&mut b).expect("made here");
                let mut s = vec![];
                vput(&mut s, first + second + 1);
                s.extend_from_slice(b);
                st.s[0] = s;
                let at = pages.names.len() - vlen(st.runs * 2);
                pages.names.truncate(at);
                vput(&mut pages.names, (st.runs - 1) * 2);
            }
            pages.s[0].extend_from_slice(&st.s[0]);
            if words || is {
                pages.s[1].extend_from_slice(&st.s[1]);
                pages.s[2].extend_from_slice(&st.s[2]);
            }
            found(&key, is.then_some(st.commons))?;
            st.commons += is as u32;
            (st.keys, st.entries) = (st.keys + 1, st.entries + st.runs);
            st.last = Some(key);
            if pages.full() {
                pages.close(st.commons as usize)?;
                st.last = None;
            }
            Ok(())
        },
    )?;
    let (st, pages) = (st.into_inner(), pages.into_inner());
    if !pages.names.is_empty() {
        pages.close(st.commons as usize)?;
    }
    Ok((st.keys, st.entries))
}

/// The file as it grows: the place of the next part, and the footer so far.
struct Out {
    file: BufWriter<File>,
    at: u64,
    foot: Footer,
}
impl Out {
    fn part(&mut self, kind: u16, flags: u16, crc: u32, len: u64, plain: u64) {
        self.foot.parts.push(Piece { kind, flags, crc, at: self.at, len, plain });
        self.at += len;
    }
    /// A part that is one packed block.
    fn block(&mut self, kind: u16, flags: u16, plain: &[u8], most: usize, zip: &mut zstd::bulk::Compressor) -> Res<()> {
        within(plain.len(), most, "bytes in a table")?;
        let z = zip.compress(plain)?;
        if z.len() > packed_bound(plain.len()) {
            return limit("a packed part of a pack would be over the bound of zstd");
        }
        self.file.write_all(&z)?;
        self.part(kind, flags, crc32fast::hash(&z), z.len() as u64, plain.len() as u64);
        Ok(())
    }
    /// A part that is the whole of a temporary file.
    fn copy(&mut self, kind: u16, flags: u16, from: &mut Spill) -> Res<()> {
        from.flush()?;
        from.file.seek(SeekFrom::Start(0))?;
        let (mut crc, mut b, mut left) = (crc32fast::Hasher::new(), vec![0; 1 << 20], from.flushed);
        while left > 0 {
            let n = left.min(b.len() as u64) as usize;
            from.file.read_exact(&mut b[..n])?;
            crc.update(&b[..n]);
            self.file.write_all(&b[..n])?;
            left -= n as u64;
        }
        self.part(kind, flags, crc.finalize(), from.flushed, 0);
        Ok(())
    }
}

// ---- the popular blocks ----

/// The lines of the first `LINES` bytes of a text: (start, end), each with its line break.
fn lines(t: &[u8]) -> Vec<(u32, u32)> {
    let (mut v, mut at) = (vec![], 0);
    for (i, c) in t.iter().take(LINES).enumerate() {
        if *c == b'\n' {
            v.push((at, i as u32 + 1));
            at = i as u32 + 1;
        }
    }
    v
}
/// The lines that a text has once: line -> its place.
fn once(t: &[u8]) -> HashMap<&[u8], u32> {
    let mut n: HashMap<&[u8], (u32, u32)> = HashMap::new();
    for (a, z) in lines(t) {
        n.entry(&t[a as usize..z as usize]).or_insert((a, 0)).1 += 1;
    }
    n.into_iter().filter(|x| x.1 .1 == 1).map(|x| (x.0, x.1 .0)).collect()
}
/// Where each line of the model is in `t` (NONE: not there): first the lines that are there once in both, then from
/// line to line forward and back, as long as the text is the same.
fn places(model: &[u8], ml: &[(u32, u32)], mine: &HashMap<&[u8], u32>, t: &[u8]) -> Vec<u32> {
    let by = once(t);
    let line = |i: usize| &model[ml[i].0 as usize..ml[i].1 as usize];
    let mut p: Vec<u32> = (0..ml.len()).map(|i| by.get(line(i)).copied().filter(|_| mine.contains_key(line(i))).unwrap_or(NONE)).collect();
    for i in 1..ml.len() {
        if p[i] == NONE && p[i - 1] != NONE {
            let at = p[i - 1] + ml[i - 1].1 - ml[i - 1].0;
            if t[at as usize..].starts_with(line(i)) {
                p[i] = at
            }
        }
    }
    for i in (1..ml.len()).rev() {
        let x = line(i - 1);
        if p[i - 1] == NONE && p[i] != NONE && p[i] as usize >= x.len() && t[..p[i] as usize].ends_with(x) && (p[i] as usize == x.len() || t[p[i] as usize - x.len() - 1] == b'\n') {
            p[i - 1] = p[i] - x.len() as u32
        }
    }
    p
}

/// A block of lines of a model that the same runs have, one line right after the other.
struct Block {
    /// Its lines in the model.
    lines: (usize, usize),
    /// What the first of these runs has before and after it, at most `AROUND` bytes, and how much of it all have.
    before: Vec<u8>,
    after: Vec<u8>,
    a: usize,
    b: usize,
    seen: bool,
    /// The block alone, and with what is around it: the text, and its number in the list of all blocks.
    texts: Vec<(Vec<u8>, usize, usize)>,
}

impl Writer {
    /// The start of the input of the first row of the main tree of a run: at most `FIRST` bytes.
    fn first(&mut self, run: usize, to: &mut Vec<u8>) -> Res<()> {
        let r = &self.runs[run];
        to.resize((r.root_len as usize).min(FIRST), 0);
        let at = r.at + r.head as u64 + r.root_at as u64;
        self.bin.read(at, to)
    }

    /// The blocks of lines that the first input of the main tree has in at least 1 of 20 runs (a system prompt, the
    /// fixed parts of a task), and for each the rows that have it: those whose input starts as that first one up to
    /// the end of the block. A block starts and ends right after a line break, so its words are the words of every
    /// text that has it. Gives each text with its rows.
    fn popular(&mut self, first_rows: &[u32]) -> Res<Vec<(Vec<u8>, Bits)>> {
        let (runs, rows) = (self.runs.len(), self.rows as usize);
        let mut groups: HashMap<u128, Vec<u32>> = HashMap::new(); // runs whose first input starts with the same 256 bytes
        for (i, r) in self.runs.iter().enumerate().filter(|x| x.1.root_len >= 256) {
            groups.entry(r.group).or_default().push(i as u32);
        }
        let mut groups: Vec<Vec<u32>> = groups.into_values().filter(|g| g.len() >= 2 && g.len() * 20 >= runs).collect();
        groups.sort();
        let mut out: Vec<(Vec<u8>, Bits)> = vec![];
        let mut index: HashMap<Vec<u8>, usize> = HashMap::new();
        let (mut model, mut t, mut raw) = (vec![], vec![], vec![]);
        for g in groups {
            // The prompt can have variants: after the first run as the model, the next one that has little of its blocks.
            let (mut next, mut has) = (Some(g[0]), vec![0usize; g.len()]); // `has`: the bytes of the blocks of each run
            for _ in 0..4 {
                let Some(m) = next else { break };
                self.first(m as usize, &mut model)?;
                let ml = lines(&model);
                let mine = once(&model);
                // Pass A. Where a block ends: a run has the line before and not this one right after it, or it has
                // this one and not the line before.
                let (mut border, mut with) = (vec![false; ml.len() + 1], vec![0usize; ml.len()]);
                for &k in &g {
                    self.first(k as usize, &mut t)?;
                    let p = places(&model, &ml, &mine, &t);
                    for j in 0..ml.len() {
                        with[j] += (p[j] != NONE) as usize;
                        if j > 0 && if p[j - 1] == NONE { p[j] != NONE } else { p[j] != p[j - 1] + ml[j - 1].1 - ml[j - 1].0 } {
                            border[j] = true;
                        }
                    }
                }
                let (mut blocks, mut i) = (vec![], 0);
                while i < ml.len() {
                    let mut j = i + 1;
                    while j < ml.len() && !border[j] {
                        j += 1;
                    }
                    if with[i] >= 2 && with[i] * 20 >= runs {
                        blocks.push(Block { lines: (i, j), before: vec![], after: vec![], a: AROUND, b: AROUND, seen: false, texts: vec![] });
                    }
                    i = j;
                }
                let text_of = |b: &Block| ml[b.lines.0].0 as usize..ml[b.lines.1 - 1].1 as usize;
                // Pass B. What all runs of a block have around it, from sign to sign: a phrase can go over its border.
                for &k in &g {
                    if blocks.is_empty() {
                        break;
                    }
                    self.first(k as usize, &mut t)?;
                    let p = places(&model, &ml, &mine, &t);
                    for b in blocks.iter_mut() {
                        let (at, len) = (p[b.lines.0] as usize, text_of(b).len());
                        if p[b.lines.0] == NONE {
                            continue;
                        }
                        let (x, y) = (&t[..at], &t[at + len..]);
                        if !b.seen {
                            (b.before, b.after, b.seen) = (x[x.len() - x.len().min(AROUND)..].to_vec(), y[..y.len().min(AROUND)].to_vec(), true);
                        }
                        b.a = b.before.iter().rev().zip(x.iter().rev()).take(b.a).take_while(|(a, b)| a == b).count();
                        b.b = lcp(&b.after[..b.b.min(b.after.len())], y);
                    }
                }
                for b in blocks.iter_mut() {
                    let (before, base) = (&b.before[b.before.len() - b.a..], &model[text_of(b)]);
                    let a = before.iter().position(|c| plain(*c)).map_or(0, |i| b.a - i - 1);
                    let z = b.after[..b.b].iter().rposition(|c| plain(*c)).map_or(0, |i| i + 1);
                    for (a, z) in [(0, 0), (a, z)].into_iter().take(if a + z > 0 { 2 } else { 1 }) {
                        let text = [&b.before[b.before.len() - a..], base, &b.after[..z]].concat();
                        if text.len() < 64 {
                            continue;
                        }
                        let n = match index.get(&text) {
                            Some(n) => *n,
                            None => {
                                // Too many blocks to try: the later ones are left out.
                                if (out.len() + 1) * rows.div_ceil(8) > BLOCK_SETS {
                                    continue;
                                }
                                index.insert(text.clone(), out.len());
                                out.push((text.clone(), Bits::new(rows)));
                                out.len() - 1
                            }
                        };
                        b.texts.push((text, a, n));
                    }
                }
                // Pass C. The rows of each run that start as its first input, up to the end of the block.
                for (at, &k) in g.iter().enumerate() {
                    if blocks.iter().all(|b| b.texts.is_empty()) {
                        break;
                    }
                    self.first(k as usize, &mut t)?;
                    let p = places(&model, &ml, &mine, &t);
                    if blocks.iter().all(|b| p[b.lines.0] == NONE || b.texts.is_empty()) {
                        continue;
                    }
                    let run = self.runs[k as usize].clone();
                    raw.resize(run.bytes(), 0);
                    self.bin.read(run.at, &mut raw)?;
                    let tree = Tree::read(&raw[..run.head as usize], run.rows as usize);
                    let rests = &raw[run.head as usize..(run.head + run.tails) as usize];
                    let same = tree.common(rests, &rests[run.root_at as usize..][..t.len()]);
                    for b in blocks.iter().filter(|b| p[b.lines.0] != NONE) {
                        for (text, a, n) in &b.texts {
                            if *a == 0 && text.len() == text_of(b).len() {
                                has[at] += text.len();
                            }
                            let end = p[b.lines.0] as usize - a + text.len();
                            for (x, s) in same.iter().enumerate() {
                                if *s as usize >= end || (planted(15) && x == 0) {
                                    out[*n].1.set((first_rows[k as usize] as usize) + x);
                                }
                            }
                        }
                    }
                }
                let all = has.iter().copied().max().unwrap_or(0);
                next = (0..g.len()).find(|k| has[*k] * 2 < all).map(|k| g[k]);
            }
        }
        // The other trees of every run: a row that starts one, with the block after a plain sign.
        if !out.is_empty() {
            for k in 0..runs {
                if !self.runs[k].other_roots {
                    continue;
                }
                let run = self.runs[k].clone();
                raw.resize(run.bytes(), 0);
                self.bin.read(run.at, &mut raw)?;
                let tree = Tree::read(&raw[..run.head as usize], run.rows as usize);
                let rests = &raw[run.head as usize..(run.head + run.tails) as usize];
                for (x, &(d, start, at, len)) in tree.heads.iter().enumerate() {
                    // a row that starts a tree and has an input, but not the main tree
                    if (d != 0 && start != 0) || len == 0 || x == tree.main {
                        continue;
                    }
                    let root = std::str::from_utf8(&rests[at as usize..(at + len) as usize]).expect("a rest is UTF-8");
                    for (text, bits) in out.iter_mut().filter(|o| o.0.len() <= root.len()) {
                        let find = std::str::from_utf8(text).expect("cut after an ASCII sign");
                        let Some(at) = root.match_indices(find).map(|x| x.0).find(|a| *a == 0 || plain(root.as_bytes()[a - 1])) else { continue };
                        let same = tree.common(rests, &root.as_bytes()[..at + text.len()]);
                        for (x, s) in same.iter().enumerate() {
                            if *s as usize >= at + text.len() {
                                bits.set(first_rows[k] as usize + x);
                            }
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}
