//! The search inside packs, with no store (gate 6a; `crates/core/docs/pack-design.md`, sections 8.1 to 8.3 and 8.7).
//!
//! It counts the rows of a set of open pack files that meet a `Filter` of the engine. Facts for the next builder:
//! `crates/core/docs/agent-pack-search.md`.
//!
//! HOW. A filter becomes a tree (`Cond`). For one pack every condition gives two sets of rows: SURE (the row meets
//! it) and MAY (sure, or only the text can say). They come from the lists of the pack, the frame times of its
//! directory and the caller (`Rows`). Then only the rows that are MAY and not SURE open their frame, and the words
//! of their texts decide: those near the bytes of one word of each part (`Anchor`, `State::feed`). The count is exact.
//!
//! THE RULE OF A MATCH is the rule of the engine (`scan_stream.rs`, "THE RULE OF A MATCH"): a part of a text is a
//! list of requirements, and a text has the part when there is a position P such that for every requirement the
//! text has a word that meets it at P + its offset. A row has the part when its input or its output has it; a part
//! on one side (`inputText`, `outputText`: `Part::side`) when that text has it. The
//! requirements come from the engine's own code (`query::tokenize`, `scan_stream::needs_of`). The matcher (`Match`)
//! and the refusals (`parts`) are COPIES of `scan_stream::Matcher` and of the loop of `Store::build`: change them
//! together.
//!
//! WHAT THE CALLER GIVES (`Rows`): which rows are dead, the start time of a row, and the rows that meet a condition
//! on facts. A pack file has none of the three.
//!
//! ERRORS. A damaged or lost pack is an error of the whole call, also under `not` (design, section 0, rule 5).
//! Nothing here panics on a wrong file: every read is a read of `read.rs`.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

use tantivy::tokenizer::{TokenStream, Tokenizer};

use super::format::*;
use super::read::{Pack, Unpacked, Walk};
use crate::query::{Filter, Text, MAX_PHRASE_POSITIONS};
use crate::scan_stream::{needs_of, Need};
use crate::tokenizer::{WordTokenizer, GAP, MAX_WORD_BYTES};

/// Why a search gave no answer.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The filter is refused, with the words of the engine (`Error::InvalidQuery` there).
    #[error("invalid query: {0}")]
    Query(String),
    /// A pack could not be read, or the caller gave a set that does not fit it.
    #[error("{0}")]
    Pack(#[from] Fault),
}
pub type Result<T> = std::result::Result<T, Error>;

/// What only the documents of a store know of the rows of pack `pack` (its place in the list of the call).
pub trait Rows: Sync {
    /// The rows that no live document names. None: every row has its document.
    fn dead(&self, pack: usize) -> Option<&Bits>;
    /// The start of a row that is not dead, ms since 1970. Asked only for a frame that a border of a time range cuts.
    fn start(&self, pack: usize, row: usize) -> Res<i64>;
    /// The rows that meet `facts`: a filter with no text, no time range and no `and`, `or`, `not`. It has the
    /// `errorText` of its level and nothing else, or every other fact of its level (`facts_of_level`). Never a text
    /// of the span (`text`, `inputText`, `outputText`).
    ///
    /// `inside`: the rows that are still asked for, never empty and with no dead row. A bit of another row means
    /// nothing. The caller need not look at a document whose row is not inside, and a condition that can be refused
    /// (the word limit) is refused only for a segment that has one.
    fn fact(&self, pack: usize, facts: &Filter, inside: &Bits) -> Res<Bits>;
}

/// The most threads of one call, with the thread of the caller: `Limits::threads` over it counts as this.
pub const MAX_THREADS: usize = 8;
/// The pages of lists that ONE part of a text reads in the longer lists of one pack, at most (finding 6 of the
/// review of gate 6a). A phrase of a few hundred words stays under it. Over it the chains end, and the text of the
/// rows that are left says: more frames open, the answer is the same.
pub const PART_PAGES: u64 = 1024;
/// The start value of `Limits::states`.
pub const MAX_STATES: usize = 8 << 20;

/// The bounds of one call.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Packs that are asked at once (8.7, change a), with the thread of the caller. At least 1, at most
    /// `MAX_THREADS`. When the system gives no more threads, the call goes on with those that it has.
    pub threads: usize,
    /// Bytes of the sets of rows that one question may keep for one pack: the sets of the lists of the part in work
    /// (`Chain`), and the sets of each part that `look` needs later (`Kept`). A set with no room is not kept: its
    /// key counts as "not common" (8.6), a chain of words ends, or the text alone says if a row has a part. More
    /// text is read, the answer is the same.
    ///
    /// Not under this bound: the working sets of the condition in work (under 20, and 3 for each level of the
    /// filter), and one set for each condition on facts or on time under an `or` or a `not`.
    pub sets: usize,
    /// Bytes of the states of the matchers that the look at one frame keeps (`Saved`). A state with no room is not
    /// kept: the row that needs it reads its whole input again. The answer is the same.
    pub states: usize,
}
impl Default for Limits {
    fn default() -> Limits {
        Limits { threads: 4, sets: MAX_SETS, states: MAX_STATES }
    }
}

/// The work of a call, counted (never timed). A sum over the packs, so the same in every order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Packs with no row inside: no byte of them was read.
    pub left_out: u64,
    /// Reads of a page of a list (its names, and its rows when a key was wanted).
    pub pages: u64,
    /// Sets of rows that had no room (`Limits::sets`).
    pub no_room: u64,
    /// Bytes of popular blocks whose words were made.
    pub block_bytes: u64,
    /// Rows that the lists and the caller's sets answered: sure.
    pub sure: u64,
    /// Frames that were opened, and their plain bytes: the number of the work limit (8.4).
    pub frames: u64,
    pub plain: u64,
    /// Rows whose text was asked, and the bytes of text whose words were made for them.
    pub looked: u64,
    pub text_bytes: u64,
    /// Rows that read the shared start of their input again: its kept state had no room (`Limits::states`).
    pub read_again: u64,
}
impl Work {
    /// Adds the work of another pack.
    pub fn add_all(&mut self, o: &Work) {
        self.add(o)
    }
    fn add(&mut self, o: &Work) {
        let Work { left_out, pages, no_room, block_bytes, sure, frames, plain, looked, text_bytes, read_again } = o;
        self.left_out += left_out;
        self.pages += pages;
        self.no_room += no_room;
        self.block_bytes += block_bytes;
        self.sure += sure;
        self.frames += frames;
        self.plain += plain;
        self.looked += looked;
        self.text_bytes += text_bytes;
        self.read_again += read_again;
    }
}

// ---- the question ----

/// One part of a text: its requirements, ready for the matcher (a copy of `scan_stream::Needs`).
struct Part {
    needs: Vec<Need>,
    /// A word of the text -> the requirements that are this word and no other.
    exact: HashMap<Box<str>, Vec<u32>>,
    /// The requirements with letters before or after.
    open: Vec<u32>,
    /// The largest offset.
    span: u32,
    /// The bytes to look for before words are made. None: no word of the part has an ASCII letter or digit.
    anchor: Option<Anchor>,
    /// The text that must have the part: the input (0) or the output (1). None: one of the two (`text`).
    side: Option<usize>,
}
impl Part {
    fn new(needs: Vec<Need>, side: Option<usize>) -> Part {
        let (mut exact, mut open): (HashMap<Box<str>, Vec<u32>>, Vec<u32>) = (HashMap::new(), vec![]);
        for (i, n) in needs.iter().enumerate() {
            match n.before || n.after {
                true => open.push(i as u32),
                false => exact.entry(n.word.clone()).or_default().push(i as u32),
            }
        }
        let span = needs.iter().map(|n| n.off).max().unwrap_or(0);
        let anchor = Anchor::new(&needs);
        Part { needs, exact, open, span, anchor, side }
    }
}

/// The most parts whose anchors are looked for in one text. With more of them every word is made: one pass over the
/// words tests any number of whole words, and each anchor is a pass over the bytes.
const MAX_ANCHORS: usize = 8;

/// Bytes that every text with the part has, in small letters or capitals: the longest run of ASCII letters and digits
/// in a word of the part. A search for them says where words must be made.
struct Anchor {
    needle: Vec<u8>,
    /// The offset of its word in the part.
    off: u32,
    /// The needle is its whole word, and nothing may come before it, or after it.
    left: bool,
    right: bool,
    /// Two places in the needle, of the bytes that text has least: they are looked at 64 at a time.
    at: (usize, usize),
    /// The special characters (`SPECIAL`) that become a letter of the needle: in a frame that has one of them the bytes
    /// do not show every word.
    special: u8,
}
impl Anchor {
    fn new(needs: &[Need]) -> Option<Anchor> {
        let run = |n: &Need| n.word.as_bytes().split(|b| !b.is_ascii_alphanumeric()).max_by_key(|r| r.len()).unwrap_or(&[]).to_vec();
        // The longest one: long words are rare. Of two, the one that is a whole word.
        let (n, needle) = needs.iter().map(|n| (n, run(n))).max_by_key(|(n, r)| (r.len(), !n.before && !n.after))?;
        // A rough order of the letters in English and in code, the most common first.
        let rare = |i: &usize| b"etaoinsrhldcumfpgwybvkxjqz0123456789".iter().position(|c| *c == needle[*i]);
        let mut order: Vec<usize> = (0..needle.len()).collect();
        order.sort_by_key(|i| std::cmp::Reverse(rare(i)));
        let at = (*order.first()?, *order.get(1).unwrap_or(&order[0]));
        let (whole, has) = (needle.len() == n.word.len(), |c: u8| needle.contains(&c) as u8);
        Some(Anchor { off: n.off, left: whole && !n.before, right: whole && !n.after, at, special: has(b's') | has(b'i') << 1 | has(b'k') << 2, needle })
    }
    /// The next place at `i` or later where the word can be. The length of the text: there is none.
    fn find(&self, t: &[u8], mut i: usize) -> usize {
        let (n, (x, y)) = (self.needle.len(), self.at);
        let is = |i: usize| t[i..i + n].eq_ignore_ascii_case(&self.needle) && self.fits(t, i);
        // `| 0x20` makes a capital small and leaves a digit. Some signs become others: `is` compares the bytes.
        let (cx, cy) = (self.needle[x] | 0x20, self.needle[y] | 0x20);
        while i + n + 63 <= t.len() {
            let (a, b): (&[u8; 64], &[u8; 64]) = (t[i + x..].first_chunk().expect("64 bytes"), t[i + y..].first_chunk().expect("64 bytes"));
            let mut hit = [0u8; 64];
            for k in 0..64 {
                hit[k] = ((a[k] | 0x20) == cx) as u8 & ((b[k] | 0x20) == cy) as u8
            }
            if hit.iter().fold(0, |m, h| m | h) != 0 {
                if let Some(k) = (0..64).find(|k| hit[*k] != 0 && is(i + k)) {
                    return i + k;
                }
            }
            i += 64;
        }
        (i..(t.len() + 1).saturating_sub(n)).find(|i| is(*i)).unwrap_or(t.len())
    }
    /// Can the word be at `h`, by the byte after it and the byte before it? A word right after a backslash is also found
    /// without the letters of its escape.
    fn fits(&self, t: &[u8], h: usize) -> bool {
        if self.right && t.get(h + self.needle.len()).is_some_and(u8::is_ascii_alphanumeric) {
            return false;
        }
        !self.left || h == 0 || !t[h - 1].is_ascii_alphanumeric() || (h >= 2 && t[h - 2] == b'\\') || (h >= 6 && t[h - 6] == b'\\')
    }
}
/// From `h` to the left, not under `lo`: a place right after a plain sign (or `lo`) with at least `need` positions
/// between it and the word at `h`. A group between two plain signs has a position for sure when it has an ASCII letter or
/// digit.
fn left(t: &[u8], lo: usize, h: usize, need: usize) -> usize {
    let (mut i, mut seen) = (h.max(lo), 0);
    while i > lo && !plain(t[i - 1]) {
        i -= 1
    }
    while seen < need && i > lo {
        while i > lo && plain(t[i - 1]) {
            i -= 1
        }
        let mut word = false;
        while i > lo && !plain(t[i - 1]) {
            i -= 1;
            word |= t[i].is_ascii_alphanumeric()
        }
        seen += word as usize;
    }
    i
}
/// From `h` to the right: the next plain sign (or the end) with at least `need` positions between it and the group of
/// `h`. It ends early at the first such place from `enough` on.
fn right(t: &[u8], h: usize, need: usize, enough: usize) -> usize {
    let (mut i, mut seen) = (h, 0);
    while i < t.len() && !plain(t[i]) {
        i += 1
    }
    while seen < need && i < enough.min(t.len()) {
        while i < t.len() && plain(t[i]) {
            i += 1
        }
        let mut word = false;
        while i < t.len() && !plain(t[i]) {
            word |= t[i].is_ascii_alphanumeric();
            i += 1
        }
        seen += word as usize;
    }
    i
}

/// The rule of one requirement on one word of a text (`scan_stream::Matcher::token`), on bytes: a piece of UTF-8 is
/// in a text of UTF-8 as bytes exactly where it is in it as characters.
fn fits(n: &Need, w: &[u8]) -> bool {
    let x = n.word.as_bytes();
    match (n.before, n.after) {
        (true, true) => x.len() <= w.len() && w.windows(x.len()).any(|p| p == x),
        (true, false) => w.ends_with(x),
        (false, true) => w.starts_with(x),
        (false, false) => w == x,
    }
}

/// The test of one text against one part: its words come in the order of their positions. A copy of
/// `scan_stream::Matcher`. The state at a place where texts stop sharing is kept and taken up again (`Saved`).
struct Match {
    /// For a first position P of the part, at P modulo the length: (P + 1, the requirements met so far).
    ring: Vec<(u64, u32)>,
    /// The requirements that a word of the position in work meets: each once.
    hits: Vec<u32>,
    marks: Vec<bool>,
    at: Option<u64>,
    found: bool,
}
impl Match {
    fn new(p: &Part) -> Match {
        Match { ring: vec![(0, 0); p.span as usize + 1], hits: Vec::with_capacity(p.needs.len()), marks: vec![false; p.needs.len()], at: None, found: false }
    }
    /// The requirements that the words of one position met: each counts for the first position it asks for.
    fn close(&mut self, p: &Part) {
        let Some(at) = self.at else { return };
        for i in self.hits.drain(..) {
            self.marks[i as usize] = false;
            let Some(first) = at.checked_sub(u64::from(p.needs[i as usize].off)) else { continue };
            let len = self.ring.len() as u64;
            let slot = &mut self.ring[(first % len) as usize];
            if slot.0 != first + 1 {
                *slot = (first + 1, 0);
            }
            slot.1 += 1;
            self.found |= slot.1 as usize == p.needs.len();
        }
    }
    fn token(&mut self, p: &Part, position: u64, word: &str) {
        if self.found {
            return;
        }
        if self.at != Some(position) {
            self.close(p);
            self.at = Some(position);
        }
        let mut hit = |i: u32| {
            if !std::mem::replace(&mut self.marks[i as usize], true) {
                self.hits.push(i);
            }
        };
        if let Some(list) = p.exact.get(word) {
            list.iter().copied().for_each(&mut hit);
        }
        for &i in &p.open {
            if fits(&p.needs[i as usize], word.as_bytes()) {
                hit(i);
            }
        }
    }
    /// The text ends here.
    fn finish(&mut self, p: &Part) {
        self.close(p);
        self.at = None;
    }
}

/// The parts of a text, each a phrase of its own that a row must have in its input or in its output (`side`: in
/// that one of the two), and the refusals with their words: a copy of the loop over `between` of `Store::build`
/// (query.rs).
fn parts(text: &Text, side: Option<usize>) -> Result<Vec<Part>> {
    let (raw, between, inside): (&str, Vec<&str>, Option<bool>) = match text {
        Text::Words(t) => (t, t.split_whitespace().collect(), None),
        Text::Phrase(t) => (t, vec![t], None),
        Text::Contains(t) => (t, vec![t], Some(true)),
        Text::Prefix(t) => (t, vec![t], Some(false)),
    };
    let mut parts = vec![];
    for part in between {
        let words = crate::query::tokenize(part);
        let positions = words.last().map_or(0, |last| last.0 - words[0].0 + 1);
        if positions >= MAX_PHRASE_POSITIONS {
            return Err(Error::Query(format!(
                "text: a phrase of {MAX_PHRASE_POSITIONS} positions or more cannot be searched (this one has {positions}: its words, and the words too long to index between them). Search a part of it"
            )));
        }
        if words.windows(2).any(|w| w[1].0 > w[0].0 + GAP) {
            return Err(Error::Query(format!(
                "text: a phrase with {GAP} or more words too long to index (256 bytes or more) in a row between two of its words cannot be searched. Search the part before them or the part after them"
            )));
        }
        if !words.is_empty() {
            // An equal part is asked once: `the the the` as words is one condition.
            let needs = needs_of(&words, inside);
            if !parts.iter().any(|p: &Part| p.needs == needs) {
                parts.push(Part::new(needs, side));
            }
        }
    }
    if parts.is_empty() {
        return Err(Error::Query(format!("text {raw:?} has no searchable words")));
    }
    Ok(parts)
}

/// A condition on a row. A leaf names its place in `Question::leaves`.
enum Cond {
    /// Every one holds. None: every row.
    And(Vec<Cond>),
    /// One holds. None: no row.
    Or(Vec<Cond>),
    Not(Box<Cond>),
    Leaf(usize),
}
enum Leaf {
    Part(Part),
    /// start >= from and start < to.
    Time(Option<i64>, Option<i64>),
    /// A condition on facts: the caller answers it.
    Fact(Box<Filter>),
}

/// A filter of the engine, ready for packs.
pub struct Question {
    cond: Cond,
    leaves: Vec<Leaf>,
}

/// SURE and MAY of one condition on one pack. `sure` is in `may`.
#[derive(Clone)]
struct Sets {
    sure: Bits,
    may: Bits,
}
impl Sets {
    fn none(n: usize) -> Sets {
        Sets { sure: Bits::new(n), may: Bits::new(n) }
    }
    fn exact(rows: Bits) -> Sets {
        Sets { sure: rows.clone(), may: rows }
    }
}

/// What `look` knows of one leaf for the rows that are still open (the rows of `Asked::may`).
enum Kept {
    /// Nobody asked it, or it has no row: it holds for no row that is still open.
    No,
    /// It holds for every row that is still open: an exact leaf that every open row came through.
    Every,
    /// It holds for these rows and for no other.
    Exact(Bits),
    /// It holds for these rows. For every other open row the text says (a part that every open row came through).
    Sure(Bits),
    /// SURE and MAY: the text says for a row that is MAY and not SURE.
    Both(Sets),
    /// The text says, for every row: a part whose sets had no room, or have no sure row.
    Text,
}
impl Kept {
    /// Must the text of this open row be looked at for the leaf?
    fn open(&self, r: usize) -> bool {
        match self {
            Kept::No | Kept::Every | Kept::Exact(_) => false,
            Kept::Sure(b) => !b.has(r),
            Kept::Both(s) => s.may.has(r) && !s.sure.has(r),
            Kept::Text => true,
        }
    }
}

/// What the lists say of one pack for a question (step 2 of a count).
pub struct Asked {
    /// The rows that meet the question for sure. No dead row.
    pub sure: Bits,
    /// The rows whose text must be looked at. None of them is in `sure`.
    pub may: Bits,
    /// What is known of each leaf. Its sets are under `Limits::sets`, but for the conditions on facts and on time.
    leaves: Vec<Kept>,
    /// `Limits::states` of the call.
    states: usize,
}
impl Asked {
    /// The frames that must be opened, rising.
    pub fn frames(&self, pack: &Pack) -> Vec<usize> {
        let (mut out, mut at) = (vec![], 0);
        while let Some(r) = self.may.next_in(at, pack.rows()) {
            let Some(f) = pack.frame_of(r) else { break };
            out.push(f);
            at = pack.frame_rows(f).end;
        }
        out
    }
    /// The plain bytes of these frames: what the work limit counts (8.4). Known before a frame is read.
    pub fn work(&self, pack: &Pack) -> u64 {
        self.frames(pack).iter().map(|f| pack.frames()[*f].plain as u64).sum()
    }
    /// Bytes of the sets that it holds, for the memory account of the caller (8.6).
    pub fn bytes(&self) -> usize {
        let set = |b: &Bits| b.0.len() * 8 + 32;
        let leaves: usize = self.leaves.iter().map(|k| match k {
            Kept::No | Kept::Every | Kept::Text => 0,
            Kept::Exact(b) | Kept::Sure(b) => set(b),
            Kept::Both(s) => set(&s.sure) + set(&s.may),
        }).sum();
        set(&self.sure) + set(&self.may) + leaves + self.leaves.len() * size_of::<Kept>()
    }
}

impl Question {
    /// Reads a filter. It refuses what `Store::build` refuses for the text of a span, with the same words. A
    /// condition on facts (also `errorText`) is not looked at here: the caller answers it (`Rows::fact`).
    pub fn new(f: &Filter) -> Result<Question> {
        // The depth rule of the engine, first: `level` calls itself for each level.
        f.check_depth().map_err(|e| match e {
            crate::Error::InvalidQuery(s) => Error::Query(s),
            other => Error::Query(other.to_string()),
        })?;
        let mut leaves = vec![];
        let cond = level(f, &mut leaves)?;
        Ok(Question { cond, leaves })
    }
    /// The most sets of rows that `lists` holds for one pack outside `Limits::sets`, for the memory account of the
    /// caller (8.6): the working sets of the condition in work, three for each level of the tree, one for each
    /// leaf, and SURE and MAY of the answer.
    pub fn working_sets(&self) -> usize {
        fn nodes(c: &Cond) -> usize {
            match c {
                Cond::And(l) | Cond::Or(l) => 1 + l.iter().map(nodes).sum::<usize>(),
                Cond::Not(c) => 1 + nodes(c),
                Cond::Leaf(_) => 0,
            }
        }
        24 + 3 * nodes(&self.cond) + self.leaves.len() + 2
    }
    /// Has the question a text? Without one it is a question for the facts alone.
    pub fn has_text(&self) -> bool {
        self.leaves.iter().any(|l| matches!(l, Leaf::Part(_)))
    }

    /// Step 2: what the lists, the frame times and the caller say of pack `i`. No frame is read. None: no row of
    /// the pack can meet the question, and when no row was inside, no byte of the pack was read.
    pub fn lists(&self, pack: &Pack, i: usize, rows: &dyn Rows, limits: &Limits, work: &mut Work) -> Result<Option<Asked>> {
        let mut inside = Bits::full(pack.rows());
        if let Some(d) = rows.dead(i) {
            fit(d, pack)?;
            inside.minus(d);
        }
        let mut leaves: Vec<Kept> = self.leaves.iter().map(|_| Kept::No).collect();
        let before = work.pages;
        let room = Room { left: limits.sets, set: pack.rows().div_ceil(64) * 8 };
        let s = self.eval(&self.cond, &inside, true, &mut Ctx { pack, i, rows, room, work, leaves: &mut leaves })?;
        if s.may.empty() {
            if work.pages == before {
                work.left_out += 1
            }
            return Ok(None);
        }
        let Sets { sure, mut may } = s;
        may.minus(&sure);
        work.sure += sure.count();
        Ok(Some(Asked { sure, may, leaves, states: limits.states }))
    }

    /// `trunk`: only `and`s are above this condition, so every row that is open at the end came through it.
    fn eval(&self, c: &Cond, inside: &Bits, trunk: bool, x: &mut Ctx) -> Result<Sets> {
        let n = x.pack.rows();
        if inside.empty() {
            return Ok(Sets::none(n));
        }
        Ok(match c {
            Cond::And(l) => {
                // Each condition sees only the rows that the ones before it left: with none left, nothing is read.
                let mut s = Sets::exact(inside.clone());
                for c in l {
                    if s.may.empty() {
                        break;
                    }
                    let o = self.eval(c, &s.may, trunk, x)?;
                    s.sure.and(&o.sure);
                    s.may.and(&o.may);
                }
                s
            }
            Cond::Or(l) => {
                // A row that is sure by one branch is not asked of the next ones.
                let (mut s, mut left) = (Sets::none(n), inside.clone());
                for c in l {
                    let o = self.eval(c, &left, false, x)?;
                    s.sure.or(&o.sure);
                    s.may.or(&o.may);
                    left.minus(&o.sure);
                }
                s
            }
            Cond::Not(c) => {
                let o = self.eval(c, inside, false, x)?;
                let mut s = Sets::exact(inside.clone());
                s.sure.minus(&o.may);
                s.may.minus(&o.sure);
                s
            }
            Cond::Leaf(k) => {
                let (s, part) = match &self.leaves[*k] {
                    Leaf::Part(p) => (part_rows(p, inside, x)?, true),
                    Leaf::Time(from, to) => (Sets::exact(time_rows(*from, *to, inside, x)?), false),
                    Leaf::Fact(f) => {
                        let mut b = x.rows.fact(x.i, f, inside)?;
                        fit(&b, x.pack)?;
                        b.and(inside);
                        (Sets::exact(b), false)
                    }
                };
                let kept = keep(&s, part, trunk, x);
                x.leaves[*k] = kept;
                s
            }
        })
    }

    /// Step 4: opens frame `frame` and gives the rows of `asked.may` in it that meet the question, rising.
    pub fn look(&self, pack: &Pack, asked: &Asked, frame: usize, work: &mut Work) -> Result<Vec<u32>> {
        self.look_with(pack, &|| pack.frame(frame), asked, frame, work)
    }
    /// The same, with the reader of the frame in the hands of the caller: a store keeps the start texts itself.
    pub fn look_with(&self, pack: &Pack, read: &dyn Fn() -> Res<Unpacked>, asked: &Asked, frame: usize, work: &mut Work) -> Result<Vec<u32>> {
        let at = pack.frame_rows(frame);
        let want: Vec<usize> = asked.may.iter(at.start, at.end).collect();
        if want.is_empty() {
            return Ok(vec![]);
        }
        // The parts that the lists left open for one of these rows, and for each the rows to ask.
        let n = at.len();
        let mut active: Vec<Active> = vec![];
        for (k, l) in self.leaves.iter().enumerate() {
            let Leaf::Part(p) = l else { continue };
            let mut ask = Bits::new(n);
            for r in &want {
                if asked.leaves[k].open(*r) {
                    ask.set(r - at.start)
                }
            }
            if !ask.empty() {
                active.push((k, p, ask))
            }
        }
        let mut hit: HashMap<usize, Bits> = HashMap::new();
        if !active.is_empty() {
            let u = read()?;
            work.frames += 1;
            work.plain += pack.frames()[frame].plain as u64;
            let found = scan(&u, &active, asked.states, !pack.footer().old_words(), work)?;
            for ((k, _, _), f) in active.iter().zip(found) {
                hit.insert(*k, f);
            }
        }
        work.looked += want.len() as u64;
        let leaf = |k: usize, r: usize| match &asked.leaves[k] {
            Kept::No => false,
            Kept::Every => true,
            Kept::Exact(b) => b.has(r),
            Kept::Sure(b) if b.has(r) => true,
            Kept::Both(s) if s.sure.has(r) => true,
            Kept::Both(s) if !s.may.has(r) => false,
            Kept::Sure(_) | Kept::Both(_) | Kept::Text => hit.get(&k).is_some_and(|h| h.has(r - at.start)),
        };
        Ok(want.into_iter().filter(|r| holds(&self.cond, *r, &leaf)).map(|r| r as u32).collect())
    }

    /// The rows of pack `i` that meet the question: steps 2 to 4.
    pub fn rows_of(&self, pack: &Pack, i: usize, rows: &dyn Rows, limits: &Limits, work: &mut Work) -> Result<Bits> {
        let Some(a) = self.lists(pack, i, rows, limits, work)? else { return Ok(Bits::new(pack.rows())) };
        let mut out = a.sure.clone();
        for f in a.frames(pack) {
            for r in self.look(pack, &a, f, work)? {
                out.set(r as usize)
            }
        }
        Ok(out)
    }

    /// The exact number of rows of `packs` that are not dead and meet the question, and the work it took.
    ///
    /// The packs are asked at once, on at most `limits.threads` threads (8.7, change a): the thread of the caller,
    /// and threads that are made for this call. Each takes the next pack. When the system gives no thread, the call
    /// goes on with those that it has. The number and the work are sums: the same in every order.
    ///
    /// After the first pack that fails no pack is taken. Of several errors the one of the first pack is given.
    pub fn count(&self, packs: &[&Pack], rows: &dyn Rows, limits: &Limits) -> Result<(u64, Work)> {
        let one = |i: usize| -> Result<(u64, Work)> {
            let mut w = Work::default();
            let b = self.rows_of(packs[i], i, rows, limits, &mut w)?;
            Ok((b.count(), w))
        };
        let threads = limits.threads.clamp(1, MAX_THREADS).min(packs.len().max(1));
        let mut each: Vec<Option<Result<(u64, Work)>>> = packs.iter().map(|_| None).collect();
        let (next, failed, got) = (AtomicUsize::new(0), AtomicBool::new(false), Mutex::new(&mut each));
        // The packs are taken in their order. So when a pack fails, every pack before it was taken, and its answer
        // comes: the first error in the order of the packs is the same in every run.
        let job = || {
            let stop = Stop(&failed);
            while !failed.load(Relaxed) {
                let i = next.fetch_add(1, Relaxed);
                if i >= packs.len() {
                    break;
                }
                let r = one(i);
                if r.is_err() {
                    failed.store(true, Relaxed)
                }
                got.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
            }
            std::mem::forget(stop);
        };
        std::thread::scope(|s| {
            for _ in 1..threads {
                // No thread to have (the limit of the system, F25): the threads that are there do the work.
                if spawn(s, &job).is_err() {
                    break;
                }
            }
            // The caller takes packs too: there is always one thread.
            job()
        });
        let (mut n, mut work) = (0, Work::default());
        for e in each {
            // A pack that was not asked stands after the first error.
            let (c, w) = e.unwrap_or_else(|| Err(Error::Pack(Fault::Wrong("a pack was not asked".into()))))?;
            n += c;
            work.add(&w);
        }
        Ok((n, work))
    }
}

/// Set when a thread of a count ends by a panic (of the caller's `Rows`): the other threads take no more packs.
struct Stop<'a>(&'a AtomicBool);
impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Relaxed)
    }
}

#[cfg(test)]
thread_local! {
    /// A test: how many threads the system still gives to a count of this thread.
    static THREADS_LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}
/// One more thread for a count. An error: the system gives none (`Scope::spawn` stops the process then).
fn spawn<'s, 'e>(s: &'s std::thread::Scope<'s, 'e>, f: impl FnOnce() + Send + 's) -> std::io::Result<()> {
    #[cfg(test)]
    if THREADS_LEFT.with(|t| t.replace(t.get().saturating_sub(1))) == 0 {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    std::thread::Builder::new().name("magpie-pack-count".into()).spawn_scoped(s, f).map(drop)
}

/// What `look` must know of a leaf with the sets `s`, in the room that is left (`Limits::sets`). `part`: a part of
/// a text, so the text can say what a set would say. A condition on facts or on time has only its set: off the
/// trunk it is kept also with no room.
fn keep(s: &Sets, part: bool, trunk: bool, x: &mut Ctx) -> Kept {
    let exact = s.sure == s.may;
    match (trunk, exact) {
        // Every open row is MAY here, and MAY is SURE.
        (true, true) => Kept::Every,
        (true, false) if !s.sure.empty() && x.room.take(x.work) => Kept::Sure(s.sure.clone()),
        (true, false) => Kept::Text,
        (false, true) if s.may.empty() => Kept::No,
        (false, true) if !part => {
            x.room.left = x.room.left.saturating_sub(x.room.set);
            Kept::Exact(s.may.clone())
        }
        (false, true) if x.room.take(x.work) => Kept::Exact(s.may.clone()),
        (false, true) => Kept::Text,
        (false, false) if x.room.left >= 2 * x.room.set => {
            x.room.left -= 2 * x.room.set;
            Kept::Both(s.clone())
        }
        (false, false) => {
            x.work.no_room += 1;
            Kept::Text
        }
    }
}

/// The conditions on facts of one level of a filter, each a filter of its own: every fact but the error text, and
/// the error text alone. `Store::pack_facts` builds the query of each. None: the level has no such condition.
pub(crate) fn facts_of_level(f: &Filter) -> [Option<Filter>; 2] {
    let facts = Filter { text: None, input_text: None, output_text: None, error_text: None, from: None, to: None, and: vec![], or: None, not: None, ..f.clone() };
    let error = Filter { error_text: f.error_text.clone(), ..Filter::default() };
    [facts, error].map(|f| (f != Filter::default()).then_some(f))
}

/// One level of a filter. The order of the conditions is the order of the work: the time range, then the facts (of
/// the rows in the range), then the nested conditions, then the texts (8.2, step 1).
///
/// The error text comes after the texts, and `not` is the last one: the order of the engine (`build_live`). The
/// error text has a word limit, met in one segment while the query runs. The engine does not ask it in a segment
/// where an earlier condition left no document, so it must not be asked here for such a segment either (D-pack-int3-2).
fn level(f: &Filter, leaves: &mut Vec<Leaf>) -> Result<Cond> {
    // The texts are READ first, as the engine does: of two texts that are refused, the words name the outer one.
    // In the order of `build_live`: `text`, the input alone, the output alone.
    let mut texts = vec![];
    for (t, side) in [(&f.text, None), (&f.input_text, Some(0)), (&f.output_text, Some(1))] {
        if let Some(t) = t {
            texts.extend(parts(t, side)?);
        }
    }
    let mut all = vec![];
    let leaf = |l: Leaf, leaves: &mut Vec<Leaf>| {
        leaves.push(l);
        Cond::Leaf(leaves.len() - 1)
    };
    let [facts, error] = facts_of_level(f);
    if f.from.is_some() || f.to.is_some() {
        all.push(leaf(Leaf::Time(f.from, f.to), leaves));
    }
    if let Some(facts) = facts {
        all.push(leaf(Leaf::Fact(Box::new(facts)), leaves));
    }
    for c in &f.and {
        all.push(level(c, leaves)?);
    }
    if let Some(l) = &f.or {
        all.push(Cond::Or(l.iter().map(|c| level(c, leaves)).collect::<Result<_>>()?));
    }
    for p in texts {
        all.push(leaf(Leaf::Part(p), leaves));
    }
    if let Some(error) = error {
        all.push(leaf(Leaf::Fact(Box::new(error)), leaves));
    }
    if let Some(c) = &f.not {
        all.push(Cond::Not(Box::new(level(c, leaves)?)));
    }
    Ok(Cond::And(all))
}

/// Does the condition hold for a row, with what is known of each leaf?
fn holds(c: &Cond, row: usize, leaf: &impl Fn(usize, usize) -> bool) -> bool {
    match c {
        Cond::And(l) => l.iter().all(|c| holds(c, row, leaf)),
        Cond::Or(l) => l.iter().any(|c| holds(c, row, leaf)),
        Cond::Not(c) => !holds(c, row, leaf),
        Cond::Leaf(k) => leaf(*k, row),
    }
}

/// A set of the caller must have a bit for each row.
fn fit(b: &Bits, pack: &Pack) -> Res<()> {
    if b.0.len() < pack.rows().div_ceil(64) {
        return bad("a set of rows is too small for this pack");
    }
    Ok(())
}

// ---- the lists ----

struct Ctx<'a> {
    pack: &'a Pack,
    i: usize,
    rows: &'a dyn Rows,
    room: Room,
    work: &'a mut Work,
    leaves: &'a mut Vec<Kept>,
}

/// The room for sets of rows that one question has on one pack (`Limits::sets`).
struct Room {
    /// Bytes that are left.
    left: usize,
    /// Bytes of one set of this pack.
    set: usize,
}
impl Room {
    /// Takes room for one set. False: there is none.
    fn take(&mut self, work: &mut Work) -> bool {
        if self.left < self.set {
            work.no_room += 1;
            return false;
        }
        self.left -= self.set;
        true
    }
    /// Sets that are not held any more.
    fn give(&mut self, sets: usize) {
        self.left += sets * self.set
    }
}

/// The rows of `inside` whose start is in the range. A frame that is whole in the range or whole out of it is
/// answered by its two times (3.4: they enclose the start of every row with a document); only a frame that a
/// border cuts asks for the times of its rows.
fn time_rows(from: Option<i64>, to: Option<i64>, inside: &Bits, x: &mut Ctx) -> Res<Bits> {
    let mut out = Bits::new(x.pack.rows());
    let is = |t: i64| from.is_none_or(|f| t >= f) && to.is_none_or(|e| t < e);
    for (i, f) in x.pack.frames().iter().enumerate() {
        if from.is_some_and(|a| f.latest < a) || to.is_some_and(|e| f.earliest >= e) {
            continue;
        }
        let at = x.pack.frame_rows(i);
        let whole = is(f.earliest) && is(f.latest);
        for r in inside.iter(at.start, at.end) {
            if whole || is(x.rows.start(x.i, r)?) {
                out.set(r)
            }
        }
    }
    Ok(out)
}

/// A common key of a list, with the rows that have it.
#[derive(Clone)]
struct Known {
    num: u32,
    rows: Bits,
}
/// Some requirements of a part that follow each other, `of` (their places in the part): the rows of which a longer
/// list can say nothing (`rare`; None: no row), and the common keys, each with its exact rows. Every set of a chain
/// has its room (`Limits::sets`): a chain whose `rare` has none is not made, and the text says.
///
/// The rows that may have the words one after the other are the rows of `rare` and of the common keys. That set is
/// not kept: `part_rows` cuts MAY by it when the chain is made, and from then on only the rows of MAY count.
struct Chain {
    of: Vec<usize>,
    rare: Option<Bits>,
    commons: Vec<Known>,
}
impl Chain {
    /// The sets that it holds.
    fn sets(&self) -> usize {
        self.commons.len() + self.rare.is_some() as usize
    }
}

/// Are all rows of the set in two frames or fewer? Then their text is cheaper than a walk over every name.
fn few(pack: &Pack, may: &Bits) -> bool {
    let after = |r: usize| pack.frame_of(r).map_or(pack.rows(), |f| pack.frame_rows(f).end);
    let next = |from: usize| may.next_in(from, pack.rows());
    next(0).is_none_or(|a| next(after(a)).is_none_or(|b| next(after(b)).is_none()))
}

/// List 1 for one requirement: the rows of every word that meets it, and the chain of it for the longer lists
/// (`keep`: they will be asked), with the common words one by one. None: the chain has no room.
fn need_rows(n: &Need, at: usize, keep: bool, x: &mut Ctx) -> Res<(Bits, Option<Chain>)> {
    let (pack, rows) = (x.pack, x.pack.rows());
    let (mut all, mut rare, mut commons) = (Bits::new(rows), Bits::new(rows), vec![]);
    let word = n.word.as_bytes();
    // The words that start with a piece stand together in the list; with letters before it, every name is read.
    let (first, pages) = match (n.before, n.after) {
        (true, _) => (0, pack.pages(1)),
        _ => (pack.page_of_word(word).unwrap_or(0), pack.pages(1)),
    };
    let mut done = false;
    for page in first..pages {
        if done || (!n.before && page > first && pack.first_word(page) > word && !pack.first_word(page).starts_with(word)) {
            break;
        }
        x.work.pages += 1;
        let (work, room) = (&mut *x.work, &mut x.room);
        pack.page(
            1,
            page,
            |w| {
                let have = w.word();
                if !n.before && have > word && !have.starts_with(word) {
                    done = true;
                    return None;
                }
                Some(fits(n, have))
            },
            |w: &mut Walk| {
                match w.common() {
                    Some(num) if keep && room.take(work) => {
                        let mut r = Bits::new(rows);
                        w.take(None, &mut r)?;
                        all.or(&r);
                        commons.push(Known { num, rows: r });
                    }
                    _ => w.take(None, &mut rare)?,
                }
                Ok(())
            },
        )?;
    }
    all.or(&rare);
    Ok((all, chain(keep, vec![at], rare, commons, x)))
}

/// A chain with these sets, when it is wanted and `rare` has room. With no chain the room of its common keys is free
/// again.
fn chain(keep: bool, of: Vec<usize>, rare: Bits, commons: Vec<Known>, x: &mut Ctx) -> Option<Chain> {
    let rare = match rare.empty() {
        true => None,
        false if keep && x.room.take(x.work) => Some(rare),
        false => {
            x.room.give(commons.len());
            return None;
        }
    };
    keep.then_some(Chain { of, rare, commons })
}

/// List `list` for two chains that follow each other: the keys (x, y) with x a common key of the first and y one
/// of the second. `sure`: the rows of the common keys, exact. `rare`: rows that may have a key (3.8: a key that is
/// not common names its runs only), and the rows of a common key whose set had no room.
fn keys_with(list: usize, xs: &[Known], ys: &[Known], x: &mut Ctx) -> Res<(Bits, Bits, Vec<Known>)> {
    let (pack, rows) = (x.pack, x.pack.rows());
    let (mut sure, mut rare, mut commons) = (Bits::new(rows), Bits::new(rows), vec![]);
    if xs.is_empty() || ys.is_empty() {
        return Ok((sure, rare, commons));
    }
    let xm: HashMap<u32, usize> = xs.iter().enumerate().map(|(i, k)| (k.num, i)).collect();
    let ym: HashMap<u32, usize> = ys.iter().enumerate().map(|(i, k)| (k.num, i)).collect();
    // The pages that can have a key (a, ..): from the last page that starts at or before (a, 0) to the last one
    // that starts at or before (a, the largest number).
    let n = pack.pages(list);
    let before = |key: (u32, u32)| {
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if pack.first_pair(list, mid) <= key { lo = mid + 1 } else { hi = mid }
        }
        lo
    };
    let mut pages: Vec<usize> = vec![];
    let mut nums: Vec<u32> = xs.iter().map(|k| k.num).collect();
    nums.sort_unstable();
    for a in nums {
        let (lo, hi) = (before((a, 0)).saturating_sub(1), before((a, u32::MAX)));
        let from = pages.last().map_or(lo, |l| lo.max(l + 1));
        pages.extend(from..hi);
    }
    for page in pages {
        x.work.pages += 1;
        let (work, room) = (&mut *x.work, &mut x.room);
        pack.page(
            list,
            page,
            |w| {
                let (a, b) = w.pair();
                Some(xm.contains_key(&a) && ym.contains_key(&b))
            },
            |w: &mut Walk| {
                let (a, b) = w.pair();
                let within = Some([&xs[xm[&a]].rows, &ys[ym[&b]].rows]);
                match w.common() {
                    Some(num) => {
                        let mut r = Bits::new(rows);
                        w.take(within, &mut r)?;
                        sure.or(&r);
                        if room.take(work) { commons.push(Known { num, rows: r }) } else { rare.or(&r) }
                    }
                    None => w.take(within, &mut rare)?,
                }
                Ok(())
            },
        )?;
    }
    Ok((sure, rare, commons))
}

/// SURE and MAY of one part of a text on one pack, among the rows `inside` (8.2, steps 2 to 5).
fn part_rows(p: &Part, inside: &Bits, x: &mut Ctx) -> Res<Sets> {
    // The sets of the chains are held in here only: their room is free again at the end.
    let left = x.room.left;
    let sets = part_sets(p, inside, x);
    x.room.left = left;
    // A part on one side (ANU-162): the lists and the blocks of a pack say "the input or the output has it", never
    // which of the two (3.7, 3.9). So no row is SURE, and the text of every row that MAY have the part says it
    // (`scan`). Here, before any `not`, `or` or `keep` sees the sets: a `not` takes away what is SURE below it.
    match (sets, p.side) {
        (Ok(s), Some(_)) => Ok(Sets { sure: Bits::new(x.pack.rows()), may: s.may }),
        (sets, _) => sets,
    }
}
fn part_sets(p: &Part, inside: &Bits, x: &mut Ctx) -> Res<Sets> {
    let (pack, rows, needs) = (x.pack, x.pack.rows(), &p.needs);
    // A pack of an older tokenizer (design 3.12, gate 8): no list and no block is used. The text of each row says.
    if pack.footer().old_words() {
        return Ok(Sets { sure: Bits::new(rows), may: inside.clone() });
    }
    let mut may = inside.clone();
    let chained = needs.len() > 1 && pack.lists() >= 2;
    // Whole words first, the long ones before the short ones: they are rare, and one page answers each.
    let mut turn: Vec<usize> = (0..needs.len()).collect();
    turn.sort_by_key(|i| (needs[*i].before || needs[*i].after, std::cmp::Reverse(needs[*i].word.len())));
    let mut chains: Vec<Chain> = vec![];
    // A whole word that the part has more than once is read once (finding 6 of the review of gate 6a): the place
    // of its chain in `chains`, when it has one.
    let mut read: HashMap<&str, Option<usize>> = HashMap::new();
    for i in turn {
        let n = &needs[i];
        if let Some(first) = (!n.before && !n.after).then(|| read.get(&*n.word)).flatten() {
            // Its rows cut MAY already. Its chain again, for this place in the part, when the sets have room.
            if let Some(c) = first.map(|k| &chains[k]) {
                if x.room.left >= c.sets() * x.room.set {
                    x.room.left -= c.sets() * x.room.set;
                    let again = Chain { of: vec![i], rare: c.rare.clone(), commons: c.commons.clone() };
                    chains.push(again);
                } else {
                    x.work.no_room += 1;
                }
            }
            continue;
        }
        // A walk over every name of the pack, for rows in one or two frames: their text says it for less.
        if needs.len() > 1 && n.before && few(pack, &may) {
            continue;
        }
        let (all, c) = if n.before || n.after {
            need_rows(n, i, chained, x)?
        } else {
            let mut r = Bits::new(rows);
            x.work.pages += 1;
            match pack.word(n.word.as_bytes(), &mut r)? {
                None => return Ok(Sets::none(rows)),
                Some(Some(num)) if chained && x.room.take(x.work) => (r.clone(), Some(Chain { of: vec![i], rare: None, commons: vec![Known { num, rows: r }] })),
                Some(_) => (r.clone(), chain(chained, vec![i], r, vec![], x)),
            }
        };
        may.and(&all);
        if may.empty() {
            return Ok(Sets::none(rows));
        }
        if !n.before && !n.after {
            read.insert(&n.word, c.is_some().then_some(chains.len()));
        }
        chains.extend(c);
    }
    // One requirement: list 1 is exact (3.7).
    if needs.len() == 1 {
        return Ok(Sets::exact(may));
    }
    let mut sure = Bits::new(rows);
    if chained {
        // Of two words at one position (a word after the letters of an escape) the rarer one goes on, or the chains
        // double with each list. Such a part is never sure from the lists: `of` never has all its requirements.
        let size = |c: &Chain| c.commons.iter().fold(c.rare.clone().unwrap_or_else(|| Bits::new(rows)), |mut b, k| {
            b.or(&k.rows);
            b
        }).count();
        let mut sized: Vec<(u64, Chain)> = chains.into_iter().map(|c| (size(&c), c)).collect();
        sized.sort_by_key(|(n, c)| (needs[c.of[0]].off, *n));
        sized.dedup_by_key(|(_, c)| needs[c.of[0]].off);
        let mut chains: Vec<Chain> = sized.into_iter().map(|(_, c)| c).collect();
        let pages = x.work.pages;
        'lists: for list in 2..=pack.lists() {
            let mut next = vec![];
            // One chain for each offset: the chain one word further is found by its offset, in one pass.
            let at: HashMap<u32, usize> = chains.iter().enumerate().map(|(k, c)| (needs[c.of[0]].off, k)).collect();
            for a in &chains {
                {
                    let Some(b) = at.get(&(needs[a.of[0]].off + 1)).map(|k| &chains[*k]) else { continue };
                    // `b` is `a` one word further.
                    if a.of[1..] != b.of[..list - 2] {
                        continue;
                    }
                    // A long part has read its pages: the text says the rest (`PART_PAGES`).
                    if x.work.pages - pages >= PART_PAGES {
                        x.work.no_room += 1;
                        break 'lists;
                    }
                    let of: Vec<usize> = a.of.iter().chain(b.of.last()).copied().collect();
                    let (s, mut rare, commons) = keys_with(list, &a.commons, &b.commons, x)?;
                    if of.len() == needs.len() {
                        sure = s.clone()
                    }
                    // With a key on one side of which the list before said nothing, only the text can say. Both
                    // sides were cut into MAY when they were made, so among the rows of MAY this is "rare on one
                    // side, and there on the other".
                    a.rare.iter().chain(&b.rare).for_each(|r| rare.or(r));
                    let mut all = s;
                    all.or(&rare);
                    may.and(&all);
                    if may.empty() {
                        return Ok(Sets::none(rows));
                    }
                    next.extend(chain(true, of, rare, commons, x));
                }
            }
            x.room.give(chains.iter().map(Chain::sets).sum());
            chains = next;
            if chains.is_empty() {
                break;
            }
        }
    }
    sure.and(&may);
    // A popular block that has the part gives it to all its rows (3.9). Not for a part on one side: no row of it
    // is SURE from a block (`part_rows`), so the words of the blocks are not made.
    if sure != may && p.side.is_none() {
        let mut tok = Words::default();
        for b in 0..pack.blocks() {
            let text = pack.block_text(b);
            x.work.block_bytes += text.len() as u64;
            let mut m = [Match::new(p)];
            tok.feed(text, 0, |pos, w| m[0].token(p, pos, w));
            m[0].finish(p);
            if m[0].found {
                let mut r = Bits::new(rows);
                pack.block_rows(b, &mut r)?;
                r.and(&may);
                sure.or(&r);
            }
        }
    }
    Ok(Sets { sure, may })
}

// ---- the text ----

/// The words of a piece of text, as `tokenizer::analyzer()` gives them: the tokenizer of the store, no word of 256
/// bytes or more (`RemoveLongFilter`, before the small letters), then small letters (`LowerCaser`).
#[derive(Default)]
struct Words {
    tok: WordTokenizer,
    low: String,
}
impl Words {
    /// Calls `f` with (position, word); the first position of the piece is `base`. How many positions the piece
    /// takes, also those of words too long to index.
    fn feed(&mut self, text: &str, base: u64, mut f: impl FnMut(u64, &str)) -> u64 {
        let (mut ts, mut n) = (self.tok.token_stream(text), 0);
        while ts.advance() {
            let t = ts.token();
            n = t.position as u64 + 1;
            if t.text.len() >= MAX_WORD_BYTES {
                continue;
            }
            self.low.clear();
            if t.text.is_ascii() {
                self.low.push_str(&t.text);
                self.low.make_ascii_lowercase();
            } else {
                self.low.extend(t.text.chars().flat_map(char::to_lowercase));
            }
            f(base + t.position as u64, &self.low)
        }
        n
    }
}

/// A part that the lists left open for rows of a frame: its leaf, the part, the rows of the frame to ask.
type Active<'a> = (usize, &'a Part, Bits);

/// Where the matchers of the parts stand after some bytes of an input, and how many positions these bytes took.
struct State {
    pos: u64,
    m: Vec<Match>,
}
/// A state as it is kept at a place where a later row stops sharing: the parts that are found, and of the others
/// only the first positions that later words can still add to. Most parts have none there, so a kept state is small
/// also for a question of many parts. The same state comes back from it (`State::load`).
struct Saved {
    pos: u64,
    found: Bits,
    /// (part, first position + 1, requirements met).
    live: Vec<(u32, u64, u32)>,
}
impl Saved {
    /// Bytes that it holds, with its entry in the map.
    fn bytes(&self) -> usize {
        96 + self.found.0.len() * 8 + self.live.len() * std::mem::size_of::<(u32, u64, u32)>()
    }
}
impl State {
    fn new(parts: &[Active]) -> State {
        State { pos: 0, m: parts.iter().map(|a| Match::new(a.1)).collect() }
    }
    /// The state before the first byte of a text.
    fn reset(&mut self) {
        self.pos = 0;
        for m in &mut self.m {
            m.ring.fill((0, 0));
            m.hits.drain(..).for_each(|i| m.marks[i as usize] = false);
            (m.at, m.found) = (None, false);
        }
    }
    /// The words of a piece of the text, but only those that a part can need: the words around each place of an anchor,
    /// and the first and the last words of the piece, where a part can go on from the piece before it or into the next
    /// one (`more`: there is a next one). Between two such windows `pos` goes up by more than the largest offset, so no
    /// part is met with words of both. `mask`: the special characters of the frame; None: nothing is known of them.
    fn feed(&mut self, bytes: &[u8], more: bool, mask: Option<u8>, parts: &[Active], tok: &mut Words, work: &mut Work) -> Res<()> {
        let open = || self.m.iter().zip(parts).filter(|(m, _)| !m.found).map(|(_, a)| a.1);
        // For each part that is not found: its anchor, and the next place of it.
        let mut next: Vec<(&Anchor, usize)> = vec![];
        for p in open() {
            match &p.anchor {
                Some(a) if next.len() < MAX_ANCHORS && mask.is_some_and(|m| m & a.special == 0) => next.push((a, 0)),
                _ => return self.words(bytes, parts, tok, work),
            }
        }
        let most = |f: &dyn Fn(&Part) -> u32| open().map(f).max().unwrap_or(0) as usize;
        let span = most(&|p| p.span);
        let before = most(&|p| p.anchor.as_ref().map_or(0, |a| a.off));
        let after = most(&|p| p.anchor.as_ref().map_or(0, |a| p.span - a.off));
        let end = bytes.len();
        // The words of [from, to) are made, and follow the words before the piece when `from` is 0.
        let (mut from, mut to) = (0, 0);
        if self.pos > 0 && span > 0 {
            to = right(bytes, 0, span, end);
            self.words(&bytes[..to], parts, tok, work)?;
        }
        next.iter_mut().for_each(|(a, at)| *at = a.find(bytes, 0));
        loop {
            // Every part is found: more words change nothing.
            if self.m.iter().all(|m| m.found) {
                return Ok(());
            }
            let first = next.iter().map(|x| x.1).min().unwrap_or(end);
            if first == end {
                break;
            }
            // One window for every place in this group of signs that are not plain.
            let group = right(bytes, first, 0, end);
            next.iter_mut().filter(|x| x.1 < group).for_each(|(a, at)| *at = a.find(bytes, group));
            let start = left(bytes, to, first, before);
            let stop = right(bytes, group, after, next.iter().map(|x| x.1).min().unwrap_or(end)).max(to);
            if start > to {
                self.pos += span as u64 + 1;
                from = start;
            }
            self.words(&bytes[start.max(to)..stop], parts, tok, work)?;
            to = stop;
        }
        if more && span > 0 {
            let last = left(bytes, 0, end, span);
            // Words before `from` are missing: the last words of the piece once more, with the missing ones.
            let start = if last < from { last } else { last.max(to) };
            if start != to {
                self.pos += span as u64 + 1;
            }
            self.words(&bytes[start..], parts, tok, work)?;
        }
        Ok(())
    }
    /// All words of a piece of the text.
    fn words(&mut self, bytes: &[u8], parts: &[Active], tok: &mut Words, work: &mut Work) -> Res<()> {
        // Every part is found: more words change nothing.
        if bytes.is_empty() || self.m.iter().all(|m| m.found) {
            return Ok(());
        }
        let Ok(text) = std::str::from_utf8(bytes) else { return bad("a text of a pack is cut inside a character") };
        work.text_bytes += bytes.len() as u64;
        let m = &mut self.m;
        self.pos += tok.feed(text, self.pos, |pos, w| m.iter_mut().zip(parts).for_each(|(m, p)| m.token(p.1, pos, w)));
        Ok(())
    }
    /// What must be kept of the state at the end of a piece. The words of the last position are counted first: the
    /// next word of the text is at a later position (`pos`), so the matcher would count them before it too.
    fn save(&mut self, parts: &[Active]) -> Saved {
        let mut s = Saved { pos: self.pos, found: Bits::new(self.m.len()), live: vec![] };
        for (j, (m, a)) in self.m.iter_mut().zip(parts).enumerate() {
            m.finish(a.1);
            if m.found {
                s.found.set(j);
                continue;
            }
            // A word at `pos` or later adds to a first position of `pos` less the largest offset, or later.
            let span = u64::from(a.1.span);
            s.live.extend(m.ring.iter().filter(|e| e.1 > 0 && e.0 + span > self.pos).map(|e| (j as u32, e.0, e.1)));
        }
        s
    }
    fn load(&mut self, s: &Saved) {
        self.reset();
        self.pos = s.pos;
        for (j, m) in self.m.iter_mut().enumerate() {
            m.found = s.found.has(j)
        }
        for (j, first, met) in &s.live {
            let ring = &mut self.m[*j as usize].ring;
            let len = ring.len() as u64;
            ring[((first - 1) % len) as usize] = (*first, *met);
        }
    }
}

/// The texts of one frame against the parts `active`: for each part the rows of the frame (bit 0: its first row)
/// that have it in the input or in the output.
///
/// SHARED TEXT IS LOOKED AT ONCE. The input of a row is the first `keep` bytes of an earlier row and then its own
/// rest (3.5). A shared part ends right after a plain sign (or is a whole input), so the tokenizer is in its start
/// state there, and the words of an input are the words of its pieces, one after the other. So the words of each
/// rest are made once. Where a later row stops sharing, the state of the matchers is kept, and that row goes on
/// from it.
///
/// THE KEPT STATES HAVE A BOUND: `states` bytes (`Limits::states`). A state with no room is not kept, and the row
/// that needs it reads the shared start of its input again. That costs text, never an answer.
///
/// `masked`: the mask of the frame is right for the words of this build (3.12).
fn scan(u: &Unpacked, active: &[Active], states: usize, masked: bool, work: &mut Work) -> Res<Vec<Bits>> {
    let (base, n, mask) = (u.rows().start, u.rows().len(), masked.then(|| u.mask()));
    let rows: Vec<super::read::Row> = (0..n).map(|i| *u.row(base + i).expect("a row of the frame")).collect();
    let want: Vec<bool> = (0..n).map(|i| active.iter().any(|a| a.2.has(i))).collect();
    // The row whose own rest has byte `k - 1` of the input of row `a` (`k` is over 0).
    let owner = |mut a: usize, k: u32| {
        while k <= rows[a].keep {
            a = rows[a].up as usize
        }
        a
    };
    // For each row the places in its input where a later row that is looked at stops sharing. A row is read when
    // it is asked, or when such a row needs its words.
    let mut cuts: Vec<Vec<u32>> = vec![vec![]; n];
    let mut read = vec![false; n];
    for i in (0..n).rev() {
        if !want[i] && cuts[i].is_empty() {
            continue;
        }
        read[i] = true;
        if rows[i].keep > 0 {
            cuts[owner(rows[i].up as usize, rows[i].keep)].push(rows[i].keep);
        }
    }
    let mut found: Vec<Bits> = active.iter().map(|_| Bits::new(n)).collect();
    // The state at (row, place), and how many rows still take it up; the bytes of them all.
    let mut kept: HashMap<(usize, u32), (Saved, usize)> = HashMap::new();
    let mut held = 0usize;
    let mut tok = Words::default();
    let (mut st, mut out, mut again) = (State::new(active), State::new(active), vec![]);
    // The state before the first byte of an input. A part that asks the output alone counts as found in every
    // input: no word of an input is made for it, and a kept state has it as found too (`Saved::found`).
    let start = |st: &mut State| {
        st.reset();
        for (j, a) in active.iter().enumerate() {
            st.m[j].found = a.1.side == Some(1)
        }
    };
    for i in 0..n {
        if !read[i] {
            continue;
        }
        let r = &rows[i];
        if r.keep == 0 {
            start(&mut st)
        } else {
            let key = (owner(r.up as usize, r.keep), r.keep);
            match kept.get_mut(&key) {
                Some(e) => {
                    st.load(&e.0);
                    e.1 -= 1;
                    if e.1 == 0 {
                        held -= kept.remove(&key).expect("it is there").0.bytes()
                    }
                }
                // The state had no room: the shared start of the input, word by word again.
                None => {
                    again.clear();
                    let _ = u.input(base + r.up as usize, &mut again);
                    let Some(shared) = again.get(..r.keep as usize) else { return bad("a row of a pack shares more than the earlier row has") };
                    work.read_again += 1;
                    start(&mut st);
                    st.feed(shared, true, mask, active, &mut tok, work)?;
                }
            }
        }
        let rest = u.rest(base + i).expect("a row of the frame");
        cuts[i].sort_unstable();
        let (mut at, mut c) = (r.keep, 0);
        while c < cuts[i].len() {
            let k = cuts[i][c];
            let uses = cuts[i][c..].iter().take_while(|x| **x == k).count();
            c += uses;
            let Some(piece) = rest.get((at - r.keep) as usize..(k - r.keep) as usize) else { return bad("a row of a pack shares more than the earlier row has") };
            st.feed(piece, true, mask, active, &mut tok, work)?;
            at = k;
            let s = st.save(active);
            if held + s.bytes() <= states {
                held += s.bytes();
                kept.insert((i, k), (s, uses));
            }
        }
        if !want[i] {
            continue;
        }
        st.feed(&rest[(at - r.keep) as usize..], false, mask, active, &mut tok, work)?;
        // The output is a text of its own: only for the parts that the input has not. A part on one side: the
        // input alone says it (its output is not read), or the output alone (what the input has does not count).
        out.reset();
        let output = u.output(base + i).expect("a row of the frame");
        for (j, a) in active.iter().enumerate() {
            st.m[j].finish(a.1);
            out.m[j].found = match a.1.side {
                None => st.m[j].found || !a.2.has(i),
                Some(0) => true,
                Some(_) => !a.2.has(i),
            };
        }
        out.feed(output, false, mask, active, &mut tok, work)?;
        for (j, a) in active.iter().enumerate() {
            out.m[j].finish(a.1);
            let has = match a.1.side {
                Some(0) => st.m[j].found,
                _ => out.m[j].found,
            };
            if a.2.has(i) && has {
                found[j].set(i)
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<(u64, String)> {
        let (mut a, mut out) = (crate::tokenizer::analyzer(), vec![]);
        let mut ts = a.token_stream(text);
        while ts.advance() {
            out.push((ts.token().position as u64, ts.token().text.clone()));
        }
        out
    }

    /// `Words::feed` gives the words of the plain analyzer of the engine, and the positions that a text takes.
    #[test]
    fn the_words_of_a_piece_are_the_words_of_the_analyzer() {
        let long = "q".repeat(300);
        let texts = [
            "",
            "Refund the ORDER 404",
            "a \\nRefund \\u00e9t \\\\n x",
            "Straße ẞa İstanbul \u{212A}elvin ΣΟΦΟΣ",
            "日本語 ภาษาไทย 한국어 e\u{301}t",
            &format!("one {long} two {long}"),
            &format!("{} {}", "\u{23A}".repeat(127), "\u{23A}".repeat(128)),
        ];
        for t in texts {
            let (mut got, mut w) = (vec![], Words::default());
            let n = w.feed(t, 0, |p, x| got.push((p, x.to_string())));
            assert_eq!(got, words(t), "{t:?}");
            assert_eq!(n, crate::tokenizer::Words::new(t).last().map_or(0, |w| w.position as u64 + 1), "{t:?}");
        }
    }

    /// The words of a text are the words of its pieces, when each piece ends right after a plain sign (3.5).
    #[test]
    fn the_words_of_pieces_cut_after_a_plain_sign_are_the_words_of_the_text() {
        let long = "q".repeat(300);
        let t = format!("a \\nRefund, {long} İstanbul-ภาษาไทย 日本語.x\\u00e9t {long} end\n{long}\ttail e\u{301}t");
        for at in 1..t.len() {
            if !plain(t.as_bytes()[at - 1]) {
                continue;
            }
            let (mut got, mut w) = (vec![], Words::default());
            let n = w.feed(&t[..at], 0, |p, x| got.push((p, x.to_string())));
            w.feed(&t[at..], n, |p, x| got.push((p, x.to_string())));
            assert_eq!(got, words(&t), "cut at {at}");
        }
    }

    /// A look at the words around the anchors only says what a look at every word says: at each cut of a text and at its
    /// end, for one part and for several, with every special character, and with the text before a cut taken up again.
    #[test]
    fn the_words_near_an_anchor_say_what_all_words_say() {
        let mut seed = 7u64;
        let mut die = move |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let long = "q".repeat(300);
        let bits = ["ab", "abc", "Abc", "abcd", "b", "a", "refund", "REFUND", "xrefund", "refunds", "1", "42", "ss", "ß", "ẞ", "İ", "i", "is", "\u{212A}", "k", "ok", "日本", "日", "ภาษา", "ภา\u{200B}ษา", "e\u{301}t", "é", "ς", "\\", "\\n", "\\u00e9", "\\\\n", &long, "", "-", "\u{200B}", "…"];
        let signs = [" ", " ", " ", "  ", ". ", "\n", "\t", "\"", ",", "-", "/", "\u{200B}", "", "\\"];
        let text = |die: &mut dyn FnMut(usize) -> usize, n: usize, of: usize| {
            let mut t = String::new();
            for _ in 0..n {
                (0..1 + die(2)).for_each(|_| t.push_str(bits[die(of)]));
                t.push_str(signs[die(signs.len())]);
            }
            t
        };
        let (mut asked, mut met, mut less) = (0, 0, 0);
        for _ in 0..60_000 {
            // Few different words: many near misses. Many: long ways between two places.
            let of = [4, 12, bits.len()][die(3)];
            let n = die(60);
            let t = text(&mut die, n, of);
            let mut all: Vec<Part> = vec![];
            for _ in 0..1 + die(3) {
                // A piece of the text itself (from any character to any other), or other words.
                let ends: Vec<usize> = t.char_indices().map(|c| c.0).chain([t.len()]).collect();
                let (a, b) = (die(ends.len()), die(24));
                let ask = match die(4) {
                    0 => text(&mut die, 1 + b % 4, of),
                    _ => t[ends[a]..ends[(a + b).min(ends.len() - 1)]].to_string(),
                };
                let ask = [Text::Words(ask.clone()), Text::Phrase(ask.clone()), Text::Contains(ask.clone()), Text::Prefix(ask)][die(4)].clone();
                all.extend(parts(&ask, None).unwrap_or_default());
            }
            if all.is_empty() {
                continue;
            }
            let active: Vec<Active> = all.iter().enumerate().map(|(i, p)| (i, p, Bits::new(1))).collect();
            let mask = Some(super::super::write::special(&t));
            let mut cuts: Vec<usize> = (1..=t.len()).filter(|i| plain(t.as_bytes()[i - 1])).filter(|_| die(8) == 0).collect();
            cuts.push(t.len());
            let (mut near, mut full, mut tok) = (State::new(&active), State::new(&active), Words::default());
            let (mut w, mut f, mut from) = (Work::default(), Work::default(), 0);
            for (i, to) in cuts.iter().enumerate() {
                let (piece, more) = (&t.as_bytes()[from..*to], i + 1 < cuts.len());
                near.feed(piece, more, mask, &active, &mut tok, &mut w).unwrap();
                full.feed(piece, more, None, &active, &mut tok, &mut f).unwrap();
                let (a, b) = (near.save(&active), full.save(&active));
                assert_eq!(a.found.0, b.found.0, "{t:?} up to {to}, cuts {cuts:?}: {:?}", all.iter().map(|p| &p.needs).collect::<Vec<_>>());
                if die(2) == 0 {
                    near.load(&a);
                    full.load(&b);
                }
                from = *to;
            }
            asked += 1;
            met += full.m.iter().any(|m| m.found) as u32;
            less += (w.text_bytes < f.text_bytes) as u32;
        }
        assert!(asked > 40_000 && met > 10_000 && asked - met > 5_000 && less > 5_000, "{asked} asked, {met} met, {less} with less text");
    }

    /// The special characters of a frame (`SPECIAL`) are all that become an ASCII letter or digit: with none of them the
    /// bytes of a text show every word that has an anchor.
    #[test]
    fn only_the_special_characters_become_ascii() {
        for c in (0x80..=char::MAX as u32).filter_map(char::from_u32) {
            let t = format!("{c}");
            if words(&t).iter().any(|w| w.1.bytes().any(|b| b.is_ascii())) {
                assert_ne!(super::super::write::special(&t), 0, "{c:?}");
            }
        }
    }

    /// Finding 1 of the review: the system gives no thread, or fewer than the call wants. The count goes on with the
    /// threads that it has, and gives the same number and the same work.
    #[test]
    fn a_count_goes_on_when_no_thread_can_be_made() {
        use super::super::write::{Writer, SHAPE};
        struct All;
        impl Rows for All {
            fn dead(&self, _: usize) -> Option<&Bits> {
                None
            }
            fn start(&self, _: usize, _: usize) -> Res<i64> {
                Ok(0)
            }
            fn fact(&self, _: usize, _: &Filter, _: &Bits) -> Res<Bits> {
                unreachable!()
            }
        }
        let dir = std::env::temp_dir().join(format!("magpie-pack-no-thread-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let made: Vec<Pack> = (0..24)
            .map(|i| {
                let mut w = Writer::new(&dir, SHAPE).unwrap();
                for k in 0..=i % 5 {
                    assert!(w.row(&format!("refund the order {k} of pack {i}"), "ok", k as i64).unwrap().is_none());
                }
                w.end_trace().unwrap();
                let path = dir.join(format!("{i}.pack"));
                w.finish(&path, i as u64, 1).unwrap();
                Pack::open(Box::new(std::fs::read(&path).unwrap()), i as u64, 1).unwrap()
            })
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        let packs: Vec<&Pack> = made.iter().collect();
        let q = Question::new(&Filter { text: Some(Text::Phrase("the order 1".into())), ..Default::default() }).unwrap();
        let want = q.count(&packs, &All, &Limits { threads: 1, ..Default::default() }).unwrap();
        assert!(want.0 > 0);
        for left in [0, 1, 2, usize::MAX] {
            THREADS_LEFT.with(|t| t.set(left));
            let got = q.count(&packs, &All, &Limits { threads: 6, ..Default::default() });
            let after = THREADS_LEFT.with(|t| t.replace(usize::MAX));
            assert_eq!(got.unwrap(), want, "the system gives {left} threads");
            // The call asked for threads until one was refused, and for 5 at most.
            assert_eq!(left - after, left.min(5), "the threads that the call asked for");
        }
    }

    /// The copy of the matcher says what the matcher of the engine says, word for word.
    #[test]
    fn the_matcher_is_the_matcher_of_the_engine() {
        use crate::scan_stream::{Matcher, Needs, Workspace};
        let texts = ["refund the order", "a refund policy b", "x \\nrefund policy", "the the refund", "fund pol", "refunded policies", "re fund policy", ""];
        let asks = [("refund", None), ("refund policy", None), ("fund pol", Some(true)), ("refund pol", Some(false)), ("und", Some(true)), ("\\nrefund policy", None), ("the refund", None)];
        let ws = Workspace::new(1 << 20);
        for (q, inside) in asks {
            let needs = needs_of(&crate::query::tokenize(q), inside);
            let (p, theirs) = (Part::new(needs.clone(), None), Needs::new(needs));
            for t in texts {
                let (mut mine, mut m) = (Match::new(&p), Matcher::new(&theirs, &ws).unwrap());
                for (pos, w) in words(t) {
                    mine.token(&p, pos, &w);
                    m.token(&theirs, pos, &w);
                }
                mine.finish(&p);
                m.finish(&theirs);
                assert_eq!(mine.found, m.found, "{q:?} in {t:?}");
            }
        }
    }
}
