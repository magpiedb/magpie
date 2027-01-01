//! The search of words in one pass over their lists (ANU-72; docs/plans/WORD-PIECES.md; D686 to D692, F175).
//!
//! A FLAT level of a filter (nothing nested in it, no `errorText`, `inputText` or `outputText`) whose `text` is words, each a part of its own
//! (`"refund order"`), with the keys (trace, user, kind, ...) and the time range of the level, is ONE query: `Words`. In
//! every other level each such word is a `Words` of its own, with no key and no range, in the place of the query of
//! before: the level keeps its order and its scores. Before, each word was an OR of two queries
//! (the input, the output), and with pieces each of those was an OR again (the text field, the words field W): an
//! inner union gave its documents one by one to an outer one, 2.5 to 3.4 times the instructions of a store with no
//! pieces.
//!
//! A word has up to FOUR lists in a segment: the input, W of the input, the output, W of the output. What is always
//! true of them (I2, docs/DESIGN-PIECES.md): for ONE text field, the list of the field and its list in W never have
//! the same document. The input and the output can. So the lengths of the two lists of a field can be added, and the
//! lengths of all four can not.
//!
//! In each segment (`WordsWeight::answer`):
//! 1. `look`: the keys, then the lists of each word, in the word lists of the segment only. A key or a word that is
//!    not there: no document, and nothing else is opened. A list of every document says nothing: it is left out.
//! 2. One list left and no range: that list. Else a `Pass`: the documents are found in windows of at most 65,536, one
//!    bit for each. The shortest side is put into the window; each longer side takes its documents out (`Pass::and`):
//!    a list is walked, or it is asked for each document that is left when there are few of them. The time of a
//!    document is read last, only for what is left (`Within::keep`).
//! 3. A count of one word with no deleted document opens as little as it can: one text field: the lengths of its
//!    lists; both: the lengths less the documents that are in both (a `Pass` of the two fields).
//!
//! What `look` keeps of each side, the bits, the cursors and the bytes of the lists are reserved in the search budget
//! of the call before they are made (`fast::call_grow`), also for one list alone. No room: the query that this one took
//! the place of answers the segment (`Words::old`): no document went out yet.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use tantivy::fastfield::AliveBitSet;
use tantivy::index::SegmentId;
use tantivy::postings::{BlockSegmentPostings, SegmentPostings, TermInfo};
use tantivy::query::{AllScorer, ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::{IndexRecordOption, Schema};
use tantivy::{DocId, DocSet, InvertedIndexReader, Searcher, SeekDangerResult, SegmentOrdinal, SegmentReader, Term, COLLECT_BLOCK_BUFFER_LEN, TERMINATED};

use crate::fast::{Ask, Lease};
use crate::query::ShortList;
use crate::span::Fields;
use crate::store::ScanState;
use crate::termfile::Terms;

/// The words (64 documents each) of the largest window: 8 KB of bits.
const WIDE: usize = 1 << 10;
/// The words of the first window (`Pass::size`): one block of `edge.rs`.
const SMALL: usize = 1 << 3;
/// The price of a document that is looked up in the lists of a side, in documents of a list that is put into a
/// window: each time that a list must go on to it, and each document whatever it meets (measured, F175).
const GO_ON: u64 = 5;
const ASK: u64 = 2;
/// More than one document of this many in a window: the column is asked for every document of the range, not for the
/// time of each document (F175).
const MANY: u64 = 3;

/// What this query did in a store (`testing::word_counts`).
#[derive(Default)]
pub(crate) struct State {
    /// `testing::one_pass`: the query that this one took the place of answers.
    pub off: AtomicBool,
    pub counts: [AtomicU64; WORD_COUNTS],
    /// What is the same for each search of a segment (`Words::lists`). Pruned with the reader state.
    segs: Mutex<Segs>,
    /// The searcher that the last prune saw: its generation and 1 (0: none yet).
    pruned: AtomicU64,
}

type Segs = HashMap<SegmentId, Seg, std::hash::BuildHasherDefault<crate::packed::Mix>>;

/// The fields of a word in a segment, found once: four looks at the fields of the segment and two at its columns,
/// for each segment of each search, were a fifth of a search of a rare word (F175).
struct Seg {
    /// Some span has a pointer in the input, in the output: only then W of the field has a word (scan.rs `answer`).
    pointed: [bool; 2],
    /// The word lists of the input, W of the input, the output, W of the output. Not held: the segment reader of the
    /// search holds them, and a segment that is merged away must let go of its files.
    readers: [Weak<InvertedIndexReader>; 4],
    /// Known once a range was asked of the segment.
    times: Option<Times>,
}

/// The times of a segment.
#[derive(Clone, Copy)]
struct Times {
    first: i64,
    last: i64,
    /// Every document has a time (a span always has one).
    all: bool,
}

/// The most segments that `State::segs` knows. Then it starts again with none.
const SEGS: usize = 4_096;

pub const WORD_COUNTS: usize = 8;
pub const WORD_NAMES: [&str; WORD_COUNTS] = [
    "segments asked",
    "of them, no document: a key or a word is not in the segment",
    "of them, answered with no list opened (the lengths of the lists)",
    "of them, answered by the pass over the lists",
    "of them, answered by the query of before: no room",
    "lists opened by the pass",
    "lists of the newest or the oldest spans made on the thread of the caller (`few`)",
    "segments that such a list left out: no document",
];
const ASKED: usize = 0;
const NONE: usize = 1;
const LENGTHS: usize = 2;
const PASS: usize = 3;
const NO_ROOM: usize = 4;
const OPENED: usize = 5;
pub(crate) const SHORT: usize = 6;
const LEFT_OUT: usize = 7;

impl State {
    pub(crate) fn add(&self, i: usize, n: u64) {
        self.counts[i].fetch_add(n, Relaxed);
    }

    fn segs(&self) -> std::sync::MutexGuard<'_, Segs> {
        self.segs.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Does this query answer the words of a store? Not with a switch of a test that asks for one of the ways of before:
/// the scan (`testing::scan_search`), or a policy of the search inside a filter (`testing::narrow` and the others).
pub(crate) fn on(state: &ScanState) -> bool {
    !state.on.load(Relaxed) && !state.words.off.load(Relaxed) && state.reader.no_policy()
}

/// `from <= started_at < to`.
type Period = (Option<i64>, Option<i64>);

/// The text of a level (one word or more, each a part of its own), its keys and its time range: the documents that
/// have every word in the input or in the output, and every key, and a time in the range.
#[derive(Clone)]
pub(crate) struct Words {
    pub words: Vec<String>,
    /// The places in `words` of those that are asked: a word that is there twice is one side.
    once: Vec<u32>,
    pub keys: Vec<Term>,
    pub range: Period,
    pub fields: Fields,
    pub state: Arc<ScanState>,
    pub ask: Arc<Ask>,
}

impl std::fmt::Debug for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Words({:?}, {:?}, {:?})", self.words, self.keys, self.range)
    }
}

impl Query for Words {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        // The store asks for no scores. With scores: the query of before, which gives what it always gave.
        if scoring.is_scoring_enabled() {
            return self.old()?.weight(scoring);
        }
        if let Some(s) = scoring.searcher() {
            self.prune(s);
        }
        Ok(Box::new(self.weight_of(scoring.schema().clone(), scoring.searcher().cloned(), vec![])))
    }
}

impl Words {
    pub(crate) fn new(words: Vec<String>, keys: Vec<Term>, range: Period, fields: Fields, state: Arc<ScanState>, ask: Arc<Ask>) -> Words {
        // In the order of the words, not a look at all of them for each one: a text can have thousands.
        let mut once: Vec<u32> = (0..words.len() as u32).collect();
        once.sort_unstable_by_key(|i| &words[*i as usize]);
        once.dedup_by_key(|i| &words[*i as usize]);
        Words { words, once, keys, range, fields, state, ask }
    }

    /// The query that this one takes the place of: each word an OR of the input and the output (scan.rs), the keys
    /// and the range next to them, inside `Narrow` when there is a key (gate 4b).
    pub(crate) fn old(&self) -> tantivy::Result<Box<dyn Query>> {
        let fs = &self.fields;
        let (mut texts, mut parts) = (Vec::with_capacity(self.words.len()), Vec::with_capacity(self.words.len()));
        for w in &self.words {
            let (q, part) = crate::query::text_part(fs, &self.state, &self.ask, self.range, &[fs.input, fs.output], &[(0, w.clone())], None, false, crate::contains::MAX_WORDS)
                .map_err(|e| tantivy::TantivyError::InternalError(format!("the query of one word: {e}")))?;
            texts.push(q);
            parts.extend(part);
        }
        let mut must = crate::query::terms_and_range(fs, &self.keys, self.range);
        must.extend(texts);
        let whole = crate::query::all_of(must, vec![], Box::new(tantivy::query::AllQuery));
        Ok(match self.keys.is_empty() {
            true => whole,
            false => Box::new(crate::narrow::Narrow { keys: self.keys.clone(), range: self.range, parts, whole, fields: *fs, state: self.state.clone(), ask: self.ask.clone() }),
        })
    }

    fn weight_of(&self, schema: Schema, searcher: Option<Searcher>, looked: Vec<(SegmentId, Look)>) -> WordsWeight {
        WordsWeight { q: self.clone(), schema, searcher, looked, old: OnceLock::new() }
    }

    /// The weight for the segments that the caller looked at (`few`).
    pub(crate) fn weight_with(&self, s: &Searcher, looked: Vec<(SegmentId, Look)>) -> WordsWeight {
        self.prune(s);
        self.weight_of(s.schema().clone(), Some(s.clone()), looked)
    }

    /// The store forgets the segments that are not in `s` any more. Once for each generation of the searcher: this
    /// query makes no part of the reader state, and the queries that make them prune at each of their searches.
    fn prune(&self, s: &Searcher) {
        let now = s.generation().generation_id() + 1;
        if self.state.words.pruned.swap(now, Relaxed) == now {
            return;
        }
        self.state.reader.prune(s);
        let segs = s.segment_readers();
        self.state.words.segs().retain(|id, _| segs.iter().any(|seg| seg.segment_id() == *id));
    }

    /// The word lists of the fields of a word in a segment (`Seg::readers`). None: no word is in it.
    fn lists(&self, seg: &SegmentReader) -> tantivy::Result<[Option<Arc<InvertedIndexReader>>; 4]> {
        let mut out = [const { None }; 4];
        if let Some(known) = self.state.words.segs().get(&seg.segment_id()) {
            let mut all = true;
            for (slot, out) in out.iter_mut().enumerate() {
                if slot % 2 == 0 || known.pointed[slot / 2] {
                    *out = known.readers[slot].upgrade();
                    all &= out.is_some();
                }
            }
            if all {
                return Ok(out);
            }
        }
        // A field with no recipe in the segment has no W there (scan.rs `answer`). Not known: W is asked.
        let mut pointed = [false; 2];
        for (which, p) in pointed.iter_mut().enumerate() {
            *p = crate::fast::has_recipe(&self.state.reader, seg, which, &mut crate::prim::Tank::free())? != Some(false);
        }
        let mut readers = [const { Weak::new() }; 4];
        let fields = [self.fields.input, self.fields.w[0], self.fields.output, self.fields.w[1]];
        // All of them with one read where they are neighbours: one request of a reader of a bucket.
        let mut read = [self.fields.input; 4];
        for (slot, field) in fields.into_iter().enumerate().filter(|(slot, _)| slot % 2 == 0 || pointed[slot / 2]) {
            read[slot] = field;
        }
        seg.open_inverted_indexes(&read)?;
        for (slot, field) in fields.into_iter().enumerate() {
            if slot % 2 == 0 || pointed[slot / 2] {
                let inv = seg.inverted_index(field)?;
                readers[slot] = Arc::downgrade(&inv);
                out[slot] = Some(inv);
            }
        }
        let mut segs = self.state.words.segs();
        if segs.len() >= SEGS {
            segs.clear();
        }
        segs.insert(seg.segment_id(), Seg { pointed, readers, times: None });
        Ok(out)
    }

    /// The word lists of a segment: what it has of each key and of each word. Nothing else is read. None: no room.
    pub(crate) fn look(&self, seg: &SegmentReader) -> tantivy::Result<Option<Look>> {
        let reader = &self.state.reader;
        let mut sides = Vec::new(); // no memory for a segment that has not all of them
        let mut lease = crate::fast::call_lease(reader, &self.ask);
        let mut add = |side| {
            if sides.len() == sides.capacity() {
                // All of the new memory, while the old one is still there.
                let most = (sides.len() * 2).max(4).min(self.keys.len() + self.once.len());
                if !crate::fast::call_grow(reader, &self.ask, &mut lease, most * std::mem::size_of::<Side>()) {
                    return false;
                }
                sides.reserve_exact(most - sides.len());
            }
            sides.push(side);
            true
        };
        for key in &self.keys {
            let inv = seg.inverted_index(key.field())?;
            let Some(info) = inv.terms().get(key.serialized_value_bytes())? else { return Ok(Some(Look::none())) };
            let n = info.doc_freq;
            if n < seg.max_doc() && !add(Side { lists: [Some((inv, info)), None, None, None], of: [n, 0] }) {
                return Ok(None);
            }
        }
        let invs = self.lists(seg)?;
        for w in self.once.iter().map(|i| &self.words[*i as usize]) {
            let (mut lists, mut of) = ([const { None }; 4], [0u32; 2]);
            for (slot, inv) in invs.iter().enumerate() {
                let Some(inv) = inv else { continue };
                if let Some(info) = inv.terms().get(w.as_bytes())? {
                    of[slot / 2] = of[slot / 2].saturating_add(info.doc_freq);
                    lists[slot] = Some((inv.clone(), info));
                }
            }
            if of == [0, 0] {
                return Ok(Some(Look::none()));
            }
            // The two lists of one field have no document together (I2): a sum of every document is every document.
            if of[0] < seg.max_doc() && of[1] < seg.max_doc() && !add(Side { lists, of }) {
                return Ok(None);
            }
        }
        sides.sort_by_key(Side::cost);
        let pieces = [&invs[1], &invs[3]].into_iter().flatten().count() * self.words.len();
        Ok(Some(Look { sides: Some(sides), pieces: pieces as u64, _lease: Some(lease) }))
    }

    /// For a list of the newest or the oldest spans: what every segment has, when the index is small and its word lists
    /// are in memory (the bounds of `ShortList`, D553). Then a segment with no document is left out before its
    /// columns are opened and before a thread is woken. None: the segments are visited in the order of their times,
    /// as before: a look at every segment would wait for a cold disk or a bucket one segment after the other, and
    /// the newest segments may be all that the list needs. The same with no room for the looks.
    pub(crate) fn few(&self, s: &Searcher, files: Option<&Terms>, most: &ShortList) -> tantivy::Result<Option<Vec<(SegmentOrdinal, Look)>>> {
        let (Some(files), segs) = (files, s.segment_readers()) else { return Ok(None) };
        if segs.len() > most.segments || s.num_docs() > most.index || !segs.iter().all(|seg| files.there(seg)) {
            return Ok(None);
        }
        let mut with = Vec::with_capacity(segs.len());
        for (ord, seg) in (0..).zip(segs) {
            let Some(look) = self.look(seg)? else { return Ok(None) };
            if look.sides.is_some() {
                with.push((ord, look));
            }
        }
        self.state.words.add(LEFT_OUT, (segs.len() - with.len()) as u64);
        Ok(Some(with))
    }

    /// The bounds of the range that a time can be in, both ends inside. None: no time is in it.
    fn bounds(&self) -> Option<(i64, i64)> {
        let last = match self.range.1 {
            None => i64::MAX,
            Some(to) => to.checked_sub(1)?,
        };
        let first = self.range.0.unwrap_or(i64::MIN);
        (first <= last).then_some((first, last))
    }
}

type List = (Arc<InvertedIndexReader>, TermInfo);

/// A key (one list) or a word (up to four: the input, W of the input, the output, W of the output) in one segment.
struct Side {
    lists: [Option<List>; 4],
    /// The documents (deleted ones too) of the input and of the output: of a key, its list and 0.
    of: [u32; 2],
}

impl Side {
    /// The most documents it can have, and what it costs to walk it.
    fn cost(&self) -> u64 {
        u64::from(self.of[0]) + u64::from(self.of[1])
    }

    /// No document is in two of its lists.
    fn apart(&self) -> bool {
        self.of[0] == 0 || self.of[1] == 0
    }
}

/// A side of a pass: some lists of a `Side`, the most documents that they have, and if no document is in two of them.
type Part<'a> = (&'a [Option<List>], u64, bool);

/// What a segment has of the keys and the words of a query.
pub(crate) struct Look {
    /// The sides that take a document out, the shortest first. None: a key or a word is not in the segment.
    sides: Option<Vec<Side>>,
    /// The text parts of which some span has a pointer in the field (`FAST_WORD` counts them).
    pieces: u64,
    _lease: Option<Lease>,
}

impl Look {
    fn none() -> Look {
        Look { sides: None, pieces: 0, _lease: None }
    }

    /// The most documents of the segment that a pass starts from. None: no document can match.
    pub(crate) fn cost(&self, seg: &SegmentReader) -> Option<u64> {
        self.sides.as_ref().map(|s| s.first().map_or(u64::from(seg.max_doc()), Side::cost))
    }
}

pub(crate) struct WordsWeight {
    q: Words,
    schema: Schema,
    searcher: Option<Searcher>,
    /// The segments that `few` looked at.
    looked: Vec<(SegmentId, Look)>,
    /// `Words::old`, when a segment has no room or somebody asks for what only it can give.
    old: OnceLock<Box<dyn Weight>>,
}

/// The answer of one segment.
enum Answer {
    None,
    All,
    /// One list alone. It is asked one document at a time by an AND or an OR: through the bits of a pass that was 1.2
    /// times the work of main (a user next to an OR of two words).
    One(One),
    Pass(Pass),
    /// A range alone, or the query of before (no room).
    Other(Box<dyn Scorer>),
}

impl WordsWeight {
    fn old(&self) -> tantivy::Result<&dyn Weight> {
        if let Some(w) = self.old.get() {
            return Ok(&**w);
        }
        let scoring = match &self.searcher {
            Some(s) => EnableScoring::disabled_from_searcher(s),
            None => EnableScoring::disabled_from_schema(&self.schema),
        };
        let w = self.q.old()?.weight(scoring)?;
        Ok(&**self.old.get_or_init(|| w))
    }

    fn counts(&self) -> &State {
        &self.q.state.words
    }

    /// The query of before, for a segment with no room.
    fn no_room(&self) -> tantivy::Result<&dyn Weight> {
        self.counts().add(NO_ROOM, 1);
        self.old()
    }

    /// Calls `f` with what the segment has. None: no room for it.
    fn with_look<T>(&self, seg: &SegmentReader, f: impl FnOnce(Option<&Look>) -> tantivy::Result<T>) -> tantivy::Result<T> {
        self.counts().add(ASKED, 1);
        let look;
        let look = match self.looked.iter().find(|(id, _)| *id == seg.segment_id()) {
            Some((_, look)) => Some(look),
            None => {
                look = self.q.look(seg)?;
                look.as_ref()
            }
        };
        if let Some(Look { pieces: n @ 1.., .. }) = look {
            self.q.state.reader.count(crate::fast::FAST_WORD, *n);
        }
        f(look)
    }

    /// The range of the query in this segment. None: no document is in it. Some(None): every document is.
    fn within(&self, seg: &SegmentReader, cost: u64) -> tantivy::Result<Option<Option<Within>>> {
        if self.q.range == (None, None) {
            return Ok(Some(None));
        }
        let Some((first, last)) = self.q.bounds() else { return Ok(None) };
        let words = &self.q.state.words;
        let known = words.segs().get(&seg.segment_id()).and_then(|s| s.times);
        let (times, col) = match known {
            Some(times) => (times, None),
            None => {
                let col = crate::fast::times_of(&self.q.state.reader, seg)?;
                let n = col.col.values.num_vals();
                let times = match n {
                    0 => Times { first: i64::MAX, last: i64::MIN, all: false },
                    _ => Times { first: col.col.min_value(), last: col.col.max_value(), all: n == seg.max_doc() },
                };
                if let Some(s) = words.segs().get_mut(&seg.segment_id()) {
                    s.times = Some(times);
                }
                (times, Some(col))
            }
        };
        if times.last < first || times.first > last {
            return Ok(None);
        }
        // A document with no time is in no range.
        if times.all && times.first >= first && times.last <= last {
            return Ok(Some(None));
        }
        let col = match col {
            Some(col) => col,
            None => crate::fast::times_of(&self.q.state.reader, seg)?,
        };
        // Many documents to ask: the first and the last time of each block of documents (edge.rs) leave out the
        // blocks that are outside the range. The first query of a segment reads its times once for that.
        let blocks = (cost * 16 > u64::from(seg.max_doc())).then(|| crate::edge::blocks_of(seg, &col.col));
        Ok(Some(Some(Within { times: col, all: times.all, first, last, blocks, there: vec![] })))
    }

    /// The sides of a segment, and the range for its documents (None: every one is in it). None: no document matches.
    fn asked<'a>(&self, seg: &SegmentReader, look: &'a Look) -> tantivy::Result<Option<(&'a [Side], Option<Within>)>> {
        if let Some(sides) = &look.sides {
            if let Some(within) = self.within(seg, sides.first().map_or(0, Side::cost))? {
                return Ok(Some((sides, within)));
            }
        }
        self.counts().add(NONE, 1);
        Ok(None)
    }

    fn answer(&self, seg: &SegmentReader, look: Option<&Look>, boost: tantivy::Score) -> tantivy::Result<Answer> {
        let Some(look) = look else { return Ok(Answer::Other(self.no_room()?.scorer(seg, boost)?)) };
        let Some((sides, within)) = self.asked(seg, look)? else { return Ok(Answer::None) };
        self.answer_of(seg, sides, within, boost)
    }

    fn answer_of(&self, seg: &SegmentReader, sides: &[Side], within: Option<Within>, boost: tantivy::Score) -> tantivy::Result<Answer> {
        if sides.is_empty() {
            self.counts().add(LENGTHS, 1);
            let Some(_) = within else { return Ok(Answer::All) };
            let range = crate::query::time_range(self.q.fields.started_at, self.q.range.0, self.q.range.1).expect("a range was asked");
            return Ok(Answer::Other(range.weight(EnableScoring::disabled_from_schema(&self.schema))?.scorer(seg, boost)?));
        }
        if let (None, [side]) = (&within, sides) {
            let mut lists = side.lists.iter().flatten();
            if let (Some((inv, info)), None) = (lists.next(), lists.next()) {
                let Some(lease) = self.room(room_of(info)) else { return Ok(Answer::Other(self.no_room()?.scorer(seg, boost)?)) };
                self.counts().add(PASS, 1);
                self.counts().add(OPENED, 1);
                return Ok(Answer::One(One { list: inv.read_postings_from_terminfo(info, IndexRecordOption::Basic)?, _lease: lease }));
            }
        }
        Ok(match self.pass(seg, sides.iter().map(|s| (&s.lists[..], s.cost(), s.apart())), within)? {
            Some(pass) => Answer::Pass(pass),
            None => Answer::Other(self.no_room()?.scorer(seg, boost)?),
        })
    }

    /// A lease of `n` bytes in the search budget of the call. None: no room.
    fn room(&self, n: usize) -> Option<Lease> {
        let reader = &self.q.state.reader;
        let mut lease = crate::fast::call_lease(reader, &self.q.ask);
        crate::fast::call_grow(reader, &self.q.ask, &mut lease, n).then_some(lease)
    }

    /// Opens the lists of a pass, after their room is reserved. None: no room.
    fn pass<'a>(&self, seg: &SegmentReader, sides: impl Iterator<Item = Part<'a>> + Clone, within: Option<Within>) -> tantivy::Result<Option<Pass>> {
        let lists: usize = sides.clone().flat_map(|s| s.0.iter().flatten()).map(|(_, info)| room_of(info)).sum();
        let Some(lease) = self.room(std::mem::size_of::<Sheets>() + lists) else { return Ok(None) };
        self.counts().add(PASS, 1);
        let mut desk = Desk::take();
        for (lists, cost, apart) in sides {
            let from = desk.open;
            // The longest first: a document that is looked up is most often in that one.
            let mut order = [None; 4];
            order.iter_mut().zip(lists).for_each(|(o, l)| *o = l.as_ref());
            order.sort_unstable_by_key(|l| std::cmp::Reverse(l.map_or(0, |l| l.1.doc_freq)));
            for (inv, info) in order.into_iter().flatten() {
                inv.read_block_postings_again(info, IndexRecordOption::Basic, desk.next())?;
            }
            let lists = from..desk.open;
            desk.sides.push(Open { lists, cost, apart });
        }
        self.counts().add(OPENED, desk.open as u64);
        crate::fast::hold(&self.q.state.reader);
        Ok(Some(Pass { desk, max_doc: seg.max_doc(), within, start: 0, end: 0, size: SMALL as u32 * 64, word: 0, base: 0, left: 0..0, floor: 0, asked: 0, doc: 0, _lease: lease }))
    }

    /// The count of a segment with no deleted document.
    fn count_all(&self, seg: &SegmentReader, look: Option<&Look>) -> tantivy::Result<u32> {
        let Some(look) = look else { return self.no_room()?.count(seg) };
        let Some((sides, within)) = self.asked(seg, look)? else { return Ok(0) };
        if let ([side], None) = (sides, &within) {
            // One word or one key alone: the lengths of its lists, less the documents that are in both text fields.
            if side.apart() {
                self.counts().add(LENGTHS, 1);
                return Ok(side.cost() as u32);
            }
            let (input, output) = side.lists.split_at(2);
            let mut both = [(input, u64::from(side.of[0]), true), (output, u64::from(side.of[1]), true)];
            both.sort_by_key(|s| s.1);
            return match self.pass(seg, both.into_iter(), None)? {
                Some(mut pass) => Ok((side.cost() - pass.count_all()) as u32),
                None => self.no_room()?.count(seg),
            };
        }
        Ok(match self.answer_of(seg, sides, within, 1.0)? {
            Answer::None => 0,
            Answer::All => seg.max_doc(),
            Answer::One(mut one) => one.count_including_deleted(),
            Answer::Pass(mut pass) => pass.count_all() as u32,
            Answer::Other(mut s) => s.count_including_deleted(),
        })
    }
}

impl Weight for WordsWeight {
    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        self.with_look(seg, |look| {
            Ok(match self.answer(seg, look, boost)? {
                Answer::None => Box::new(EmptyScorer) as Box<dyn Scorer>,
                Answer::All => Box::new(AllScorer::new(seg.max_doc())),
                Answer::One(one) => Box::new(ConstScorer::new(one, boost)),
                Answer::Pass(mut pass) => {
                    pass.advance();
                    Box::new(ConstScorer::new(pass, boost))
                }
                Answer::Other(s) => s,
            })
        })
    }

    fn count(&self, seg: &SegmentReader) -> tantivy::Result<u32> {
        let Some(alive) = seg.alive_bitset() else { return self.with_look(seg, |look| self.count_all(seg, look)) };
        // Deleted documents are still in the lists: each document of the answer is asked for.
        self.with_look(seg, |look| {
            Ok(match self.answer(seg, look, 1.0)? {
                Answer::None => 0,
                Answer::All => seg.num_docs(),
                Answer::One(mut one) => one.count(alive),
                Answer::Pass(mut pass) => pass.count_alive(alive) as u32,
                Answer::Other(mut s) => s.count(alive),
            })
        })
    }

    fn for_each_no_score(&self, seg: &SegmentReader, callback: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        let mut buffer = [0; COLLECT_BLOCK_BUFFER_LEN];
        let mut each = |docs: &mut dyn DocSet| loop {
            let n = docs.fill_buffer(&mut buffer);
            callback(&buffer[..n]);
            if n < buffer.len() {
                return;
            }
        };
        self.with_look(seg, |look| {
            match self.answer(seg, look, 1.0)? {
                Answer::None => {}
                Answer::All => each(&mut AllScorer::new(seg.max_doc())),
                Answer::One(mut one) => each(&mut one),
                Answer::Pass(mut pass) => {
                    pass.advance();
                    each(&mut pass)
                }
                Answer::Other(mut s) => each(&mut *s),
            }
            Ok(())
        })
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.old()?.explain(seg, doc)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The pass

type Bits = [u64; WIDE];

/// The bytes of an open list: its cursor, and its own bytes, which a read over more than one packed block copies
/// (packed.rs). A list inside one block is a slice of it, and the budget of the cache counts that block.
fn room_of(info: &TermInfo) -> usize {
    crate::fast::CURSOR_BYTES + info.postings_range.len()
}

/// One list alone, with its room.
struct One {
    list: SegmentPostings,
    _lease: Lease,
}

impl DocSet for One {
    #[inline]
    fn advance(&mut self) -> DocId {
        self.list.advance()
    }

    #[inline]
    fn seek(&mut self, target: DocId) -> DocId {
        self.list.seek(target)
    }

    #[inline]
    fn doc(&self) -> DocId {
        self.list.doc()
    }

    fn size_hint(&self) -> u32 {
        self.list.size_hint()
    }
}

/// What a pass works with: its windows and its cursors.
struct Sheets {
    bits: Bits,
    /// The window of a longer side.
    other: Bits,
    /// The shortest first. It decides the windows; the others follow.
    sides: Vec<Open>,
    /// The cursors of the sides, one side after the other: the first `open` of them. The others are closed.
    lists: Vec<Cursor>,
    open: usize,
}

/// The sheets of one pass. They are used again by a later one: a search of a rare word took as long to make them new
/// for each segment (16 KB of zeros, a KB for each list) as to read its lists (F175). At most `DESKS` lie idle in
/// the process, each with room for at most `LISTS` cursors (0.6 MB in all: what a search of many words needed more goes
/// back), and they hold no bytes of a file.
struct Desk(Option<Box<Sheets>>);

const DESKS: usize = 16;
const LISTS: usize = 16;
static IDLE: Mutex<Vec<Box<Sheets>>> = Mutex::new(Vec::new());

impl Desk {
    /// The windows hold what the pass before left in them: a pass clears the words of a window before it uses them.
    fn take() -> Desk {
        let idle = IDLE.lock().unwrap_or_else(|e| e.into_inner()).pop();
        Desk(Some(idle.unwrap_or_else(|| Box::new(Sheets { bits: [0; WIDE], other: [0; WIDE], sides: vec![], lists: vec![], open: 0 }))))
    }
}

impl std::ops::Deref for Desk {
    type Target = Sheets;
    #[inline(always)]
    fn deref(&self) -> &Sheets {
        self.0.as_ref().expect("sheets until it is dropped")
    }
}

impl std::ops::DerefMut for Desk {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Sheets {
        self.0.as_mut().expect("sheets until it is dropped")
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let Some(mut s) = self.0.take() else { return };
        s.sides.clear();
        s.sides.shrink_to(LISTS);
        s.lists.truncate(LISTS);
        s.lists.shrink_to(LISTS);
        // Closed: no cursor keeps the bytes of a file. After an error or a panic too.
        for c in s.lists.iter_mut().take(s.open) {
            c.list.close();
        }
        s.open = 0;
        let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < DESKS {
            idle.push(s);
        }
    }
}

impl Sheets {
    /// The next cursor, to be opened.
    fn next(&mut self) -> &mut BlockSegmentPostings {
        if self.open == self.lists.len() {
            self.lists.push(Cursor { list: BlockSegmentPostings::empty(), at: 0 });
        }
        self.open += 1;
        let c = &mut self.lists[self.open - 1];
        c.at = 0;
        &mut c.list
    }
}

/// A list and a place in it: every document before `at` was used, or nobody needs it.
struct Cursor {
    list: BlockSegmentPostings,
    at: usize,
}

impl Cursor {
    /// `TERMINATED` at the end (a block is filled up with it).
    #[inline]
    fn doc(&self) -> DocId {
        self.list.doc(self.at)
    }

    #[inline]
    fn seek(&mut self, target: DocId) -> DocId {
        if self.doc() < target {
            self.at = self.list.seek(target);
        }
        self.doc()
    }

    /// Calls `each` with the documents before `end`, in runs of one block, and goes behind them.
    #[inline(always)]
    fn take(&mut self, end: DocId, mut each: impl FnMut(&[DocId])) {
        loop {
            let docs = &self.list.docs()[self.at..];
            let Some(&last) = docs.last() else { return };
            if last >= end {
                let n = docs.partition_point(|d| *d < end);
                each(&docs[..n]);
                self.at += n;
                return;
            }
            each(docs);
            self.list.advance();
            self.at = 0;
        }
    }
}

/// The lists of a key or of a word, open: their places in `Sheets::lists`.
struct Open {
    lists: Range<usize>,
    cost: u64,
    /// No document is in two of the lists.
    apart: bool,
}

/// No document before this one is left in the lists of a side.
fn first(side: &[Cursor]) -> DocId {
    side.iter().map(Cursor::doc).min().unwrap_or(TERMINATED)
}

fn seek(side: &mut [Cursor], target: DocId) {
    for l in side {
        l.seek(target);
    }
}

#[inline]
fn has(side: &mut [Cursor], doc: DocId) -> bool {
    side.iter_mut().any(|l| l.seek(doc) == doc)
}

/// Puts the documents of a side before `end` into the window. Gives how many it put there (one in two lists is two),
/// and the last one.
fn put(side: &mut [Cursor], end: DocId, bits: &mut Bits) -> (u64, DocId) {
    let (mut n, mut last) = (0, 0);
    for l in side {
        l.take(end, |docs| {
            for &d in docs {
                bits[(d / 64) as usize % WIDE] |= 1 << (d % 64);
            }
            n += docs.len() as u64;
            last = last.max(docs.last().copied().unwrap_or(0));
        });
    }
    (n, last)
}

/// How many of the documents of a side before `end` are in the window (a side that is `apart` only).
fn count_in(side: &mut [Cursor], end: DocId, bits: &Bits) -> u64 {
    let mut n = 0;
    for l in side {
        l.take(end, |docs| n += docs.iter().map(|&d| bits[(d / 64) as usize % WIDE] >> (d % 64) & 1).sum::<u64>());
    }
    n
}

/// The time range, for the documents that are left.
struct Within {
    times: Arc<crate::fast::Times>,
    /// Every document has a time.
    all: bool,
    first: i64,
    last: i64,
    /// edge.rs: the first and the last time of each block of `edge::BLOCK` documents.
    blocks: Option<crate::edge::Blocks>,
    /// The documents of one block that are in the range.
    there: Vec<DocId>,
}

/// The words of bits of a block of times.
const BLOCK_WORDS: usize = (crate::edge::BLOCK / 64) as usize;

/// A window ends before this many blocks (4,096 documents) with no time of the range.
const GAP: usize = 8;

impl Within {
    /// Can a document of the block be in the range?
    #[inline]
    fn meets(&self, (first, last): &(i64, i64)) -> bool {
        *last >= self.first && *first <= self.last
    }

    /// The first document from `doc` on whose block can hold a time of the range.
    fn next(&self, doc: DocId) -> DocId {
        let Some(blocks) = &self.blocks else { return doc };
        let at = (doc / crate::edge::BLOCK) as usize;
        match blocks.iter().skip(at).position(|b| self.meets(b)) {
            None => TERMINATED,
            Some(0) => doc,
            Some(n) => (at + n) as DocId * crate::edge::BLOCK,
        }
    }

    /// Where a window from `doc` (a place that `next` gave) to `end` can stop: the documents between are outside.
    fn end(&self, doc: DocId, end: DocId) -> DocId {
        let Some(blocks) = &self.blocks else { return end };
        let mut last = (doc / crate::edge::BLOCK) as usize;
        for (i, b) in blocks.iter().enumerate().take(end.div_ceil(crate::edge::BLOCK) as usize).skip(last) {
            if self.meets(b) {
                last = i;
            } else if i - last >= GAP {
                break;
            }
        }
        end.min((last as DocId + 1) * crate::edge::BLOCK)
    }

    /// Takes the documents outside the range out of a window whose first document is `start`, the first one of a block,
    /// and which has at most `n` documents. Gives how many are left.
    fn keep(&mut self, start: DocId, n: u64, bits: &mut [u64]) -> u64 {
        // Many of the documents: the column gives all that are in the range, at less for each than for one that is asked.
        let many = n * MANY > bits.len() as u64 * 64;
        let (mut docs, mut asked, mut left) = ([0; 64], 0, 0);
        for at in (0..bits.len()).step_by(BLOCK_WORDS) {
            let from = start + at as u32 * 64;
            let to = bits.len().min(at + BLOCK_WORDS);
            let words = &mut bits[at..to];
            if let Some(blocks) = &self.blocks {
                let block = &blocks[(from / crate::edge::BLOCK) as usize];
                if !self.meets(block) {
                    words.fill(0);
                    continue;
                }
                if self.all && block.0 >= self.first && block.1 <= self.last {
                    left += words.iter().map(|w| u64::from(w.count_ones())).sum::<u64>();
                    continue;
                }
            }
            if many {
                let end = self.times.col.num_docs().min(from + crate::edge::BLOCK);
                self.there.clear();
                self.times.col.get_docids_for_value_range(self.first..=self.last, from..end, &mut self.there);
                let mut inside = [0u64; BLOCK_WORDS];
                self.there.iter().for_each(|d| inside[((d - from) / 64) as usize] |= 1 << (d % 64));
                for (w, i) in words.iter_mut().zip(inside) {
                    *w &= i;
                    left += u64::from(w.count_ones());
                }
                continue;
            }
            for w in at..to {
                let mut x = bits[w];
                while x != 0 {
                    docs[asked] = start + w as u32 * 64 + x.trailing_zeros();
                    x &= x - 1;
                    asked += 1;
                    if asked == docs.len() {
                        left += self.each(start, &docs, bits);
                        asked = 0;
                    }
                }
            }
        }
        left + self.each(start, &docs[..asked], bits)
    }

    /// Asks the column for the times of at most 64 documents in one call, and takes those outside the range out.
    fn each(&self, start: DocId, docs: &[DocId], bits: &mut [u64]) -> u64 {
        let (mut times, mut left) = ([None; 64], 0);
        self.times.col.first_vals(docs, &mut times[..docs.len()]);
        for (&d, t) in docs.iter().zip(&times) {
            let inside = t.is_some_and(|t| t >= self.first && t <= self.last);
            bits[((d - start) / 64) as usize] &= !(u64::from(!inside) << (d % 64));
            left += u64::from(inside);
        }
        left
    }
}

/// The documents that are in every side and in the range, in order. A new one is before its first document
/// (`advance` goes to it).
pub(crate) struct Pass {
    desk: Desk,
    max_doc: u32,
    within: Option<Within>,
    /// The window is `start..end`. The word of `bits` of a document is its number / 64, in a ring of `WIDE` words.
    start: DocId,
    end: DocId,
    /// The documents of the next window: 512 for the first one and after a jump of the caller (`seek`), then four
    /// times as many in each, at most 65,536. A caller that goes from place to place does not pay for what it does
    /// not read, and the documents of a user lie close together.
    size: u32,
    /// The documents of the window after `doc`: what is left of the word of `doc` (`word`, whose first document is
    /// `base`), and the words of `bits` that were not walked yet.
    word: u64,
    base: DocId,
    left: Range<usize>,
    /// No document before this one is wanted.
    floor: DocId,
    /// The last document that `seek_danger` was asked for.
    asked: DocId,
    doc: DocId,
    _lease: Lease,
}

impl Pass {
    /// The cursors of side `i`.
    fn side(&mut self, i: usize) -> &mut [Cursor] {
        let s = &mut *self.desk;
        &mut s.lists[s.sides[i].lists.clone()]
    }

    /// Starts the next window that has a document of the shortest side, and puts that side into it. Gives how many
    /// documents it put there (`Open::put`). None: no document is left.
    fn start(&mut self) -> Option<u64> {
        let mut at = first(self.side(0));
        loop {
            if let Some(w) = &self.within {
                self.floor = self.floor.max(w.next(at.max(self.floor)));
            }
            if at >= self.floor {
                break;
            }
            let floor = self.floor;
            seek(self.side(0), floor);
            at = first(self.side(0));
        }
        if at >= self.max_doc {
            return None;
        }
        // It starts at the block of its first document and ends at a place that is a whole number of windows, so it
        // never goes round the ring. Not after the end of the segment: a store has many small ones, and each word of a
        // window is work.
        let size = self.size;
        self.size = (size * 4).min(WIDE as u32 * 64);
        self.start = at / crate::edge::BLOCK * crate::edge::BLOCK;
        self.end = ((at / size + 1) * size).min(self.max_doc.next_multiple_of(64));
        if let Some(w) = &self.within {
            self.end = w.end(at, self.end);
        }
        let w = (self.start / 64) as usize % WIDE;
        self.left = w..w + ((self.end - self.start) / 64) as usize;
        let s = &mut *self.desk;
        s.bits[self.left.clone()].fill(0);
        let (n, last) = put(&mut s.lists[s.sides[0].lists.clone()], self.end, &mut s.bits);
        // The documents of a trace or of a user lie close together: the window ends after the last one, so the longer
        // sides are asked for that part only.
        self.end = (last / 64 + 1) * 64;
        self.left.end = w + ((self.end - self.start) / 64) as usize;
        Some(n)
    }

    /// Side `i` takes the documents that it does not have out of the window, where at most `n` are left. Gives how
    /// many are left. Its short lists go into a window of their own; what is not there is looked up in its long ones.
    /// `count`: only the number is asked for, the window can be left as it is.
    fn and(&mut self, i: usize, n: u64, count: bool) -> u64 {
        let (start, end, max_doc) = (self.start, self.end, u64::from(self.max_doc));
        let s = &mut *self.desk;
        let side = &mut s.lists[s.sides[i].lists.clone()];
        // About how many documents a list has in the window, from its length: they are walked, or each of the `n`
        // documents is looked up.
        let look_up = |l: &Cursor| {
            let here = u64::from(l.list.doc_freq()) * u64::from(end - start) / max_doc;
            n.min(here) * GO_ON + n * ASK < here
        };
        let (long, short) = side.split_at_mut(side.partition_point(look_up)); // the longest is the first
        seek(short, start);
        if count && long.is_empty() && s.sides[i].apart {
            return count_in(short, end, &s.bits);
        }
        s.other[self.left.clone()].fill(0);
        put(short, end, &mut s.other);
        let mut left = 0;
        for (k, (a, b)) in s.bits[self.left.clone()].iter_mut().zip(&s.other[self.left.clone()]).enumerate() {
            if *a == 0 {
                continue;
            }
            let mut x = if long.is_empty() { 0 } else { *a & !b };
            *a &= b;
            while x != 0 {
                let bit = x.trailing_zeros();
                x &= x - 1;
                *a |= u64::from(has(long, start + k as u32 * 64 + bit)) << bit;
            }
            left += u64::from(a.count_ones());
        }
        left
    }

    /// The next window that has a document of the answer, and how many it has (with one side and no range: at most).
    /// `count`: only the number is asked for. None: there is no other one.
    fn fill(&mut self, count: bool) -> Option<u64> {
        while let Some(mut n) = self.start() {
            let sides = self.desk.sides.len();
            for i in 1..sides {
                if n > 0 {
                    n = self.and(i, n, count && i + 1 == sides && self.within.is_none());
                }
            }
            if let (Some(w), true) = (&mut self.within, n > 0) {
                n = w.keep(self.start, n, &mut self.desk.bits[self.left.clone()]);
            }
            if n > 0 {
                return Some(n);
            }
        }
        self.left = 0..0;
        None
    }

    /// The count of every document, deleted ones too, of a new pass.
    fn count_all(&mut self) -> u64 {
        debug_assert!(self.desk.sides.len() > 1 || self.within.is_some(), "a document can be in two lists of one side");
        std::iter::from_fn(|| self.fill(true)).sum()
    }

    /// The count of the documents that are not deleted, of a new pass.
    fn count_alive(&mut self, alive: &AliveBitSet) -> u64 {
        let mut total = 0;
        while self.fill(false).is_some() {
            for (k, w) in self.left.clone().enumerate() {
                let mut x = self.desk.bits[w];
                while x != 0 {
                    total += u64::from(alive.is_alive(self.start + k as u32 * 64 + x.trailing_zeros()));
                    x &= x - 1;
                }
            }
        }
        total
    }

    /// Goes to the next word that has a document. False: the pass is at its end.
    fn next_word(&mut self) -> bool {
        loop {
            while self.left.start < self.left.end {
                let w = self.left.start;
                self.left.start += 1;
                self.word = self.desk.bits[w];
                if self.word != 0 {
                    self.base = self.start + (w - (self.start / 64) as usize % WIDE) as u32 * 64;
                    return true;
                }
            }
            if self.fill(false).is_none() {
                self.stop();
                return false;
            }
        }
    }

    /// The end of the answer, at once.
    fn stop(&mut self) -> DocId {
        (self.word, self.left) = (0, 0..0);
        self.floor = TERMINATED;
        self.doc = TERMINATED;
        TERMINATED
    }
}

impl DocSet for Pass {
    #[inline]
    fn advance(&mut self) -> DocId {
        if self.word == 0 && (self.doc == TERMINATED || !self.next_word()) {
            return TERMINATED;
        }
        self.doc = self.base + self.word.trailing_zeros();
        self.word &= self.word - 1;
        self.doc
    }

    fn seek(&mut self, target: DocId) -> DocId {
        if target <= self.doc {
            return self.doc;
        }
        if target >= TERMINATED {
            return self.stop();
        }
        if target >= self.end {
            (self.word, self.left, self.floor, self.size) = (0, 0..0, target, SMALL as u32 * 64);
        } else if self.word != 0 && target - self.base < 64 {
            self.word &= u64::MAX << (target - self.base);
        } else {
            // `target` is in the window: the words before its own are done.
            self.word = 0;
            let w = (target / 64) as usize % WIDE;
            if w >= self.left.start && w < self.left.end {
                self.left.start = w;
                self.desk.bits[w] &= u64::MAX << (target % 64);
            }
        }
        self.advance()
    }

    fn seek_danger(&mut self, target: DocId) -> SeekDangerResult {
        let near = target < self.asked.saturating_add(crate::edge::BLOCK);
        self.asked = target;
        if near || target < self.end || target >= TERMINATED {
            let doc = self.seek(target);
            return if doc == target && target < TERMINATED { SeekDangerResult::Found } else { SeekDangerResult::SeekLowerBound(doc) };
        }
        // Far from the last question: the lists are asked for this one document, and no window is made for it.
        (self.word, self.left, self.end) = (0, 0..0, 0);
        for i in 0..self.desk.sides.len() {
            let side = self.side(i);
            if !has(side, target) {
                self.floor = first(side);
                return SeekDangerResult::SeekLowerBound(self.floor);
            }
        }
        self.floor = target + 1;
        let word = &mut [1 << (target % 64)];
        if self.within.as_ref().is_some_and(|w| w.each(target / 64 * 64, &[target], word) == 0) {
            return SeekDangerResult::SeekLowerBound(self.floor);
        }
        self.doc = target;
        SeekDangerResult::Found
    }

    #[inline]
    fn doc(&self) -> DocId {
        self.doc
    }

    fn size_hint(&self) -> u32 {
        // Some documents are in both fields: 4 of 5, as Tantivy says of an OR. An AND of Tantivy goes by it.
        let side = &self.desk.sides[0];
        let docs = if side.apart { side.cost } else { side.cost * 4 / 5 };
        docs.min(u64::from(self.max_doc)) as u32
    }

    fn cost(&self) -> u64 {
        self.desk.sides.iter().map(|s| s.cost).sum()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use tantivy::collector::{Count, DocSetCollector};
    use tantivy::directory::RamDirectory;
    use tantivy::query::{BooleanQuery, EnableScoring, Occur, QueryClone};
    use tantivy::schema::TantivyDocument;
    use tantivy::{Index, IndexWriter};

    use super::*;
    use crate::span::{schema, Fields};

    /// The same numbers in every run.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u32) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) % u64::from(n)) as u32
        }
    }

    /// One document as the test knows it: the words of each of the four lists, its keys, its time.
    #[derive(Clone, Default)]
    struct Row {
        lists: [BTreeSet<String>; 4],
        user: Option<&'static str>,
        kind: Option<&'static str>,
        at: Option<i64>,
        dead: bool,
    }

    /// Segments of rows, the index of them, and its searcher.
    struct World {
        index: Index,
        writer: IndexWriter,
        fs: Fields,
        rows: Vec<Vec<Row>>,
        searcher: Searcher,
        state: Arc<ScanState>,
    }

    impl World {
        /// One segment for each list of rows. A document has a recipe (a pointer) in a field when its W list has a
        /// word, as in a store.
        fn new(rows: Vec<Vec<Row>>) -> World {
            let schema = schema();
            let fs = Fields::new(&schema).unwrap();
            let cache = crate::packed::Cache::new(crate::packed::CACHE_BYTES);
            let dir = crate::packed::Packed::new(RamDirectory::create(), &cache);
            let index = Index::create(dir, schema, Default::default()).unwrap();
            crate::tokenizer::register(&index);
            let mut writer: IndexWriter = index.writer_with_num_threads(1, 200_000_000).unwrap();
            writer.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
            let (user, kind) = (fs.user_id, fs.kind);
            for rows in &rows {
                for (i, row) in rows.iter().enumerate() {
                    let mut d = TantivyDocument::new();
                    for (list, field) in row.lists.iter().zip([fs.input, fs.w[0], fs.output, fs.w[1]]) {
                        if !list.is_empty() {
                            d.add_text(field, list.iter().cloned().collect::<Vec<_>>().join(" "));
                        }
                    }
                    for which in 0..2 {
                        if !row.lists[2 * which + 1].is_empty() {
                            d.add_u64(fs.r[which], 1);
                        }
                    }
                    row.user.iter().for_each(|u| d.add_text(user, u));
                    row.kind.iter().for_each(|k| d.add_text(kind, k));
                    row.at.iter().for_each(|t| d.add_i64(fs.started_at, *t));
                    d.add_text(fs.span_id, format!("{i}"));
                    writer.add_document(d).unwrap();
                }
                writer.commit().unwrap();
            }
            let searcher = index.reader().unwrap().searcher();
            // The segments in the order of `rows`: each has its own number of documents.
            let order: Vec<usize> = searcher.segment_readers().iter().map(|s| rows.iter().position(|r| r.len() as u32 == s.max_doc()).expect("a segment for each list")).collect();
            let rows = order.into_iter().map(|i| rows[i].clone()).collect();
            World { index, writer, fs, rows, searcher, state: Arc::default() }
        }

        /// Deletes documents (by their number in every segment): the segments stay, each with a new list of the dead.
        fn delete(&mut self, docs: &[u32]) {
            for d in docs {
                self.writer.delete_term(Term::from_field_text(self.fs.span_id, &d.to_string()));
                self.rows.iter_mut().filter(|r| r.len() > *d as usize).for_each(|r| r[*d as usize].dead = true);
            }
            let before: Vec<_> = self.searcher.segment_readers().iter().map(|s| s.segment_id()).collect();
            self.writer.commit().unwrap();
            self.searcher = self.index.reader().unwrap().searcher();
            let after: Vec<_> = self.searcher.segment_readers().iter().map(|s| s.segment_id()).collect();
            assert_eq!(before, after, "the same segments");
        }

        fn ask(&self, words: &[&str], user: Option<&str>, kind: Option<&str>, range: (Option<i64>, Option<i64>)) -> Words {
            let mut keys: Vec<Term> = user.iter().map(|u| Term::from_field_text(self.fs.user_id, u)).collect();
            keys.extend(kind.iter().map(|k| Term::from_field_text(self.fs.kind, k)));
            let (_scope, ask) = crate::fast::ask_scope(&self.state.reader);
            Words::new(words.iter().map(|w| w.to_string()).collect(), keys, range, self.fs, self.state.clone(), ask)
        }

        /// The documents of segment `i` that a query means, the dead ones too: read from the rows, with no index.
        fn meant(&self, i: usize, q: &Words) -> Vec<DocId> {
            let key = |row: &Row, k: &Term| [row.user, row.kind].iter().flatten().any(|v| [self.fs.user_id, self.fs.kind].iter().any(|f| Term::from_field_text(*f, v) == *k));
            let hit = |row: &Row| {
                q.words.iter().all(|w| row.lists.iter().any(|l| l.contains(w)))
                    && q.keys.iter().all(|k| key(row, k))
                    && (q.range == (None, None) || row.at.is_some_and(|t| q.range.0.is_none_or(|from| t >= from) && q.range.1.is_none_or(|to| t < to)))
            };
            self.rows[i].iter().enumerate().filter(|(_, r)| hit(r)).map(|(d, _)| d as DocId).collect()
        }
    }

    /// Walks a scorer by every call of `DocSet` in an order of chance, and checks each answer against the documents.
    fn walk(s: &mut dyn Scorer, docs: &[DocId], max_doc: DocId, rng: &mut Rng) {
        let from = |d: DocId| docs.get(docs.partition_point(|x| *x < d)).copied().unwrap_or(TERMINATED);
        let mut at = from(0);
        assert_eq!(s.doc(), at, "the first document");
        let far = 1 + rng.below(80_000);
        let mut steps = 0;
        while at != TERMINATED {
            steps += 1;
            match rng.below(if steps > 3_000 { 1 } else { 5 }) {
                0 => {
                    // Whole buffers, and the place after each.
                    let mut buffer = [0; COLLECT_BLOCK_BUFFER_LEN];
                    let n = s.fill_buffer(&mut buffer);
                    let i = docs.partition_point(|x| *x < at);
                    let want = &docs[i..docs.len().min(i + buffer.len())];
                    assert_eq!(&buffer[..n], want, "a buffer from {at}");
                    at = docs.get(i + n).copied().unwrap_or(TERMINATED);
                    if n == buffer.len() || at == TERMINATED {
                        assert_eq!(s.doc(), at, "after a buffer");
                    }
                }
                1 | 2 => {
                    at = from(at + 1);
                    assert_eq!(s.advance(), at);
                }
                3 => {
                    let target = at + rng.below(far);
                    at = from(target);
                    assert_eq!(s.seek(target), at, "seek {target}");
                }
                _ => {
                    // Only looks that go forward, until one finds its document.
                    let mut target = at + 1;
                    loop {
                        target = (target + rng.below(far)).min(max_doc + 70);
                        if rng.below(3) == 0 {
                            target = from(target).min(max_doc + 70);
                        }
                        match s.seek_danger(target) {
                            SeekDangerResult::Found => {
                                assert_eq!(from(target), target, "found {target}, which is not there");
                                at = target;
                                break;
                            }
                            SeekDangerResult::SeekLowerBound(next) => {
                                assert_ne!(from(target), target, "{target} is there and was not found");
                                assert!(next > target && next <= from(target), "{target}: {next}, the next one is {}", from(target));
                                if from(target) == TERMINATED {
                                    return;
                                }
                                target = next.min(from(target));
                            }
                        }
                    }
                }
            }
            assert_eq!(s.doc(), at);
        }
        assert_eq!((s.advance(), s.doc(), s.seek(TERMINATED)), (TERMINATED, TERMINATED, TERMINATED));
    }

    /// Every way that Tantivy and the store ask a query, against the rows.
    fn check(w: &World, q: &Words, rng: &mut Rng) -> usize {
        let weight = q.weight(EnableScoring::disabled_from_searcher(&w.searcher)).unwrap();
        let old = q.old().unwrap();
        let (mut all, mut live) = (0, 0);
        for (i, seg) in w.searcher.segment_readers().iter().enumerate() {
            let docs = w.meant(i, q);
            let mut got = Vec::new();
            weight.for_each_no_score(seg, &mut |d| got.extend_from_slice(d)).unwrap();
            assert_eq!(got, docs, "for_each_no_score {q:?}");
            let alive = docs.iter().filter(|d| !w.rows[i][**d as usize].dead).count();
            assert_eq!(weight.count(seg).unwrap() as usize, alive, "count {q:?}");
            for _ in 0..3 {
                walk(&mut *weight.scorer(seg, 1.0).unwrap(), &docs, seg.max_doc(), rng);
            }
            assert_eq!(weight.scorer(seg, 1.0).unwrap().count_including_deleted() as usize, docs.len());
            all += docs.len();
            live += alive;
        }
        // Inside an AND, an OR and a NOT of Tantivy, and the query of before.
        let mine = w.searcher.search(q, &DocSetCollector).unwrap();
        assert_eq!((mine.len(), w.searcher.search(q, &Count).unwrap()), (live, live), "{q:?}");
        assert_eq!(w.searcher.search(&*old, &DocSetCollector).unwrap(), mine, "the query of before: {q:?}");
        let other = w.ask(&["some"], None, None, (None, None));
        let others = w.searcher.search(&other, &DocSetCollector).unwrap();
        for (occurs, want) in [([Occur::Must, Occur::Must], &mine & &others), ([Occur::Should, Occur::Should], &mine | &others), ([Occur::Must, Occur::MustNot], &mine - &others), ([Occur::MustNot, Occur::Must], &others - &mine)] {
            let b = BooleanQuery::new(vec![(occurs[0], q.box_clone()), (occurs[1], other.box_clone())]);
            assert_eq!(w.searcher.search(&b, &DocSetCollector).unwrap(), want, "{b:?}");
            assert_eq!(w.searcher.search(&b, &Count).unwrap(), want.len(), "{b:?}");
        }
        all
    }

    fn counts(w: &World) -> [u64; WORD_COUNTS] {
        std::array::from_fn(|i| w.state.words.counts[i].load(Relaxed))
    }

    /// Rows with words from "none" to "full", each in the lists by chance: a field and its W never have a word of one
    /// document together (I2), the two fields often have.
    fn rows(n: u32, rng: &mut Rng, pieces: bool, times: u32) -> Vec<Row> {
        let words = [("full", 1), ("many", 3), ("some", 40), ("few", 900), ("rare", 20_000)];
        (0..n)
            .map(|i| {
                let mut row = Row::default();
                for (word, one_in) in words {
                    for field in 0..2 {
                        if word == "full" && field == 0 || rng.below(one_in) == 0 && (word != "full" || rng.below(2) == 0) {
                            let list = 2 * field + usize::from(pieces && rng.below(2) == 0);
                            row.lists[list].insert(word.into());
                        }
                    }
                }
                if rng.below(700) == 0 {
                    row.lists[usize::from(pieces && i % 3 == 0)].insert("inonly".into());
                }
                if pieces && rng.below(500) == 0 {
                    row.lists[3].insert("ponly".into()); // only in W of the output
                }
                row.user = (rng.below(300) == 0).then_some("u1").or((i / 5_000 == 1).then_some("u2"));
                row.kind = Some(["llm", "tool"][usize::from(rng.below(4) == 0)]);
                // In order, in order but a little mixed, in no order; and a document with no time.
                row.at = Some(match times {
                    0 => i64::from(i),
                    1 => i64::from(i) + i64::from(rng.below(2_000)),
                    _ => i64::from(rng.below(n)),
                });
                if times == 3 && i % 1_000 == 999 {
                    row.at = None;
                }
                row
            })
            .collect()
    }

    /// One, two and three words, with and with no keys, with ranges of every kind, in segments of several sizes, with
    /// pieces and with none, before and after documents die in the same segments.
    #[test]
    fn the_answers_of_lists_of_every_kind() {
        let mut rng = Rng(11);
        let mut found = 0;
        for pieces in [true, false] {
            let sizes = [(70_001, 0), (3_000, 1), (9_000, 2), (4_096, 3), (64, 0), (1, 0), (140_000, 2)];
            let segments = sizes.iter().map(|(n, t)| rows(*n, &mut rng, pieces, *t)).collect();
            let mut w = World::new(segments);
            for round in 0..3 {
                let old = w.searcher.clone();
                if round > 0 {
                    // Never the first one: a segment with no document alive goes away at the commit.
                    let dead: Vec<u32> = (0..if round == 1 { 40 } else { 2_000 }).map(|_| 1 + rng.below(80_000)).collect();
                    let alive = (w.rows.clone(), w.searcher.clone());
                    w.delete(&dead);
                    // The reader of before still has them: its own list of the dead, the same segments.
                    let after = (std::mem::replace(&mut w.rows, alive.0), std::mem::replace(&mut w.searcher, alive.1));
                    let q = w.ask(&["many"], None, None, (None, None));
                    found += check(&w, &q, &mut rng);
                    (w.rows, w.searcher) = after;
                    drop(old);
                }
                for i in 0..130 {
                    let all = ["full", "many", "some", "few", "rare", "inonly", "ponly", "nowhere"];
                    let one = |rng: &mut Rng| all[rng.below(if i % 9 == 0 { 8 } else { 7 }) as usize];
                    let words: Vec<&str> = (0..1 + rng.below(3)).map(|_| one(&mut rng)).collect();
                    let user = [None, None, None, Some("u1"), Some("u2"), Some("nobody")][rng.below(if i % 7 == 0 { 6 } else { 5 }) as usize];
                    let kind = [None, None, Some("llm"), Some("tool")][rng.below(4) as usize];
                    let a = i64::from(rng.below(80_000)) - 1_000;
                    let range = match rng.below(6) {
                        0 => (Some(a), None),
                        1 => (None, Some(a)),
                        2 => (Some(a), Some(a + 1 + i64::from(rng.below(3_000)))),
                        3 => (Some(a), Some(a - i64::from(rng.below(2)))), // nothing is in it
                        _ => (None, None),
                    };
                    found += check(&w, &w.ask(&words, user, kind, range), &mut rng);
                }
            }
            let n = counts(&w);
            assert!(n[NONE] > 100 && n[LENGTHS] > 100 && n[PASS] > 1_000 && n[NO_ROOM] == 0, "{n:?}");
        }
        assert!(found > 1_000_000, "{found}");
    }

    /// The documents on both sides of every border: of a word of bits, a block of a list, a small and a wide window,
    /// the end of the segment.
    #[test]
    fn the_borders() {
        let max = 200_000u32;
        let edges = [0u32, 63, 64, 127, 128, 511, 512, 4_095, 4_096, 4_097, 65_535, 65_536, 65_537, 131_071, 131_072, 199_999];
        let mut rng = Rng(5);
        let mut all = vec![Row { at: Some(0), kind: Some("llm"), ..Default::default() }; max as usize];
        for (i, row) in all.iter_mut().enumerate() {
            row.at = Some(i as i64);
        }
        for (i, e) in edges.into_iter().enumerate() {
            let row = &mut all[e as usize];
            row.lists[i % 4].insert("edge".into());
            row.lists[(i + 2) % 4].insert("both".into());
            row.lists[i % 4].insert("both".into());
            row.user = Some("u1");
        }
        for i in 0..128 {
            all[70_000 + i].lists[1].insert("block".into()); // a list of one whole block
            all[90_000 + i].lists[3].insert("block".into());
        }
        (0..max).step_by(2).for_each(|i| {
            all[i as usize].lists[0].insert("even".into());
        });
        let w = World::new(vec![all]);
        let words: [&[&str]; 8] = [&["edge"], &["both"], &["edge", "both"], &["even", "edge"], &["even"], &["block"], &["block", "even"], &["even", "both", "edge"]];
        let mut found = 0;
        for words in words {
            for user in [None, Some("u1")] {
                for range in [(None, None), (Some(64), Some(65_536)), (Some(65_536), None), (None, Some(199_999)), (Some(199_999), Some(200_000)), (Some(70_000), Some(70_128))] {
                    let q = w.ask(words, user, None, range);
                    (0..10).for_each(|_| found += check(&w, &q, &mut rng));
                    // Each border asked for by a jump.
                    let weight = q.weight(EnableScoring::disabled_from_searcher(&w.searcher)).unwrap();
                    let docs = w.meant(0, &q);
                    for target in edges.iter().flat_map(|e| [e.saturating_sub(1), *e, e + 1]).filter(|t| *t < max) {
                        let want = docs.iter().copied().find(|d| *d >= target).unwrap_or(TERMINATED);
                        let mut s = weight.scorer(w.searcher.segment_reader(0), 1.0).unwrap();
                        if s.doc() <= target {
                            assert_eq!(s.seek(target), want, "{q:?} seek {target}");
                        }
                        let mut s = weight.scorer(w.searcher.segment_reader(0), 1.0).unwrap();
                        if s.doc() < target {
                            assert_eq!(s.seek_danger(target) == SeekDangerResult::Found, want == target, "{q:?} {target}");
                        }
                    }
                }
            }
        }
        assert!(found > 10_000, "{found}");
    }

    /// With no room for its windows the query of before answers, and the counts say so. The bytes come back after each
    /// search, also after a scorer that is dropped in the middle of its documents.
    #[test]
    fn no_room_and_the_bytes_come_back() {
        let mut rng = Rng(3);
        let w = World::new(vec![rows(20_000, &mut rng, true, 1), rows(5_000, &mut rng, true, 2)]);
        let used = |w: &World| w.state.reader.used.load(Relaxed);
        let ask = |w: &World| w.ask(&["many", "some"], None, Some("llm"), (None, None));
        check(&w, &ask(&w), &mut rng);
        let kept = used(&w);
        let weight = ask(&w).weight(EnableScoring::disabled_from_searcher(&w.searcher)).unwrap();
        let mut s = weight.scorer(w.searcher.segment_reader(0), 1.0).unwrap();
        s.advance();
        let least = std::mem::size_of::<Sheets>() + 5 * crate::fast::CURSOR_BYTES;
        assert!(used(&w) >= kept + least, "a pass holds its room: {} of {least}", used(&w) - kept);
        drop(s);
        assert_eq!(used(&w), kept);
        // A key alone is one list, and holds the room of its cursor and its bytes.
        let one = w.ask(&[], Some("u1"), None, (None, None));
        let s = one.weight(EnableScoring::disabled_from_searcher(&w.searcher)).unwrap().scorer(w.searcher.segment_reader(0), 1.0).unwrap();
        let list = w.searcher.segment_reader(0).inverted_index(w.fs.user_id).unwrap().get_term_info(&one.keys[0]).unwrap().unwrap();
        assert!(list.postings_range.len() > 50 && s.doc() != TERMINATED);
        assert_eq!(used(&w), kept + room_of(&list));
        drop(s);
        assert_eq!((used(&w), counts(&w)[NO_ROOM]), (kept, 0));
        // The room of one call, and the room of the store.
        for (room, q) in [(1_000, ask(&w)), (1_000, w.ask(&["inonly"], Some("u1"), None, (None, None))), (1, w.ask(&["some"], None, None, (None, None)))] {
            w.state.reader.search_budget.store(room, Relaxed);
            let before = counts(&w);
            check(&w, &q, &mut rng);
            let now = counts(&w);
            assert!(now[NO_ROOM] > before[NO_ROOM] && now[PASS] == before[PASS] && now[LENGTHS] == before[LENGTHS], "{room}: {now:?}");
        }
        let refused = counts(&w)[NO_ROOM];
        w.state.reader.search_budget.store(0, Relaxed);
        w.state.reader.budget.store(1_000, Relaxed);
        check(&w, &ask(&w), &mut rng);
        assert!(counts(&w)[NO_ROOM] > refused);
        w.state.reader.budget.store(0, Relaxed);
        w.state.reader.forget();
        assert_eq!(used(&w), 0);
        let before = counts(&w);
        check(&w, &ask(&w), &mut rng);
        assert_eq!(counts(&w)[NO_ROOM], before[NO_ROOM], "room again");
    }

    /// The idle desks: not more than their number, none with a list open or room for more cursors than it may keep,
    /// also after a search of many words.
    #[test]
    fn idle_desks_hold_no_list() {
        let mut rng = Rng(9);
        let mut all = rows(6_000, &mut rng, true, 0);
        let more: Vec<String> = (0..60).map(|i| format!("word{i}")).collect();
        all[17].lists[0].extend(more.clone());
        all[17].kind = Some("llm");
        let w = World::new(vec![all]);
        for words in [vec!["full", "many", "some", "few", "inonly", "ponly"], more.iter().map(String::as_str).collect()] {
            let q = w.ask(&words, None, Some("llm"), (None, None));
            let weight = q.weight(EnableScoring::disabled_from_searcher(&w.searcher)).unwrap();
            let held: Vec<_> = (0..DESKS + 9).map(|_| weight.scorer(w.searcher.segment_reader(0), 1.0).unwrap()).collect();
            assert!(counts(&w)[OPENED] >= (held.len() * words.len()) as u64);
            drop(held);
        }
        let idle = IDLE.lock().unwrap();
        assert!(!idle.is_empty() && idle.len() <= DESKS, "{}", idle.len());
        for s in idle.iter() {
            assert!(s.open == 0 && s.sides.is_empty() && s.lists.capacity() <= LISTS && s.sides.capacity() <= LISTS, "{} {}", s.lists.capacity(), s.sides.capacity());
            assert!(s.lists.iter().all(|c| c.list.doc_freq() == 0 && c.list.docs().is_empty()));
        }
    }

    /// A word that is there twice is one side, and to find that out is no work of each word with each other one: eight
    /// times the words are about eight times the work (it was sixty times and more).
    #[test]
    fn thousands_of_words() {
        let all: Vec<String> = (0..40_000).map(|i| format!("w{i:05}")).collect();
        let mut row = Row { kind: Some("llm"), ..Default::default() };
        row.lists[0].extend(all.clone());
        let w = World::new(vec![vec![row]]);
        let seg = w.searcher.segment_reader(0);
        let ask = |n: usize| {
            let words: Vec<&str> = all[..n].iter().map(String::as_str).collect();
            (0..5)
                .map(|_| {
                    let at = std::time::Instant::now();
                    // The one document has every word: no side is kept, so it is the look alone.
                    assert_eq!(w.ask(&words, None, None, (None, None)).look(seg).unwrap().unwrap().sides.unwrap().len(), 0);
                    at.elapsed()
                })
                .min()
                .unwrap()
        };
        let (few, many) = (ask(5_000), ask(40_000));
        assert!(many < few * 25, "5,000 words {few:?}, 40,000 words {many:?}");
        let twice = w.ask(&["some", "few", "some", "some", "few"], None, None, (None, None));
        assert_eq!((twice.words.len(), twice.once), (5, vec![1, 0]));
    }
}
