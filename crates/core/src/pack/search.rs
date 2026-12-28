//! The search inside packs, with no store (gate 6a; `crates/core/docs/pack-design.md`, sections 8.1 to 8.3 and 8.7).
//!
//! It counts the rows of a set of open pack files that meet a `Filter` of the engine. Facts for the next builder:
//! `crates/core/docs/agent-pack-search.md`.
//!
//! HOW. A filter becomes a tree (`Cond`). For one pack every condition gives two sets of rows: SURE (the row meets
//! it) and MAY (sure, or only the text can say). They come from the lists of the pack, the frame times of its
//! directory and the caller (`Rows`). Then only the rows that are MAY and not SURE open their frame, and the words
//! of their texts decide. The count is exact.
//!
//! THE RULE OF A MATCH is the rule of the engine (`scan_stream.rs`, "THE RULE OF A MATCH"): a part of a text is a
//! list of requirements, and a text has the part when there is a position P such that for every requirement the
//! text has a word that meets it at P + its offset. A row has the part when its input or its output has it. The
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
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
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
    /// The rows that meet `facts`: a filter with no text, no time range and no `and`, `or`, `not`. Bits of dead rows
    /// mean nothing.
    fn fact(&self, pack: usize, facts: &Filter) -> Res<Bits>;
}

/// The bounds of one call.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Packs that are asked at once (8.7, change a). At least 1.
    pub threads: usize,
    /// Bytes of the sets of rows that one part of a text may hold for one pack. A set with no room is not kept: its
    /// key counts as "not common" (8.6). More frames open, the answer is the same.
    pub sets: usize,
}
impl Default for Limits {
    fn default() -> Limits {
        Limits { threads: 4, sets: MAX_SETS }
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
}
impl Work {
    fn add(&mut self, o: &Work) {
        let Work { left_out, pages, no_room, block_bytes, sure, frames, plain, looked, text_bytes } = o;
        self.left_out += left_out;
        self.pages += pages;
        self.no_room += no_room;
        self.block_bytes += block_bytes;
        self.sure += sure;
        self.frames += frames;
        self.plain += plain;
        self.looked += looked;
        self.text_bytes += text_bytes;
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
}
impl Part {
    fn new(needs: Vec<Need>) -> Part {
        let (mut exact, mut open): (HashMap<Box<str>, Vec<u32>>, Vec<u32>) = (HashMap::new(), vec![]);
        for (i, n) in needs.iter().enumerate() {
            match n.before || n.after {
                true => open.push(i as u32),
                false => exact.entry(n.word.clone()).or_default().push(i as u32),
            }
        }
        let span = needs.iter().map(|n| n.off).max().unwrap_or(0);
        Part { needs, exact, open, span }
    }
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
/// `scan_stream::Matcher`, with `Clone`: the state at a place where texts stop sharing is kept and taken up again.
#[derive(Clone)]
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

/// The parts of a text, each a phrase of its own that a row must have in its input or in its output, and the
/// refusals with their words: a copy of the loop over `between` of `Store::build` (query.rs).
fn parts(text: &Text) -> Result<Vec<Part>> {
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
            parts.push(Part::new(needs_of(&words, inside)));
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

/// What the lists say of one pack for a question (step 2 of a count).
pub struct Asked {
    /// The rows that meet the question for sure. No dead row.
    pub sure: Bits,
    /// The rows whose text must be looked at. None of them is in `sure`.
    pub may: Bits,
    /// SURE and MAY of each leaf. None: nobody asked it, and it holds for no row that is still open.
    leaves: Vec<Option<Sets>>,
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
}

impl Question {
    /// Reads a filter. It refuses what `Store::build` refuses for the text of a span, with the same words. A
    /// condition on facts (also `errorText`) is not looked at here: the caller answers it (`Rows::fact`).
    pub fn new(f: &Filter) -> Result<Question> {
        let mut leaves = vec![];
        let cond = level(f, &mut leaves)?;
        Ok(Question { cond, leaves })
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
        let mut leaves: Vec<Option<Sets>> = self.leaves.iter().map(|_| None).collect();
        let before = work.pages;
        let s = self.eval(&self.cond, &inside, &mut Ctx { pack, i, rows, limits, work, leaves: &mut leaves })?;
        if s.may.empty() {
            if work.pages == before {
                work.left_out += 1
            }
            return Ok(None);
        }
        let Sets { sure, mut may } = s;
        may.minus(&sure);
        work.sure += sure.count();
        Ok(Some(Asked { sure, may, leaves }))
    }

    fn eval(&self, c: &Cond, inside: &Bits, x: &mut Ctx) -> Result<Sets> {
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
                    let o = self.eval(c, &s.may, x)?;
                    s.sure.and(&o.sure);
                    s.may.and(&o.may);
                }
                s
            }
            Cond::Or(l) => {
                // A row that is sure by one branch is not asked of the next ones.
                let (mut s, mut left) = (Sets::none(n), inside.clone());
                for c in l {
                    let o = self.eval(c, &left, x)?;
                    s.sure.or(&o.sure);
                    s.may.or(&o.may);
                    left.minus(&o.sure);
                }
                s
            }
            Cond::Not(c) => {
                let o = self.eval(c, inside, x)?;
                let mut s = Sets::exact(inside.clone());
                s.sure.minus(&o.may);
                s.may.minus(&o.sure);
                s
            }
            Cond::Leaf(k) => {
                let s = match &self.leaves[*k] {
                    Leaf::Part(p) => part_rows(p, inside, x)?,
                    Leaf::Time(from, to) => Sets::exact(time_rows(*from, *to, inside, x)?),
                    Leaf::Fact(f) => {
                        let mut b = x.rows.fact(x.i, f)?;
                        fit(&b, x.pack)?;
                        b.and(inside);
                        Sets::exact(b)
                    }
                };
                x.leaves[*k] = Some(s.clone());
                s
            }
        })
    }

    /// Step 4: opens frame `frame` and gives the rows of `asked.may` in it that meet the question, rising.
    pub fn look(&self, pack: &Pack, asked: &Asked, frame: usize, work: &mut Work) -> Result<Vec<u32>> {
        let at = pack.frame_rows(frame);
        let want: Vec<usize> = asked.may.iter(at.start, at.end).collect();
        if want.is_empty() {
            return Ok(vec![]);
        }
        // The parts that the lists left open for one of these rows, and for each the rows to ask.
        let n = at.len();
        let mut active: Vec<(usize, &Part, Vec<bool>)> = vec![];
        for (k, l) in self.leaves.iter().enumerate() {
            let (Leaf::Part(p), Some(s)) = (l, &asked.leaves[k]) else { continue };
            let mut ask = vec![false; n];
            let mut any = false;
            for r in &want {
                if s.may.has(*r) && !s.sure.has(*r) {
                    (ask[r - at.start], any) = (true, true)
                }
            }
            if any {
                active.push((k, p, ask))
            }
        }
        let mut hit: HashMap<usize, Vec<bool>> = HashMap::new();
        if !active.is_empty() {
            let u = pack.frame(frame)?;
            work.frames += 1;
            work.plain += pack.frames()[frame].plain as u64;
            let found = scan(&u, &active, work)?;
            for ((k, _, _), f) in active.iter().zip(found) {
                hit.insert(*k, f);
            }
        }
        work.looked += want.len() as u64;
        let leaf = |k: usize, r: usize| match &asked.leaves[k] {
            None => false,
            Some(s) if s.sure.has(r) => true,
            Some(s) if !s.may.has(r) => false,
            Some(_) => hit.get(&k).is_some_and(|h| h[r - at.start]),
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
    /// The packs are asked at once, on at most `limits.threads` threads that are made for this call (8.7, change
    /// a). Each thread takes the next pack. The number and the work are sums: the same in every order. Of several
    /// errors the one of the first pack is given.
    pub fn count(&self, packs: &[&Pack], rows: &dyn Rows, limits: &Limits) -> Result<(u64, Work)> {
        let one = |i: usize| -> Result<(u64, Work)> {
            let mut w = Work::default();
            let b = self.rows_of(packs[i], i, rows, limits, &mut w)?;
            Ok((b.count(), w))
        };
        let threads = limits.threads.clamp(1, packs.len().max(1));
        let mut each: Vec<Option<Result<(u64, Work)>>> = packs.iter().map(|_| None).collect();
        if threads == 1 {
            for (i, e) in each.iter_mut().enumerate() {
                *e = Some(one(i));
            }
        } else {
            let (next, got) = (AtomicUsize::new(0), Mutex::new(&mut each));
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(|| loop {
                        let i = next.fetch_add(1, Relaxed);
                        if i >= packs.len() {
                            break;
                        }
                        let r = one(i);
                        got.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                    });
                }
            });
        }
        let (mut n, mut work) = (0, Work::default());
        for e in each {
            let (c, w) = e.unwrap_or_else(|| Err(Error::Pack(Fault::Wrong("a pack was not asked".into()))))?;
            n += c;
            work.add(&w);
        }
        Ok((n, work))
    }
}

/// One level of a filter. The order is the order of the work: the facts and the time range, then the nested
/// conditions, then the texts (8.2, step 1).
fn level(f: &Filter, leaves: &mut Vec<Leaf>) -> Result<Cond> {
    let mut all = vec![];
    let leaf = |l: Leaf, leaves: &mut Vec<Leaf>| {
        leaves.push(l);
        Cond::Leaf(leaves.len() - 1)
    };
    let facts = Filter { text: None, from: None, to: None, and: vec![], or: None, not: None, ..f.clone() };
    if facts != Filter::default() {
        all.push(leaf(Leaf::Fact(Box::new(facts)), leaves));
    }
    if f.from.is_some() || f.to.is_some() {
        all.push(leaf(Leaf::Time(f.from, f.to), leaves));
    }
    for c in &f.and {
        all.push(level(c, leaves)?);
    }
    if let Some(l) = &f.or {
        all.push(Cond::Or(l.iter().map(|c| level(c, leaves)).collect::<Result<_>>()?));
    }
    if let Some(c) = &f.not {
        all.push(Cond::Not(Box::new(level(c, leaves)?)));
    }
    if let Some(t) = &f.text {
        for p in parts(t)? {
            all.push(leaf(Leaf::Part(p), leaves));
        }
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
    limits: &'a Limits,
    work: &'a mut Work,
    leaves: &'a mut Vec<Option<Sets>>,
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
struct Known {
    num: u32,
    rows: Bits,
}
/// Some requirements of a part that follow each other, `of` (their places in the part): the rows that may have
/// their words one after the other (`all`), those of them of which a longer list can say nothing (`rare`), and the
/// common keys, each with its exact rows.
struct Chain {
    of: Vec<usize>,
    all: Bits,
    rare: Bits,
    commons: Vec<Known>,
}

/// Are all rows of the set in two frames or fewer? Then their text is cheaper than a walk over every name.
fn few(pack: &Pack, may: &Bits) -> bool {
    let after = |r: usize| pack.frame_of(r).map_or(pack.rows(), |f| pack.frame_rows(f).end);
    let next = |from: usize| may.next_in(from, pack.rows());
    next(0).is_none_or(|a| next(after(a)).is_none_or(|b| next(after(b)).is_none()))
}

/// Takes room for one set of rows. False: there is none.
fn room(left: &mut usize, pack: &Pack, work: &mut Work) -> bool {
    let need = pack.rows().div_ceil(64) * 8;
    if *left < need {
        work.no_room += 1;
        return false;
    }
    *left -= need;
    true
}

/// List 1 for one requirement: the rows of every word that meets it. `keep`: the common words are kept one by one,
/// for the longer lists.
fn need_rows(n: &Need, at: usize, keep: bool, left: &mut usize, x: &mut Ctx) -> Res<Chain> {
    let (pack, rows) = (x.pack, x.pack.rows());
    let mut c = Chain { of: vec![at], all: Bits::new(rows), rare: Bits::new(rows), commons: vec![] };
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
        let work = &mut *x.work;
        let (all, rare, commons) = (&mut c.all, &mut c.rare, &mut c.commons);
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
                    Some(num) if keep && room(left, pack, work) => {
                        let mut r = Bits::new(rows);
                        w.take(None, &mut r)?;
                        all.or(&r);
                        commons.push(Known { num, rows: r });
                    }
                    _ => w.take(None, rare)?,
                }
                Ok(())
            },
        )?;
    }
    c.all.or(&c.rare);
    Ok(c)
}

/// List `list` for two chains that follow each other: the keys (x, y) with x a common key of the first and y one
/// of the second. `sure`: the rows of the common keys, exact. `rare`: rows that may have a key (3.8: a key that is
/// not common names its runs only), and the rows of a common key whose set had no room.
fn keys_with(list: usize, xs: &[Known], ys: &[Known], left: &mut usize, x: &mut Ctx) -> Res<(Bits, Bits, Vec<Known>)> {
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
        let work = &mut *x.work;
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
                        if room(left, pack, work) { commons.push(Known { num, rows: r }) } else { rare.or(&r) }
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
    let (pack, rows, needs) = (x.pack, x.pack.rows(), &p.needs);
    let mut may = inside.clone();
    let chained = needs.len() > 1 && pack.lists() >= 2;
    let mut left = x.limits.sets;
    // Whole words first, the long ones before the short ones: they are rare, and one page answers each.
    let mut turn: Vec<usize> = (0..needs.len()).collect();
    turn.sort_by_key(|i| (needs[*i].before || needs[*i].after, std::cmp::Reverse(needs[*i].word.len())));
    let mut chains: Vec<Chain> = vec![];
    for i in turn {
        let n = &needs[i];
        // A walk over every name of the pack, for rows in one or two frames: their text says it for less.
        if needs.len() > 1 && n.before && few(pack, &may) {
            continue;
        }
        let c = if n.before || n.after {
            need_rows(n, i, chained, &mut left, x)?
        } else {
            let mut r = Bits::new(rows);
            x.work.pages += 1;
            match pack.word(n.word.as_bytes(), &mut r)? {
                None => return Ok(Sets::none(rows)),
                Some(Some(num)) if chained && room(&mut left, pack, x.work) => Chain { of: vec![i], all: r.clone(), rare: Bits::new(rows), commons: vec![Known { num, rows: r }] },
                Some(_) => Chain { of: vec![i], all: r.clone(), rare: r, commons: vec![] },
            }
        };
        may.and(&c.all);
        if may.empty() {
            return Ok(Sets::none(rows));
        }
        chains.push(c);
    }
    // One requirement: list 1 is exact (3.7).
    if needs.len() == 1 {
        return Ok(Sets::exact(may));
    }
    let mut sure = Bits::new(rows);
    if chained {
        // Of two words at one position (a word after the letters of an escape) the rarer one goes on, or the chains
        // double with each list. Such a part is never sure from the lists: `of` never has all its requirements.
        chains.sort_by_key(|c| (needs[c.of[0]].off, c.all.count()));
        chains.dedup_by_key(|c| needs[c.of[0]].off);
        for list in 2..=pack.lists() {
            let mut next = vec![];
            for a in &chains {
                for b in &chains {
                    // `b` is `a` one word further.
                    if needs[b.of[0]].off != needs[a.of[0]].off + 1 || a.of[1..] != b.of[..list - 2] {
                        continue;
                    }
                    let of: Vec<usize> = a.of.iter().chain(b.of.last()).copied().collect();
                    let (s, r, commons) = keys_with(list, &a.commons, &b.commons, &mut left, x)?;
                    if of.len() == needs.len() {
                        sure = s.clone()
                    }
                    // With a key on one side of which the list before said nothing, only the text can say.
                    let (mut rare, mut other) = (a.rare.clone(), b.rare.clone());
                    rare.and(&b.all);
                    other.and(&a.all);
                    rare.or(&other);
                    rare.or(&r);
                    let mut all = s;
                    all.or(&rare);
                    may.and(&all);
                    if may.empty() {
                        return Ok(Sets::none(rows));
                    }
                    next.push(Chain { of, all, rare, commons });
                }
            }
            chains = next;
            if chains.is_empty() {
                break;
            }
        }
    }
    sure.and(&may);
    // A popular block that has the part gives it to all its rows (3.9).
    if sure != may {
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

/// Where the matchers of the parts stand after some bytes of an input, and how many positions these bytes took.
#[derive(Clone)]
struct State {
    pos: u64,
    m: Vec<Match>,
}
impl State {
    fn feed(&mut self, bytes: &[u8], parts: &[(usize, &Part, Vec<bool>)], tok: &mut Words, work: &mut Work) -> Res<()> {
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
}

/// The texts of one frame against the parts `active` (leaf, part, the rows of the frame to ask): for each part the
/// rows of the frame that have it in the input or in the output.
///
/// SHARED TEXT IS LOOKED AT ONCE. The input of a row is the first `keep` bytes of an earlier row and then its own
/// rest (3.5). A shared part ends right after a plain sign (or is a whole input), so the tokenizer is in its start
/// state there, and the words of an input are the words of its pieces, one after the other. So the words of each
/// rest are made once. Where a later row stops sharing, the state of the matchers is kept, and that row goes on
/// from it.
fn scan(u: &Unpacked, active: &[(usize, &Part, Vec<bool>)], work: &mut Work) -> Res<Vec<Vec<bool>>> {
    let (base, n) = (u.rows().start, u.rows().len());
    let rows: Vec<super::read::Row> = (0..n).map(|i| *u.row(base + i).expect("a row of the frame")).collect();
    let want: Vec<bool> = (0..n).map(|i| active.iter().any(|a| a.2[i])).collect();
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
    let mut found: Vec<Vec<bool>> = active.iter().map(|_| vec![false; n]).collect();
    // The state at (row, place), and how many rows still take it up.
    let mut kept: HashMap<(usize, u32), (State, usize)> = HashMap::new();
    let mut tok = Words::default();
    let new = || State { pos: 0, m: active.iter().map(|a| Match::new(a.1)).collect() };
    for i in 0..n {
        if !read[i] {
            continue;
        }
        let r = &rows[i];
        let mut st = if r.keep == 0 {
            new()
        } else {
            let key = (owner(r.up as usize, r.keep), r.keep);
            let Some(e) = kept.get_mut(&key) else { return bad("a row of a pack shares a text that was not read") };
            e.1 -= 1;
            if e.1 == 0 { kept.remove(&key).expect("it is there").0 } else { e.0.clone() }
        };
        let rest = u.rest(base + i).expect("a row of the frame");
        cuts[i].sort_unstable();
        let (mut at, mut c) = (r.keep, 0);
        while c < cuts[i].len() {
            let k = cuts[i][c];
            let uses = cuts[i][c..].iter().take_while(|x| **x == k).count();
            c += uses;
            let Some(piece) = rest.get((at - r.keep) as usize..(k - r.keep) as usize) else { return bad("a row of a pack shares more than the earlier row has") };
            st.feed(piece, active, &mut tok, work)?;
            at = k;
            kept.insert((i, k), (st.clone(), uses));
        }
        if !want[i] {
            continue;
        }
        st.feed(&rest[(at - r.keep) as usize..], active, &mut tok, work)?;
        // The output is a text of its own: only for the parts that the input has not.
        let mut out = new();
        let output = u.output(base + i).expect("a row of the frame");
        for (j, a) in active.iter().enumerate() {
            st.m[j].finish(a.1);
            out.m[j].found = st.m[j].found || !a.2[i];
        }
        out.feed(output, active, &mut tok, work)?;
        for (j, a) in active.iter().enumerate() {
            out.m[j].finish(a.1);
            found[j][i] = a.2[i] && out.m[j].found;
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

    /// The copy of the matcher says what the matcher of the engine says, word for word.
    #[test]
    fn the_matcher_is_the_matcher_of_the_engine() {
        use crate::scan_stream::{Matcher, Needs, Workspace};
        let texts = ["refund the order", "a refund policy b", "x \\nrefund policy", "the the refund", "fund pol", "refunded policies", "re fund policy", ""];
        let asks = [("refund", None), ("refund policy", None), ("fund pol", Some(true)), ("refund pol", Some(false)), ("und", Some(true)), ("\\nrefund policy", None), ("the refund", None)];
        let ws = Workspace::new(1 << 20);
        for (q, inside) in asks {
            let needs = needs_of(&crate::query::tokenize(q), inside);
            let (p, theirs) = (Part::new(needs.clone()), Needs::new(needs));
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
