// The text search of the design (docs/DESIGN-PIECES.md, section 3) as a Tantivy query that gives span documents:
// `PieceJoin`. It can stand next to any other query (a filter, a count, a list by time), as `Store::build` would
// use it. Step 1 finds the pieces, step 2 the spans that use them.
//
// Each way of each step has a switch (`Mode`), so that the counted work of one change can stand next to the work
// of step 1 of ANU-72 (`results/pieces-real-*.json`), on the same needles:
//   step 1 of a search (the pieces)
//     border by pairs   one pair of phrase queries for each place a border can have in the phrase (ANU-72 step 1)
//     border by anchor  the rarest word of the phrase is read once, with its positions. Its place in a piece and
//                       the length of the piece say which border the piece can be at; only those are asked
//   step 2 of a search (the spans)
//     trace             the list of each trace that has a piece (its spans with a recipe), each recipe tested
//     piece             the list "piece -> spans" (`r_piece`) of each piece: no recipe is read for a word
//     scan              every span of the segment, its recipe tested (for a word in very many pieces)
//     auto              piece, or scan when the pieces are many
//   step 1c (an index with the words fields `w_in` and `w_out`: the words of a span's texts that are kept as
//   pieces, with span ids only)
//     words             a part of one word (a word, or letters inside a word) asks the span lists of the inline
//                       text and of the words field. It never comes here: no step 1, no step 2
//     prefilter         a phrase first asks the words fields for the spans that have every word of the phrase in
//                       one text. A segment with no such span runs no step; a few such spans are tested one by
//                       one and the lists "piece -> spans" are not read
//   step 1d (an index built with `stay`: a span keeps its new pieces, there are no piece documents)
//     stay              a part of one word asks the span lists of the span's own text and of the words fields, as
//                       `words`. A phrase is a plain phrase query on the span's own text, and next to it this
//                       query: step 1 reads the places of the phrase in the owners' text and maps them to piece
//                       numbers (stay.rs), step 2 is the step 2 by piece of step 1b. A segment where no span has a
//                       pointer runs no step
//
// The work is counted in this file while the query runs (`Work`), and by a walk of the same lists for the parts
// that Tantivy's own queries do (`count_phrase`), with the rule of step 1:
//   - one word: every entry of its list;
//   - several words (a phrase): the shortest list is read whole; for each of its entries, one look-up in each
//     other list (shortest first) until one does not have the document; for a document that has all the words, the
//     positions of every word in it;
//   - a phrase inside a set of traces: the lists of the trace terms are read whole, then as above for each of
//     their documents;
//   - letters inside a word: every word of the word list of each segment, then the lists of the words that match.
// A look-up of a word in a word list is counted apart (`lookups`): it is not a step, and it is not free.
//
// The bench has no deleted documents. A store would skip deleted pieces in step 1.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use tantivy::columnar::Column;
use tantivy::postings::{Postings, SegmentPostings};
use tantivy::query::{AllScorer, BitSetDocSet, BooleanQuery, ConstScorer, EmptyScorer, EnableScoring, Explanation, Occur, PhraseQuery, Query, RegexQuery, Scorer, TermQuery, TermSetQuery, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{BitSet, DocAddress, DocId, DocSet, Score, Searcher, SegmentOrdinal, SegmentReader, Term, TERMINATED};

use super::index::F;
use super::stay;
use super::{plant, run_of, Needle, Part, END, MIN_WORDS, START};

const HOUR_MS: i64 = 3_600_000;

/// A piece that step 1 found: its trace in the high half, its number (`p_num`, one counter for the whole index)
/// in the low half. The trace is 0 when it was not read: only step 2 by trace needs it.
pub(super) fn hit(trace: u64, num: u64) -> u64 {
    assert!(trace < 1 << 32 && num < 1 << 32, "a piece number or a trace number over 32 bits");
    trace << 32 | num
}

fn trace_of(hit: u64) -> u64 {
    hit >> 32
}

fn num_of(hit: u64) -> u32 {
    hit as u32
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Work {
    /// Tantivy queries run.
    pub queries: u64,
    /// Look-ups of a word in the word list of a segment (not a step).
    pub lookups: u64,
    /// Entries of span lists read (a list of a word of the text; with pieces: the list of pieces).
    pub entries: u64,
    pub positions: u64,
    /// Words of word lists walked (letters inside a word).
    pub words_walked: u64,
    /// With pieces only. Step 1: pieces found, and the column values read for each.
    pub pieces_found: u64,
    pub piece_columns: u64,
    /// Step 2 by trace: traces that have a piece that matches, entries of their trace lists.
    pub traces: u64,
    pub trace_entries: u64,
    /// Step 2 by piece: the piece terms asked (each is a look-up in each segment that can hold its trace), and the
    /// entries of their lists.
    pub piece_terms: u64,
    pub piece_term_entries: u64,
    /// Step 2 by scan: entries of the list of all spans.
    pub scan_entries: u64,
    /// Spans whose recipes were read, and recipe values (runs) read.
    pub spans_tested: u64,
    pub recipe_values: u64,
    /// Not steps. What the recipe tests would read if a span also kept its pieces as sorted runs (a binary search).
    pub sorted_sim: u64,
    /// Entries of piece lists that a count would not read: the piece is the only one of its trace that matches,
    /// so the length of its list is the count.
    pub count_skips: u64,
    /// Segments where step 1 and step 2 ran.
    pub step1_segments: u64,
    pub step2_segments: u64,
    /// The first filter of a phrase: the spans it left, the segments where it left none (no step runs there), and
    /// the segments where step 2 tested its spans one by one. Its list entries are in `entries`.
    pub filter_spans: u64,
    pub filter_empty_segments: u64,
    pub filter_step2_segments: u64,
    /// Not work: nanoseconds by part of the pointer search, taken only with `Mode::clock` (`CLOCKS` has the names).
    pub ns: [u64; 6],
}

/// The parts of the pointer search that `Mode::clock` times.
pub const CLOCKS: [&str; 6] = ["order", "step1_one", "step1_borders", "found_sets", "step2", "candidates"];

/// Adds the time since `t` to clock `k`, and gives the time now.
pub(super) fn tick(w: &mut Work, k: usize, t: std::time::Instant) -> std::time::Instant {
    let now = std::time::Instant::now();
    w.ns[k] += (now - t).as_nanos() as u64;
    now
}

impl Work {
    pub fn steps(&self) -> u64 {
        self.entries + self.positions + self.words_walked + self.piece_columns + self.trace_entries + self.piece_term_entries + self.scan_entries + self.recipe_values
    }
    /// The steps of step 2 alone (what a trace query of one word does not need).
    pub fn step2(&self) -> u64 {
        self.trace_entries + self.piece_term_entries + self.scan_entries + self.recipe_values
    }
    pub fn add(&mut self, o: &Work) {
        for (a, b) in self.all().into_iter().zip(o.clone().all()) {
            *a += *b;
        }
        (0..self.ns.len()).for_each(|k| self.ns[k] += o.ns[k]);
    }
    pub(super) fn all(&mut self) -> [&mut u64; 21] {
        [
            &mut self.queries, &mut self.lookups, &mut self.entries, &mut self.positions, &mut self.words_walked, &mut self.pieces_found, &mut self.piece_columns, &mut self.traces,
            &mut self.trace_entries, &mut self.piece_terms, &mut self.piece_term_entries, &mut self.scan_entries, &mut self.spans_tested, &mut self.recipe_values,
            &mut self.sorted_sim, &mut self.count_skips, &mut self.step1_segments, &mut self.step2_segments,
            &mut self.filter_spans, &mut self.filter_empty_segments, &mut self.filter_step2_segments,
        ]
    }
    pub fn json(&self, pieces: bool) -> Value {
        let mut v = json!({"steps": self.steps(), "tantivy_queries": self.queries, "word_list_lookups": self.lookups, "list_entries": self.entries, "positions": self.positions, "words_of_word_lists_walked": self.words_walked});
        if pieces {
            for (k, n) in [
                ("pieces_found", self.pieces_found), ("piece_column_values", self.piece_columns), ("traces", self.traces), ("trace_list_entries", self.trace_entries),
                ("piece_terms_asked", self.piece_terms), ("piece_list_entries", self.piece_term_entries), ("scan_list_entries", self.scan_entries),
                ("spans_tested", self.spans_tested), ("recipe_values", self.recipe_values), ("recipe_values_if_sorted_runs", self.sorted_sim), ("piece_list_entries_a_count_can_skip", self.count_skips),
                ("step2_steps", self.step2()), ("step1_segments", self.step1_segments),
                ("first_filter_spans", self.filter_spans), ("first_filter_segments_with_no_span", self.filter_empty_segments), ("first_filter_segments_where_step_2_tested_its_spans", self.filter_step2_segments),
            ] {
                v[k] = json!(n);
            }
        }
        v
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Join {
    Trace,
    Piece,
    Scan,
    Auto,
}

#[derive(Clone, Copy, Debug)]
pub struct Mode {
    pub join: Join,
    /// As the index of step 1: the trace term of pieces and of spans is one list (both are read in step 2 and in a
    /// phrase inside a set of traces).
    pub one_trace_list: bool,
    /// Step 1 reads two column values for each piece: its number and its trace. Else only the number. Step 2 by
    /// trace needs the trace.
    pub two_columns: bool,
    /// The border of a phrase from its rarest word. Else by pairs of queries.
    pub anchor: bool,
    /// A recipe test stops at the first value that decides it.
    pub lazy: bool,
    /// Step 1 reads only the segments that overlap in time with the segment that step 2 is asked for.
    pub window: bool,
    /// `Join::Auto` scans when the entries that step 2 by piece would read (the pieces found, times the spans that
    /// name a piece on average) are more than `scan_over` times the spans of the segments. A scan reads about 3
    /// values for each span: one list entry and its first recipe values.
    pub scan_over: u64,
    /// W (step 1c): a part of one word asks the words fields of the spans, and not `PieceJoin`.
    pub words: bool,
    /// Step 1c: a phrase first asks the words fields for the spans that have all its words in one text.
    pub prefilter: bool,
    /// Step 1d: the index has no piece documents; step 1 reads the text of the owners (stay.rs).
    pub stay: bool,
    /// Step 1e: a phrase is one query that reads each segment once (one.rs). Needs `stay`.
    pub e: bool,
    /// Step 1f: one word is `Word` (its count needs no walk of a list when the lengths of its lists say it), and
    /// letters inside a word are `Inside` (one walk of the word list of a text field serves its words field too).
    pub f: bool,
    /// The stats take the time of each part (`Work::ns`), and the second walks that count Tantivy's work are off.
    pub clock: bool,
}

impl Mode {
    /// ANU-72 step 1, as it was counted.
    pub const STEP1: Mode = Mode { join: Join::Trace, one_trace_list: true, two_columns: true, anchor: false, lazy: false, window: false, scan_over: 3, words: false, prefilter: false, stay: false, e: false, f: false, clock: false };
    /// What step 1b proposed.
    pub const NEW: Mode = Mode { join: Join::Auto, one_trace_list: false, two_columns: false, anchor: true, lazy: true, window: true, scan_over: 3, words: false, prefilter: false, stay: false, e: false, f: false, clock: false };
    /// Step 1d, on an index built with `stay`.
    /// Step 2 is always by piece: only a phrase comes here, and it reads the lists of the pieces that a span
    /// points to. (The scan of step 1b was for a word that is in very many pieces.)
    pub const STAY: Mode = Mode { join: Join::Piece, words: true, stay: true, ..Mode::NEW };
    /// Step 1e, on an index built with `stay`: the word search of step 1d, and the phrase search of one.rs.
    pub const E: Mode = Mode { e: true, ..Mode::STAY };
    /// Step 1f: the phrase search of step 1e (on an index with `first-seams`: the search of the slots), and the
    /// two queries of `Mode::f`.
    pub const F: Mode = Mode { f: true, ..Mode::E };
}

/// What step 1 found for one part of a needle: in one trace (step 2 by trace), or in all (the other ways).
#[derive(Default)]
struct TraceHits {
    /// Pieces that have the whole part inside (sorted).
    inside: Vec<u32>,
    /// (piece, k): the piece ends with the words before offset k (sorted).
    left: Vec<(u32, u32)>,
    /// (k, piece): the piece starts with the words from offset k on.
    right: HashSet<(u32, u32)>,
    /// (s, piece) -> its positions: the whole piece is the words from offset s on.
    middle: HashMap<(u32, u32), u32>,
}

impl TraceHits {
    fn has_inside(&self, first: u32, count: u32) -> bool {
        self.inside.get(self.inside.partition_point(|o| *o < first)).is_some_and(|o| *o < first + count)
    }
}

/// What step 1 found, as `hit` values.
#[derive(Default)]
pub(super) struct Hits {
    pub inside: Vec<u64>,
    pub left: Vec<(u32, u64)>,
    pub right: Vec<(u32, u64)>,
    pub middle: Vec<(u32, u64, u32)>,
    /// (k, trace): a piece of this trace starts at offset k of the phrase, so a piece that ends there is asked
    /// for; and the same for a piece that ends at offset k.
    pub need_before: Vec<(u32, u64)>,
    pub need_after: Vec<(u32, u64)>,
}

impl Hits {
    fn add(&mut self, o: &Hits) {
        self.inside.extend(&o.inside);
        self.left.extend(&o.left);
        self.right.extend(&o.right);
        self.middle.extend(&o.middle);
        self.need_before.extend(&o.need_before);
        self.need_after.extend(&o.need_after);
    }
}

type Terms = Vec<(usize, Term)>;

/// Words at their offsets, next to each other: a term query for one, a phrase query for more.
fn phrase(terms: &Terms) -> Box<dyn Query> {
    match &terms[..] {
        [(_, t)] => Box::new(TermQuery::new(t.clone(), IndexRecordOption::Basic)),
        _ => Box::new(PhraseQuery::new_with_offset(terms.clone())),
    }
}

/// The query of today for one part of a needle on one text field.
pub fn text_query(field: Field, part: &Part) -> Box<dyn Query> {
    if part.contains {
        Box::new(RegexQuery::from_pattern(&format!(".*{}.*", part.words[0].1), field).unwrap())
    } else {
        phrase(&part.words.iter().map(|(o, x)| (*o as usize, Term::from_field_text(field, x))).collect())
    }
}

fn any_of(mut qs: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    if qs.len() == 1 {
        qs.pop().unwrap()
    } else {
        Box::new(BooleanQuery::union(qs))
    }
}

fn all_of(mut qs: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    if qs.len() == 1 {
        qs.pop().unwrap()
    } else {
        Box::new(BooleanQuery::intersection(qs))
    }
}

/// A needle on the control index: each part in the input or in the output (`Store::build`, D39).
pub fn today_query(f: &F, needle: &Needle) -> Box<dyn Query> {
    all_of(needle.parts.iter().map(|p| any_of(vec![text_query(f.input, p), text_query(f.output, p)])).collect())
}

/// What a store would keep for each segment of a reader, made once and not for each query.
pub struct Ctx {
    pub f: F,
    /// The time range of each segment (from the header of its time column).
    times: Vec<(i64, i64)>,
    /// The first and the last piece number that the spans of each segment name (the ends of its word list of
    /// piece terms). None: no span of the segment has a recipe.
    pub(super) piece_terms: Vec<Option<(u64, u64)>>,
    /// Of each segment: its spans, its piece terms, and the entries of the lists of its piece terms.
    counts: Vec<[u64; 3]>,
    /// Step 1d: the pieces that a span names as a pointer.
    pub pointed: stay::Pointed,
    /// Step 1e: the numbers of the pieces that the spans of each segment bring: (the first, the last + 1).
    /// None: no span of the segment brings a piece. And for a planted bug: (the smallest, the largest) number of
    /// a FIRST piece of a span.
    pub own: Vec<Option<(u32, u32)>>,
    pub own_first_last: Vec<(u32, u32)>,
    /// Step 1e: in the segment, the piece numbers grow with the document number (so the span that brings a piece
    /// is found by a binary search in the column `p_first`). Where they do not: the sorted list (first piece,
    /// document) of the segment, which a reader would have to keep.
    pub in_order: Vec<bool>,
    pub owner_list: Vec<Option<Vec<(u32, DocId)>>>,
    /// Step 1e: the segment has a word in `w_in` / in `w_out` (a span of it has a pointer in that text field).
    pub has_words: Vec<[bool; 2]>,
    /// Step 1e: the segment has a stitch in `x_in` / in `x_out`.
    pub has_stitches: Vec<[bool; 2]>,
    /// Step 1e, for each segment: the pieces that its spans point to (one bit for each piece number from the first
    /// to the last of its `r_piece` word list; `piece_terms` has the two ends), and the spans that bring a piece
    /// that a span of any segment points to (one bit for each span).
    pub(super) points_to: Vec<stay::Bits>,
    pub(super) pointed_owner: Vec<stay::Bits>,
    /// Step 1e: the open columns of each segment (the tables of the pieces, the recipes, `p_first`). Opened once
    /// for a reader, as the store keeps the columns of a segment open. (Step 1d opened them in each query.)
    pub(super) cols: Vec<Arc<stay::Cols>>,
    /// Step 1f, for `Inside`, for each segment and text field: the words of the words field (`w_in`, `w_out`)
    /// that the word list of the text field itself (`input`, `output`) does not have. Such a word is in the
    /// segment only in pointer pieces whose owners are in other segments. Made at open: one look-up for each word
    /// of the words field.
    pub w_only: Arc<Vec<[Vec<Box<[u8]>>; 2]>>,
}

impl Ctx {
    pub fn new(s: &Searcher, f: &F) -> Arc<Ctx> {
        let times = s.segment_readers().iter().map(|r| r.fast_fields().i64("started_at").map(|c| (c.min_value(), c.max_value())).unwrap()).collect();
        let piece_terms: Vec<Option<(u64, u64)>> = s
            .segment_readers()
            .iter()
            .map(|r| {
                let inv = r.inverted_index(f.r_piece).unwrap();
                let terms = inv.terms();
                let at = |ord: u64| -> u64 {
                    let mut b = Vec::new();
                    terms.ord_to_term(ord, &mut b).unwrap();
                    u64::from_be_bytes(b[..8].try_into().expect("a number term has 8 bytes"))
                };
                (terms.num_terms() > 0).then(|| (at(0), at(terms.num_terms() as u64 - 1)))
            })
            .collect();
        let counts = s
            .segment_readers()
            .iter()
            .map(|r| {
                let inv = r.inverted_index(f.r_piece).unwrap();
                let spans = r.inverted_index(f.doc_type).unwrap().doc_freq(&Term::from_field_u64(f.doc_type, 0)).unwrap() as u64;
                [spans, inv.terms().num_terms() as u64, inv.total_num_tokens().unwrap()]
            })
            .collect();
        let pointed = if f.stay { stay::Pointed::new(s, f) } else { stay::Pointed::default() };
        let (mut own, mut own_first_last, mut in_order, mut owner_list, mut has_words, mut has_stitches) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for r in s.segment_readers().iter().filter(|_| f.stay) {
            let ff = r.fast_fields();
            let (p_first, o) = (ff.u64("p_first").unwrap(), [ff.u64("o_in").unwrap(), ff.u64("o_out").unwrap()]);
            let (mut lo, mut hi, mut last, mut sorted) = (u32::MAX, 0, 0, true);
            let mut list = Vec::new();
            for doc in 0..r.max_doc() {
                if let Some(first) = p_first.first(doc) {
                    let n: u32 = o.iter().map(|c| c.index.value_row_ids(doc).len() as u32).sum();
                    sorted &= lo == u32::MAX || first as u32 > last;
                    (lo, hi, last) = (lo.min(first as u32), hi.max(first as u32 + n), last.max(first as u32));
                    list.push((first as u32, doc));
                }
            }
            own.push((lo < hi).then_some((lo, hi)));
            own_first_last.push((lo, last));
            in_order.push(sorted);
            owner_list.push((!sorted || plant("1e-variant-owner-lists")).then(|| {
                list.sort_unstable();
                list
            }));
            has_words.push([f.w_in, f.w_out].map(|w| r.inverted_index(w.expect("an index of step 1d has the words fields")).unwrap().terms().num_terms() > 0));
            has_stitches.push([f.x_in, f.x_out].map(|x| x.is_some_and(|x| r.inverted_index(x).unwrap().terms().num_terms() > 0)));
        }
        let cols: Vec<Arc<stay::Cols>> = s.segment_readers().iter().filter(|_| f.stay).map(|r| Arc::new(stay::Cols::open(r))).collect();
        let (mut points_to, mut pointed_owner) = (Vec::new(), Vec::new());
        for (o, r) in s.segment_readers().iter().enumerate().filter(|_| f.stay) {
            let mut bits = stay::Bits::default();
            if let Some((lo, _)) = piece_terms[o] {
                let inv = r.inverted_index(f.r_piece).unwrap();
                let mut st = inv.terms().stream().unwrap();
                while st.advance() {
                    bits.set((u64::from_be_bytes(st.key()[..8].try_into().expect("a number term has 8 bytes")) - lo) as usize);
                }
            }
            points_to.push(bits);
            let mut owners = stay::Bits::default();
            for doc in 0..r.max_doc() {
                if let Some(first) = cols[o].p_first.first(doc) {
                    let n: u32 = cols[o].o.iter().map(|c| c.index.value_row_ids(doc).len() as u32).sum();
                    if (first as u32..first as u32 + if plant("1e-owner-bit-by-the-first-piece") { 1 } else { n }).any(|p| pointed.has(p)) {
                        owners.set(doc as usize);
                    }
                }
            }
            pointed_owner.push(owners);
        }
        let mut w_only = Vec::new();
        for r in s.segment_readers().iter().filter(|_| f.stay) {
            let pairs = [(f.input, f.w_in.unwrap()), (f.output, f.w_out.unwrap())];
            w_only.push(pairs.map(|(own, w)| {
                let (own, w) = (r.inverted_index(own).unwrap(), r.inverted_index(w).unwrap());
                let mut st = w.terms().stream().unwrap();
                let mut only = Vec::new();
                while st.advance() {
                    if own.terms().get(st.key()).unwrap().is_none() {
                        only.push(st.key().into());
                    }
                }
                only
            }));
        }
        Arc::new(Ctx { f: *f, times, piece_terms, counts, pointed, own, own_first_last, in_order, owner_list, has_words, has_stitches, points_to, pointed_owner, cols, w_only: Arc::new(w_only) })
    }
}

/// The words fields that a part of one word asks, with W. Empty: the part goes through `PieceJoin`.
pub fn word_fields(f: &F, part: &Part, mode: Mode) -> Vec<Field> {
    if !mode.words || part.words.len() != 1 {
        return Vec::new();
    }
    let fields = [f.w_in.expect("an index built with `words`"), f.w_out.unwrap()];
    fields[..if plant("words-input-only") { 1 } else { 2 }].to_vec()
}

/// A needle on the pieces index: each part in an inline text of the span, or in a text kept as pieces.
/// With W, a part of one word is the same query as today on four span lists and not two.
pub fn pieces_query(ctx: &Arc<Ctx>, needle: &Needle, mode: Mode, stats: Option<&Arc<Mutex<Work>>>) -> Box<dyn Query> {
    let f = &ctx.f;
    all_of(
        needle
            .parts
            .iter()
            .map(|p| {
                if mode.e && p.words.len() > 1 && !p.contains {
                    return phrase_1e(ctx, p, mode, stats, false);
                }
                if mode.f && p.words.len() == 1 {
                    let fields = [(f.input, f.w_in.expect("an index of step 1d has the words fields")), (f.output, f.w_out.unwrap())];
                    return if p.contains { Box::new(Inside::new(&p.words[0].1, fields, ctx.w_only.clone())) as Box<dyn Query> } else { Box::new(Word { word: p.words[0].1.clone(), fields }) };
                }
                let words = word_fields(f, p, mode);
                let mut qs: Vec<Box<dyn Query>> = if !words.is_empty() && plant("words-not-inline") { Vec::new() } else { vec![text_query(f.input, p), text_query(f.output, p)] };
                if words.is_empty() && !(mode.stay && plant("stay-no-part-2")) {
                    qs.push(Box::new(PieceJoin { part: p.clone(), ctx: ctx.clone(), mode, stats: stats.cloned() }));
                }
                qs.extend(words.into_iter().map(|w| text_query(w, p)));
                any_of(qs)
            })
            .collect(),
    )
}

// ---------- step 1f: one word, and letters inside a word ----------

/// One word on an index of step 1d: the spans of its four lists (`input`, `w_in`, `output`, `w_out`).
///
/// Why: the COUNT of a word that is in the input of every span took 0.002 ms today and 0.76 ms with pieces
/// (F57). Tantivy 0.27 answers today's count with no walk: `TermWeight::specialized_scorer` gives "all documents"
/// for a list that is as long as its segment, and a union with "all documents" is "all documents"
/// (`boolean_weight.rs`, `effective_should_scorer_for_union`). With pieces the word is in the own text of some
/// spans and in the words field of the others: two lists, none as long as the segment, and the union walks all.
///
/// The list of a word in a text field and its list in the words field of that field never share a span, and
/// together they are today's list of the word (stay.rs). So the sum of the two lengths is the length of today's
/// list: when it is the number of spans of the segment, the answer is "all documents", as today. And when the
/// word is in one text field only, the sum is the count (today walks that one list).
#[derive(Clone, Debug)]
pub struct Word {
    pub word: String,
    /// (the text field, its words field)
    pub fields: [(Field, Field); 2],
}

struct WordWeight {
    q: Word,
    /// The union of the four lists, as step 1d asks it.
    union: Box<dyn Weight>,
}

impl Query for Word {
    fn weight(&self, es: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let lists = self.fields.iter().flat_map(|(a, b)| [*a, *b]).map(|field| Box::new(TermQuery::new(Term::from_field_text(field, &self.word), IndexRecordOption::Basic)) as Box<dyn Query>).collect();
        Ok(Box::new(WordWeight { q: self.clone(), union: BooleanQuery::union(lists).weight(es)? }))
    }
}

impl WordWeight {
    /// For each text field: the spans of the segment that have the word in that text (its own text or a pointer
    /// piece).
    fn lengths(&self, reader: &SegmentReader) -> tantivy::Result<[u32; 2]> {
        let mut out = [0; 2];
        for (k, (own, w)) in self.q.fields.iter().enumerate() {
            for field in [*own, *w].into_iter().take(if plant("1f-word-length-of-the-own-list") { 1 } else { 2 }) {
                out[k] += reader.inverted_index(field)?.doc_freq(&Term::from_field_text(field, &self.q.word))?;
            }
        }
        Ok(out)
    }
}

impl Weight for WordWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        if self.lengths(reader)?.contains(&reader.max_doc()) && !plant("1f-word-always-the-union") {
            return Ok(Box::new(AllScorer::new(reader.max_doc())));
        }
        self.union.scorer(reader, boost)
    }

    fn count(&self, reader: &SegmentReader) -> tantivy::Result<u32> {
        if reader.alive_bitset().is_none() && !plant("1f-word-always-the-union") {
            let n = self.lengths(reader)?;
            if n.contains(&reader.max_doc()) {
                return Ok(reader.max_doc());
            }
            if n[0] == 0 || n[1] == 0 || plant("1f-word-count-is-the-sum-of-its-lists") {
                return Ok(n[0] + n[1]);
            }
        }
        self.union.count(reader)
    }

    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("the word is in the span's own text or in a pointer piece", 1.0))
    }
}

/// Letters inside a word (`contains` with one piece of letters) on an index of step 1d.
///
/// Step 1d asked four regex queries: each walks the whole word list of its field (`input`, `output`, `w_in`,
/// `w_out`), where today walks two. Here, for each text field: ONE walk of the word list of the text field, with
/// the automaton of Tantivy's regex query (the same pattern as today's query, `text_query`); a word with the
/// letters gives its list there, and one look-up of that word in the word list of the words field gives its list
/// there. A word that only the words field has (`Ctx::w_only`: made at open) is tested from that list.
/// (Tantivy's own walk asks for no keys (`AutomatonWeight`: `without_keys`); this one needs the word for the
/// look-up.)
#[derive(Clone)]
pub struct Inside {
    pub letters: String,
    /// `.*<letters>.*`
    pub regex: Arc<tantivy_fst::Regex>,
    pub fields: [(Field, Field); 2],
    /// `Ctx::w_only`. (For an index with no words fields, the control: an empty list for each segment.)
    pub w_only: Arc<Vec<[Vec<Box<[u8]>>; 2]>>,
}

impl Inside {
    pub fn new(letters: &str, fields: [(Field, Field); 2], w_only: Arc<Vec<[Vec<Box<[u8]>>; 2]>>) -> Inside {
        Inside { letters: letters.to_string(), regex: Arc::new(tantivy_fst::Regex::new(&format!(".*{letters}.*")).expect("a pattern of letters")), fields, w_only }
    }
}

impl fmt::Debug for Inside {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        write!(out, "Inside1f({:?})", self.letters)
    }
}

struct InsideWeight {
    q: Inside,
    s: Searcher,
}

impl Query for Inside {
    fn weight(&self, es: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(InsideWeight { q: self.clone(), s: es.searcher().expect("a search gives its searcher").clone() }))
    }
}

impl Weight for InsideWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let ord = self.s.segment_readers().iter().position(|r| r.segment_id() == reader.segment_id()).expect("a segment of the searcher");
        let letters = self.q.letters.as_bytes();
        let has = |word: &[u8]| word.windows(letters.len()).any(|x| x == letters);
        let mut docs = BitSet::with_max_value(reader.max_doc());
        let mut add = |inv: &tantivy::InvertedIndexReader, info: &tantivy::postings::TermInfo| -> tantivy::Result<()> {
            let mut list = inv.read_block_postings_from_terminfo(info, IndexRecordOption::Basic)?;
            while !list.docs().is_empty() {
                list.docs().iter().for_each(|d| {
                    docs.insert(*d);
                });
                list.advance();
            }
            Ok(())
        };
        for (fi, (own, w)) in self.q.fields.iter().enumerate() {
            let (inv, winv) = (reader.inverted_index(*own)?, reader.inverted_index(*w)?);
            let mut st = inv.terms().search(&*self.q.regex).into_stream()?;
            while st.advance() {
                add(&inv, st.value())?;
                if let Some(info) = winv.terms().get(st.key())?.filter(|_| !plant("1f-inside-no-words-field")) {
                    add(&winv, &info)?;
                }
            }
            for word in self.q.w_only[ord][fi].iter().filter(|x| has(x) && !plant("1f-inside-words-of-the-text-field-only")) {
                if let Some(info) = winv.terms().get(word)? {
                    add(&winv, &info)?;
                }
            }
        }
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }

    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("a word of the span's own text or of a pointer piece has the letters", 1.0))
    }
}

/// The counted work of `Inside` on the words field of text field `fi`: one look-up for each word of the text
/// field that has the letters, the entries of the lists found, and the words of `Ctx::w_only` (each is tested).
pub fn count_inside(s: &Searcher, ctx: &Ctx, segs: &[SegmentOrdinal], fi: usize, part: &Part, w: &mut Work) {
    let letters = part.words[0].1.as_bytes();
    let has = |word: &[u8]| word.windows(letters.len()).any(|x| x == letters);
    let (own, wf) = [(ctx.f.input, ctx.f.w_in.unwrap()), (ctx.f.output, ctx.f.w_out.unwrap())][fi];
    for &ord in segs {
        let (inv, winv) = (s.segment_reader(ord).inverted_index(own).unwrap(), s.segment_reader(ord).inverted_index(wf).unwrap());
        let mut st = inv.terms().stream().unwrap();
        while st.advance() {
            if has(st.key()) {
                w.lookups += 1;
                w.entries += winv.terms().get(st.key()).unwrap().map_or(0, |i| i.doc_freq as u64);
            }
        }
        for word in &ctx.w_only[ord as usize][fi] {
            w.words_walked += 1;
            if has(word) {
                w.lookups += 1;
                w.entries += winv.terms().get(word).unwrap().map_or(0, |i| i.doc_freq as u64);
            }
        }
    }
}

/// Step 1e, a phrase: `Short` when a stitch holds every match over a seam (the phrase has `stitch + 1` positions
/// or fewer), else `Phrase` (one.rs).
pub fn short_1e(f: &F, part: &Part) -> bool {
    // Step 1f (an index with a stitch for the first seam only): every phrase is `Phrase`, which reads the slots.
    if f.seam_first {
        return false;
    }
    f.stitch > 0 && part.len <= f.stitch + 1 && !plant("1e-short-search-for-long-phrases")
        || (f.stitch > 0 && plant("1e-short-search-for-long-phrases"))
}

fn phrase_1e(ctx: &Arc<Ctx>, part: &Part, mode: Mode, stats: Option<&Arc<Mutex<Work>>>, pass_only: bool) -> Box<dyn Query> {
    if short_1e(&ctx.f, part) {
        Box::new(super::one::Short { part: part.clone(), ctx: ctx.clone(), stats: stats.cloned(), clock: mode.clock, pass_only })
    } else {
        Box::new(super::one::Phrase { part: part.clone(), ctx: ctx.clone(), stats: stats.cloned(), clock: mode.clock, pass_only })
    }
}

/// The pointer search of one part alone (for `pieces-time split`).
pub fn pointer_query(ctx: &Arc<Ctx>, part: &Part, mode: Mode, stats: Option<&Arc<Mutex<Work>>>) -> Box<dyn Query> {
    if mode.e {
        // Step 1e has no pointer search of its own: the pass alone (no candidate tested, no piece list read).
        return phrase_1e(ctx, part, mode, stats, true);
    }
    Box::new(PieceJoin { part: part.clone(), ctx: ctx.clone(), mode, stats: stats.cloned() })
}

/// The traces that have a span with the needle, the short way (design 3.7): the traces of the pieces that have it,
/// and of the spans that have it inline. No step 2. Only for one word, or letters inside a word: a live piece
/// always has a live span that uses it. `None`: the needle needs the spans.
pub fn pieces_trace_query(f: &F, needle: &Needle) -> Option<Box<dyn Query>> {
    match &needle.parts[..] {
        _ if f.stay => None,
        [p] if p.words.len() == 1 => Some(any_of(vec![text_query(f.input, p), text_query(f.output, p), text_query(f.p_text, p)])),
        _ => None,
    }
}

/// The counted work of `terms` as one phrase in the segments `segs` (the rule is at the top of this file).
/// `within`: only in the documents of these traces (`trace_fields`: the lists that hold them).
fn count_phrase(s: &Searcher, segs: &[SegmentOrdinal], terms: &Terms, within: Option<(&[u64], &[Field])>, w: &mut Work) {
    let field = terms[0].1.field();
    for &ord in segs {
        let reader = s.segment_reader(ord);
        let inv = reader.inverted_index(field).unwrap();
        let mut lists: Vec<SegmentPostings> = Vec::new();
        for (_, t) in terms {
            w.lookups += 1;
            match inv.read_postings(t, IndexRecordOption::WithFreqs).unwrap() {
                Some(p) => lists.push(p),
                None => break,
            }
        }
        if lists.len() < terms.len() {
            continue;
        }
        lists.sort_by_key(SegmentPostings::doc_freq);
        // One look-up of `doc` in each list until one misses; the positions of all when none does.
        fn walk(lists: &mut [SegmentPostings], doc: u32, lead_freq: u32, w: &mut Work) {
            for p in lists.iter_mut() {
                w.entries += 1;
                if p.doc() < doc {
                    p.seek(doc);
                }
                if p.doc() != doc {
                    return;
                }
            }
            w.positions += lead_freq as u64 + lists.iter().map(|p| p.term_freq() as u64).sum::<u64>();
        }
        if let Some((traces, fields)) = within {
            let mut docs = Vec::new();
            for tf in fields {
                let tinv = reader.inverted_index(*tf).unwrap();
                for t in traces {
                    w.lookups += 1;
                    if let Some(mut p) = tinv.read_postings(&Term::from_field_u64(*tf, *t), IndexRecordOption::Basic).unwrap() {
                        while p.doc() != TERMINATED {
                            docs.push(p.doc());
                            p.advance();
                        }
                    }
                }
            }
            w.trace_entries += docs.len() as u64;
            docs.sort_unstable();
            docs.into_iter().for_each(|d| walk(&mut lists, d, 0, w));
        } else if lists.len() == 1 {
            w.entries += lists[0].doc_freq() as u64;
        } else {
            let (lead, rest) = lists.split_first_mut().unwrap();
            while lead.doc() != TERMINATED {
                w.entries += 1;
                walk(rest, lead.doc(), lead.term_freq(), w);
                lead.advance();
            }
        }
    }
}

/// The counted work of one part on one text field (a query of `text_query`).
pub fn count_text(s: &Searcher, segs: &[SegmentOrdinal], field: Field, part: &Part, w: &mut Work) {
    w.queries += 1;
    if part.contains {
        let letters = part.words[0].1.as_bytes();
        for &ord in segs {
            let inv = s.segment_reader(ord).inverted_index(field).unwrap();
            let mut stream = inv.terms().stream().unwrap();
            while stream.advance() {
                w.words_walked += 1;
                if stream.key().windows(letters.len()).any(|x| x == letters) {
                    w.entries += stream.value().doc_freq as u64;
                }
            }
        }
    } else {
        count_phrase(s, segs, &part.words.iter().map(|(o, x)| (*o as usize, Term::from_field_text(field, x))).collect(), None, w);
    }
}

// ---------- step 1: the pieces ----------

struct Step1<'a> {
    s: &'a Searcher,
    f: &'a F,
    mode: Mode,
    segs: &'a [SegmentOrdinal],
    /// Count the work of Tantivy's queries too (a second walk of their lists).
    counting: bool,
    /// The columns of pieces that were asked, by segment and column (`P_NUM`, `P_LEN`, `TRACE`).
    cols: HashMap<(SegmentOrdinal, usize), Column<u64>>,
}

const P_NUM: usize = 0;
const P_LEN: usize = 1;
const TRACE: usize = 2;

impl Step1<'_> {
    fn col(&mut self, ord: SegmentOrdinal, which: usize) -> &Column<u64> {
        let s = self.s;
        self.cols.entry((ord, which)).or_insert_with(|| s.segment_reader(ord).fast_fields().u64(["p_num", "p_len", "trace_num"][which]).unwrap())
    }

    /// The trace of a piece. Counted by the caller.
    fn trace(&mut self, a: DocAddress) -> u64 {
        self.col(a.segment_ord, TRACE).first(a.doc_id).expect("a piece has its trace")
    }

    fn docs(&self, q: &dyn Query, w: &mut Work) -> Vec<DocAddress> {
        w.queries += 1;
        let weight = q.weight(EnableScoring::disabled_from_searcher(self.s)).unwrap();
        let mut out = Vec::new();
        for &ord in self.segs {
            weight.for_each_no_score(self.s.segment_reader(ord), &mut |docs| out.extend(docs.iter().map(|d| DocAddress::new(ord, *d)))).unwrap();
        }
        out
    }

    fn count(&self, terms: &Terms, within: Option<&[u64]>, w: &mut Work) {
        if self.counting {
            let both = [self.f.p_trace, self.f.s_trace];
            count_phrase(self.s, self.segs, terms, within.map(|t| (t, if self.mode.one_trace_list { &both[..] } else { &both[..1] })), w);
        }
    }

    /// The pieces that a query finds. With `two_columns`, and when the work is counted (for `count_skips`), each
    /// with its trace.
    fn keys(&mut self, docs: Vec<DocAddress>, w: &mut Work) -> Vec<u64> {
        let (two, traces) = (self.mode.two_columns, self.mode.two_columns || self.counting);
        (w.pieces_found, w.piece_columns) = (w.pieces_found + docs.len() as u64, w.piece_columns + docs.len() as u64 * if two { 2 } else { 1 });
        docs.into_iter()
            .map(|a| {
                let trace = if traces { self.trace(a) } else { 0 };
                hit(trace, self.col(a.segment_ord, P_NUM).first(a.doc_id).expect("only a piece has p_text"))
            })
            .collect()
    }

    /// The pieces of all segments that have `terms` as a phrase.
    fn all(&mut self, terms: Terms, w: &mut Work) -> Vec<u64> {
        self.count(&terms, None, w);
        let docs = self.docs(&*phrase(&terms), w);
        self.keys(docs, w)
    }

    /// The pieces of these traces that have `terms` as a phrase.
    fn within(&mut self, terms: &Terms, traces: &[u64], w: &mut Work) -> Vec<DocAddress> {
        self.count(terms, Some(traces), w);
        let in_traces = TermSetQuery::new(traces.iter().map(|x| Term::from_field_u64(self.f.p_trace, *x)));
        self.docs(&BooleanQuery::new(vec![(Occur::Must, phrase(terms)), (Occur::Must, Box::new(in_traces))]), w)
    }

    /// Step 1 as ANU-72 step 1 ran it: every segment at once, the borders by pairs of queries.
    fn all_at_once(&mut self, part: &Part, w: &mut Work) -> Hits {
        let mut hits = Hits::default();
        w.step1_segments += self.segs.len() as u64;
        // (I) Inside one piece.
        if self.counting {
            count_text(self.s, self.segs, self.f.p_text, part, w);
            w.queries -= 1; // `docs` counts it
        }
        let docs = self.docs(&*text_query(self.f.p_text, part), w);
        hits.inside = self.keys(docs, w);
        if part.len > 1 {
            self.pairs(part, &mut hits, w);
        }
        hits
    }

    fn t(&self, x: &str) -> Term {
        Term::from_field_text(self.f.p_text, x)
    }
    /// left(k): the words before offset k, then the end mark.
    fn left_terms(&self, part: &Part, k: u32) -> Terms {
        part.words.iter().filter(|x| x.0 < k).map(|(o, x)| (*o as usize, self.t(x))).chain((!plant("left-without-end-mark")).then(|| (k as usize, self.t(END)))).collect()
    }
    /// right(k): the start mark, then the words from offset k on.
    fn right_terms(&self, part: &Part, k: u32) -> Terms {
        (!plant("right-without-start-mark")).then(|| (0, self.t(START))).into_iter().chain(part.words.iter().filter(|x| x.0 >= k).map(|(o, x)| ((o - k + 1) as usize, self.t(x)))).collect()
    }
    /// The start mark, the words of offsets `s .. s + n` at their places, and with `end` the end mark after them.
    fn from_terms(&self, part: &Part, s: u32, n: u32, end: bool) -> Terms {
        [(0, self.t(START))].into_iter().chain(part.words.iter().filter(|x| x.0 >= s && x.0 < s + n).map(|(o, x)| ((o - s + 1) as usize, self.t(x)))).chain(end.then(|| (n as usize + 1, self.t(END)))).collect()
    }

    /// The borders as ANU-72 step 1 found them: a pair of queries for each place of the border in the phrase.
    fn pairs(&mut self, part: &Part, hits: &mut Hits, w: &mut Work) {
        assert!(self.mode.two_columns, "the border by pairs needs the trace of each piece");
        let len = part.len;
        let df: Vec<u64> = part.words.iter().map(|(_, x)| self.s.doc_freq(&self.t(x)).unwrap()).collect();
        // (hits, found in all pieces and not only in the traces of the other side)
        let mut left: BTreeMap<u32, (Vec<u64>, bool)> = BTreeMap::new();
        let mut right: BTreeMap<u32, (Vec<u64>, bool)> = BTreeMap::new();
        // (II) Across one border, for each place of the border in the phrase. The side with the rarest word
        // first; the other side only in the traces of what the first found.
        for k in 1..len {
            let rarest = |side: &dyn Fn(u32) -> bool| part.words.iter().zip(&df).filter(|(x, _)| side(x.0)).map(|x| *x.1).min().unwrap_or(u64::MAX);
            let left_first = rarest(&|o| o < k) <= rarest(&|o| o >= k);
            let (first_terms, second_terms) = if left_first { (self.left_terms(part, k), self.right_terms(part, k)) } else { (self.right_terms(part, k), self.left_terms(part, k)) };
            let first = self.all(first_terms, w);
            let mut second = Vec::new();
            if !first.is_empty() {
                let traces: Vec<u64> = first.iter().map(|h| trace_of(*h)).collect::<BTreeSet<u64>>().into_iter().collect();
                let docs = self.within(&second_terms, &traces, w);
                second = self.keys(docs, w);
            }
            let (l, r) = if left_first { ((first, true), (second, false)) } else { ((second, false), (first, true)) };
            left.insert(k, l);
            right.insert(k, r);
        }
        // (III) A piece that lies wholly inside the phrase has 8 positions or more (C2), so the phrase has 10.
        // For each offset s: the pieces that start with the 8 words from s on; then, by their number of
        // positions n, those that are exactly the words s .. s+n. Each needs left(s) and right(s+n) in full.
        if len >= 10 && !plant("no-middle") {
            let (mut need_left, mut need_right) = (BTreeSet::new(), BTreeSet::new());
            for s in 1..=len - 9 {
                let lead = self.from_terms(part, s, MIN_WORDS, false);
                if lead.len() < 2 {
                    continue; // 8 dropped long words in a row: no query can lead
                }
                self.count(&lead, None, w);
                let mut by_n: BTreeMap<u32, Vec<DocAddress>> = BTreeMap::new();
                for a in self.docs(&*phrase(&lead), w) {
                    by_n.entry(self.positions_of(a, w)).or_default().push(a);
                }
                for (n, docs) in by_n {
                    if s + n > len - 1 {
                        continue; // the phrase ends inside this piece: that is right(s)
                    }
                    let whole = self.from_terms(part, s, n, true);
                    self.count(&whole, None, w);
                    let ok: HashSet<DocAddress> = self.docs(&*phrase(&whole), w).into_iter().collect();
                    let docs: Vec<DocAddress> = docs.into_iter().filter(|a| ok.contains(a)).collect();
                    if docs.is_empty() {
                        continue;
                    }
                    hits.middle.extend(self.keys(docs, w).into_iter().map(|key| (s, key, n)));
                    need_left.insert(s);
                    need_right.insert(s + n);
                }
            }
            for k in need_left {
                if !left[&k].1 {
                    let all = self.all(self.left_terms(part, k), w);
                    left.insert(k, (all, true));
                }
            }
            for k in need_right {
                if !right[&k].1 {
                    let all = self.all(self.right_terms(part, k), w);
                    right.insert(k, (all, true));
                }
            }
        }
        hits.left.extend(left.into_iter().flat_map(|(k, (v, _))| v.into_iter().map(move |key| (k, key))));
        hits.right.extend(right.into_iter().flat_map(|(k, (v, _))| v.into_iter().map(move |key| (k, key))));
    }

    /// The position of the end mark of a piece, minus 1: how many positions the piece has (as step 1 read it).
    fn positions_of(&self, a: DocAddress, w: &mut Work) -> u32 {
        let inv = self.s.segment_reader(a.segment_ord).inverted_index(self.f.p_text).unwrap();
        let mut p = inv.read_postings(&self.t(END), IndexRecordOption::WithFreqsAndPositions).unwrap().unwrap();
        p.seek(a.doc_id);
        let mut at = Vec::new();
        p.positions(&mut at);
        (w.lookups, w.entries, w.positions) = (w.lookups + 1, w.entries + 1, w.positions + 1);
        at[0] - 1
    }

    /// The words of the part, the rarest first (by the pieces that have them, in these segments). The first is the
    /// anchor of the borders. It must be the same word in every segment of a search: a match has it in one piece.
    fn order(&self, part: &Part, w: &mut Work) -> Vec<usize> {
        let mut df = vec![0u64; part.words.len()];
        for &ord in self.segs {
            let inv = self.s.segment_reader(ord).inverted_index(self.f.p_text).unwrap();
            for (i, (_, x)) in part.words.iter().enumerate() {
                w.lookups += 1;
                df[i] += inv.doc_freq(&self.t(x)).unwrap() as u64;
            }
        }
        let mut order: Vec<usize> = (0..part.words.len()).collect();
        order.sort_by_key(|i| (df[*i], *i));
        order
    }

    /// Step 1 in one segment: (I) the pieces with the part inside, and for a phrase the pieces at a border, from
    /// the rarest word of the phrase (`order[0]`).
    ///
    /// A match of the phrase in a text has this word in exactly one piece. Let the word be at position `q` of a
    /// piece of `n` positions (1 ..= n; the marks are at 0 and n + 1), and at offset `o` of the phrase. Then
    /// offset 0 of the phrase is at position `a = q - o`, and its last offset at `b = a + len - 1`:
    ///   - 1 <= a and b <= n: the match is inside the piece: (I) has it;
    ///   - a < 1: the piece starts at offset `k_in = 1 - a` of the phrase;
    ///   - b > n: the next piece starts at offset `k_out = n + 1 - a`.
    /// So the list of the word, its positions and one column value (`p_len`) give every piece that can be at a
    /// border, with the one place of the border. The other words of the piece are then checked at their places.
    /// The pieces before and after it are asked for by `borders`, only in its trace.
    fn one(&mut self, ord: SegmentOrdinal, part: &Part, order: &[usize], inside: &dyn Weight, w: &mut Work) -> Hits {
        let (s, pt, len) = (self.s, self.f.p_text, part.len);
        let mut hits = Hits::default();
        w.step1_segments += 1;
        if self.counting {
            count_text(s, &[ord], pt, part, w);
        }
        let mut docs = Vec::new();
        inside.for_each_no_score(s.segment_reader(ord), &mut |d| docs.extend(d.iter().map(|d| DocAddress::new(ord, *d)))).unwrap();
        hits.inside = self.keys(docs, w);
        if len == 1 {
            return hits;
        }
        let ai = order[0];
        let o_star = part.words[ai].0 as i64;
        let inv = s.segment_reader(ord).inverted_index(pt).unwrap();
        w.lookups += 1;
        let Some(mut p) = inv.read_postings(&self.t(&part.words[ai].1), IndexRecordOption::WithFreqsAndPositions).unwrap() else { return hits };
        let p_len = self.col(ord, P_LEN).clone();
        // The lists of the other words, opened when the first piece at a border asks.
        let mut others: Vec<Option<Option<SegmentPostings>>> = part.words.iter().map(|_| None).collect();
        let (mut at, mut other_at) = (Vec::new(), Vec::new());
        while p.doc() != TERMINATED {
            let doc = p.doc();
            (w.entries, w.positions, w.piece_columns) = (w.entries + 1, w.positions + p.term_freq() as u64, w.piece_columns + 1);
            p.positions(&mut at);
            let n = p_len.first(doc).expect("a piece has its length") as i64;
            for &q in &at {
                let a = q as i64 - o_star;
                let b = a + len as i64 - 1;
                if a >= 1 && b <= n {
                    continue;
                }
                let k_in = if a < 1 { (1 - a) as u32 } else { 0 };
                let k_out = if b > n { (n + 1 - a) as u32 - plant("anchor-border-early") as u32 } else { len };
                // The other words of the phrase that this piece must hold, each at its place.
                let own = order[1..].iter().filter(|i| k_in <= part.words[**i].0 && part.words[**i].0 < k_out && !plant("anchor-no-own-words")).all(|&i| {
                    let list = others[i].get_or_insert_with(|| {
                        w.lookups += 1;
                        inv.read_postings(&Term::from_field_text(pt, &part.words[i].1), IndexRecordOption::WithFreqsAndPositions).unwrap()
                    });
                    let Some(list) = list else { return false };
                    w.entries += 1;
                    if list.doc() < doc {
                        list.seek(doc);
                    }
                    if list.doc() != doc {
                        return false;
                    }
                    w.positions += list.term_freq() as u64;
                    list.positions(&mut other_at);
                    other_at.contains(&((a + part.words[i].0 as i64) as u32))
                });
                if !own {
                    continue;
                }
                // Its number, and its trace: the pieces on its other sides are asked for in that trace only.
                w.piece_columns += 2;
                let trace = self.trace(DocAddress::new(ord, doc));
                let key = hit(if self.mode.two_columns || self.counting { trace } else { 0 }, self.col(ord, P_NUM).first(doc).unwrap());
                if k_in > 0 {
                    hits.need_before.push((k_in, trace));
                }
                if k_out < len {
                    hits.need_after.push((k_out, trace));
                }
                match (k_in > 0, k_out < len) {
                    (false, _) => hits.left.push((k_out, key)),
                    (true, false) => hits.right.push((k_in, key)),
                    (true, true) => hits.middle.push((k_in, key, n as u32)),
                }
            }
            p.advance();
        }
        hits
    }

    /// The pieces before and after the pieces at a border, only in their traces, in the segments `self.segs`.
    /// A piece that lies wholly inside the phrase (8 positions or more, C2) asks for the piece on its other side
    /// again.
    fn borders(&mut self, part: &Part, hits: &mut Hits, w: &mut Work) {
        let len = part.len;
        let (mut need_before, mut need_after): (BTreeMap<u32, BTreeSet<u64>>, BTreeMap<u32, BTreeSet<u64>>) = Default::default();
        for (k, t) in std::mem::take(&mut hits.need_before) {
            need_before.entry(k).or_default().insert(t);
        }
        for (k, t) in std::mem::take(&mut hits.need_after) {
            need_after.entry(k).or_default().insert(t);
        }
        let (mut done_before, mut done_after): (HashSet<(u32, u64)>, HashSet<(u32, u64)>) = Default::default();
        loop {
            if let Some((k, traces)) = need_before.pop_first() {
                let traces: Vec<u64> = traces.into_iter().filter(|t| done_before.insert((k, *t))).collect();
                if traces.is_empty() {
                    continue;
                }
                // A piece that ends with the words before offset k.
                let docs = self.within(&self.left_terms(part, k), &traces, w);
                hits.left.extend(self.keys(docs, w).into_iter().map(|key| (k, key)));
                // A piece that ends at offset k and starts inside the phrase: it ends with the 8 words before k.
                if k > MIN_WORDS && !plant("no-middle") {
                    let tail: Terms = part.words.iter().filter(|x| x.0 >= k - MIN_WORDS && x.0 < k).map(|(o, x)| ((o - (k - MIN_WORDS)) as usize, self.t(x))).chain([(MIN_WORDS as usize, self.t(END))]).collect();
                    let docs = self.within(&tail, &traces, w);
                    for (s, trace, _) in self.middles(part, docs, &traces, &|n| (n < k).then(|| k - n), hits, w) {
                        need_before.entry(s).or_default().insert(trace);
                    }
                }
            } else if let Some((k, traces)) = need_after.pop_first() {
                let traces: Vec<u64> = traces.into_iter().filter(|t| done_after.insert((k, *t))).collect();
                if traces.is_empty() {
                    continue;
                }
                // A piece that starts with the words from offset k on.
                let docs = self.within(&self.right_terms(part, k), &traces, w);
                hits.right.extend(self.keys(docs, w).into_iter().map(|key| (k, key)));
                // A piece that starts at offset k and ends inside the phrase: it starts with the 8 words from k.
                if len - k > MIN_WORDS && !plant("no-middle") {
                    let docs = self.within(&self.from_terms(part, k, MIN_WORDS, false), &traces, w);
                    for (s, trace, n) in self.middles(part, docs, &traces, &|n| (k + n < len).then_some(k), hits, w) {
                        need_after.entry(s + n).or_default().insert(trace);
                    }
                }
            } else {
                break;
            }
        }
    }

    /// Of `docs`, the pieces that lie wholly inside the phrase: with `n` positions, `start(n)` says at which offset
    /// such a piece starts (None: it is not inside). The whole piece is then checked with one query for each `n`.
    /// Returns (offset, trace, positions) of the pieces that are new in `hits.middle`.
    fn middles(&mut self, part: &Part, docs: Vec<DocAddress>, traces: &[u64], start: &dyn Fn(u32) -> Option<u32>, hits: &mut Hits, w: &mut Work) -> Vec<(u32, u64, u32)> {
        let mut by: BTreeMap<(u32, u32), Vec<DocAddress>> = BTreeMap::new();
        for a in docs {
            w.piece_columns += 1;
            let n = self.col(a.segment_ord, P_LEN).first(a.doc_id).unwrap() as u32;
            if let Some(s) = start(n).filter(|_| n >= MIN_WORDS) {
                by.entry((s, n)).or_default().push(a);
            }
        }
        let mut out = Vec::new();
        for ((s, n), docs) in by {
            let ok: HashSet<DocAddress> = self.within(&self.from_terms(part, s, n, true), traces, w).into_iter().collect();
            let docs: Vec<DocAddress> = docs.into_iter().filter(|a| ok.contains(a)).collect();
            let found: Vec<u64> = docs.iter().map(|a| self.trace(*a)).collect();
            w.piece_columns += if self.mode.two_columns { 0 } else { docs.len() as u64 }; // else `keys` counts the trace
            for (key, trace) in self.keys(docs, w).into_iter().zip(found) {
                if !hits.middle.iter().any(|m| (m.0, m.1) == (s, key)) {
                    hits.middle.push((s, key, n));
                    out.push((s, trace, n));
                }
            }
        }
        out
    }
}

/// Does a recipe (its runs: first number, count) hold what step 1 found in its trace?
fn holds(runs: &[(u32, u32)], th: &TraceHits) -> bool {
    // A piece with the whole part inside.
    if runs.iter().any(|&(first, count)| th.has_inside(first, count)) {
        return true;
    }
    // The piece after piece `ord` of run `ri`: the next of the run, or the first of the next run.
    let next = |ri: usize, ord: u32| -> Option<(usize, u32)> {
        if ord + 1 < runs[ri].0 + runs[ri].1 {
            Some((ri, ord + 1))
        } else {
            runs.get(ri + 1).filter(|_| !plant("no-run-border")).map(|r| (ri + 1, r.0))
        }
    };
    for (ri, &(first, count)) in runs.iter().enumerate() {
        for &(a, k) in th.left[th.left.partition_point(|x| x.0 < first)..].iter().take_while(|x| x.0 < first + count) {
            // a ends with the words before k. Then pieces that are wholly inside, then one that starts with the rest.
            let (mut at, mut cur) = (k, next(ri, a));
            while let Some((ri, b)) = cur {
                if th.right.contains(&(at, b)) {
                    return true;
                }
                match th.middle.get(&(at, b)) {
                    Some(n) => (at, cur) = (at + n, next(ri, b)),
                    None => break,
                }
            }
        }
    }
    false
}

// ---------- the query ----------

/// The spans whose input or output, kept as pieces, has one part of a text condition.
#[derive(Clone)]
pub struct PieceJoin {
    pub part: Part,
    pub ctx: Arc<Ctx>,
    pub mode: Mode,
    /// Where the counted work goes. With it, the lists of Tantivy's queries are walked a second time to count.
    pub stats: Option<Arc<Mutex<Work>>>,
}

impl fmt::Debug for PieceJoin {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        write!(out, "PieceJoin({} words, {:?})", self.part.words.len(), self.mode)
    }
}

impl Query for PieceJoin {
    fn weight(&self, es: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let s = es.searcher().expect("a search gives its searcher").clone();
        // (I): the query of today, on the text of the pieces.
        let inside = if self.mode.stay { Box::new(tantivy::query::EmptyQuery) as Box<dyn Query> } else { text_query(self.ctx.f.p_text, &self.part) }.weight(EnableScoring::disabled_from_searcher(&s))?;
        let per_seg = s.segment_readers().iter().map(|_| OnceLock::new()).collect();
        Ok(Box::new(JoinWeight { q: self.clone(), s, inside, order: OnceLock::new(), per_seg, memo: Mutex::new(HashMap::new()) }))
    }
}

/// What step 1 found in a set of segments.
struct Found {
    hits: Hits,
    /// Step 2 by trace: the hits go by trace (the key is the trace). The other ways: all are under the key 0.
    by_trace: bool,
    /// trace -> its hits; without the traces that have no piece that can start a match.
    by: OnceLock<HashMap<u64, TraceHits>>,
    /// The lists "piece -> spans": of the pieces with the part inside (every span of them is an answer), and of
    /// the pieces that end with the start of the part (their spans are then tested).
    sure: Vec<u32>,
    maybe: Vec<u32>,
    /// The two lists of numbers as one query each, when they are more than `FEW`.
    sure_set: Option<Box<dyn Weight>>,
    maybe_set: Option<Box<dyn Weight>>,
    join: Join,
}

/// The spans of a segment that have every word of a phrase in the words of one text kept as pieces (`w_in` or
/// `w_out`), in the order of their numbers. Every span with the phrase in pieces is one of them. For each field:
/// the shortest list is read whole, and each of its spans is looked up in the other lists until one misses.
fn candidates(reader: &SegmentReader, f: &F, part: &Part, w: &mut Work) -> tantivy::Result<Vec<DocId>> {
    let mut words: Vec<&str> = part.words.iter().map(|x| x.1.as_str()).collect();
    words.sort_unstable();
    words.dedup();
    let fields = [f.w_in.expect("an index built with `words`"), f.w_out.unwrap()];
    let mut per_field: Vec<Vec<DocId>> = Vec::new();
    for field in &fields[..if plant("prefilter-input-only") { 1 } else { 2 }] {
        let inv = reader.inverted_index(*field)?;
        let mut lists: Vec<SegmentPostings> = Vec::new();
        for word in &words {
            w.lookups += 1;
            match inv.read_postings(&Term::from_field_text(*field, word), IndexRecordOption::Basic)? {
                Some(p) => lists.push(p),
                None => break,
            }
        }
        let mut docs = Vec::new();
        if lists.len() == words.len() {
            lists.sort_by_key(SegmentPostings::doc_freq);
            let (lead, rest) = lists.split_first_mut().unwrap();
            let mut doc = lead.doc();
            while doc != TERMINATED {
                w.entries += 1;
                let all = rest.iter_mut().all(|p| {
                    w.entries += 1;
                    if p.doc() < doc {
                        p.seek(doc);
                    }
                    p.doc() == doc
                });
                if all {
                    docs.push(doc);
                }
                doc = lead.advance();
            }
        }
        per_field.push(docs);
    }
    let mut out: Vec<DocId> = if plant("prefilter-both-fields") {
        per_field[0].iter().copied().filter(|d| per_field[1].binary_search(d).is_ok()).collect()
    } else {
        per_field.concat()
    };
    out.sort_unstable();
    out.dedup();
    w.filter_spans += out.len() as u64;
    Ok(out)
}

/// Up to this many piece terms are looked up one by one; more go into one query (Tantivy's TermSetQuery: one walk
/// of the word list, and a bit for each document of the segment).
// ponytail: a guess, not timed. Time `pieces-time` with other values before a store takes it.
const FEW: usize = 32;

impl Found {
    /// The pieces with the part inside that are the only such piece of their trace, in a trace with no border
    /// hit: no span has two of them, so the lengths of their lists add up to a count. Only when the work is
    /// counted (the hits then hold their traces).
    fn single(&self) -> HashSet<u32> {
        let mut per: HashMap<u64, HashSet<u32>> = HashMap::new();
        for k in &self.hits.inside {
            per.entry(trace_of(*k)).or_default().insert(num_of(*k));
        }
        for (_, k) in &self.hits.left {
            per.entry(trace_of(*k)).or_default().extend([u32::MAX, u32::MAX - 1]);
        }
        per.into_values().filter(|v| v.len() == 1).flatten().collect()
    }

    fn by(&self) -> &HashMap<u64, TraceHits> {
        self.by.get_or_init(|| {
            let mut by: HashMap<u64, TraceHits> = HashMap::new();
            let h = &self.hits;
            let of = |key: &u64| if self.by_trace { trace_of(*key) } else { 0 };
            h.inside.iter().for_each(|k| by.entry(of(k)).or_default().inside.push(num_of(*k)));
            h.left.iter().for_each(|(k, key)| by.entry(of(key)).or_default().left.push((num_of(*key), *k)));
            for (k, key) in &h.right {
                by.entry(of(key)).or_default().right.insert((*k, num_of(*key)));
            }
            for (s, key, n) in &h.middle {
                by.entry(of(key)).or_default().middle.insert((*s, num_of(*key)), *n);
            }
            by.retain(|_, th| !th.inside.is_empty() || !th.left.is_empty());
            by.values_mut().for_each(|th| {
                th.inside.sort_unstable();
                th.inside.dedup();
                th.left.sort_unstable();
                th.left.dedup();
            });
            by
        })
    }
}

struct JoinWeight {
    q: PieceJoin,
    s: Searcher,
    inside: Box<dyn Weight>,
    /// The words of the part, the rarest first, by the segments of the first call.
    order: OnceLock<Vec<usize>>,
    /// Step 1 of each segment (`Step1::one`, and `Step1::borders` for its pieces at a border), made when a search
    /// first asks for the segment.
    per_seg: Vec<OnceLock<Hits>>,
    /// What step 1 found in a set of segments, ready for step 2.
    memo: Mutex<HashMap<Vec<SegmentOrdinal>, Arc<Found>>>,
}

/// Span documents in the order of their numbers.
pub(super) struct Docs {
    pub docs: Vec<DocId>,
    pub at: usize,
}

impl DocSet for Docs {
    fn advance(&mut self) -> DocId {
        self.at += 1;
        self.doc()
    }
    fn doc(&self) -> DocId {
        self.docs.get(self.at).copied().unwrap_or(TERMINATED)
    }
    fn size_hint(&self) -> u32 {
        self.docs.len() as u32
    }
}

impl JoinWeight {
    /// The work of Tantivy's own queries is counted too (second walks of their lists). Not with a clock.
    fn counting(&self) -> bool {
        self.q.stats.is_some() && !self.q.mode.clock
    }

    /// The segments that can hold a piece of a span of segment `ord`: a span uses pieces of its own hour only
    /// (rule S1), and a piece holds the start of its hour.
    fn window(&self, ord: SegmentOrdinal) -> Vec<SegmentOrdinal> {
        if !self.q.mode.window {
            return (0..self.s.segment_readers().len() as SegmentOrdinal).collect();
        }
        let times = &self.q.ctx.times;
        let (lo, hi) = times[ord as usize];
        let lo = if plant("window-without-the-hour") { lo } else { lo.div_euclid(HOUR_MS) * HOUR_MS };
        (0..times.len()).filter(|i| times[*i].0 <= hi && times[*i].1 >= lo).map(|i| i as SegmentOrdinal).collect()
    }

    /// The segments that can hold a piece of the same trace and hour as a piece of segment `ord`: the pieces
    /// before and after a piece at a border are there.
    fn near(&self, ord: SegmentOrdinal) -> Vec<SegmentOrdinal> {
        let times = &self.q.ctx.times;
        if !self.q.mode.window {
            return (0..times.len() as SegmentOrdinal).collect();
        }
        let (lo, hi) = times[ord as usize];
        let (lo, hi) = (lo.div_euclid(HOUR_MS) * HOUR_MS, (hi.div_euclid(HOUR_MS) + 1) * HOUR_MS);
        (0..times.len()).filter(|i| times[*i].0 < hi && times[*i].1 >= lo).map(|i| i as SegmentOrdinal).collect()
    }

    fn step1<'a>(&'a self, segs: &'a [SegmentOrdinal]) -> Step1<'a> {
        Step1 { s: &self.s, f: &self.q.ctx.f, mode: self.q.mode, segs, counting: self.counting(), cols: HashMap::new() }
    }

    fn found(&self, ord: SegmentOrdinal, w: &mut Work) -> tantivy::Result<Arc<Found>> {
        let segs = self.window(ord);
        if let Some(f) = self.memo.lock().unwrap().get(&segs) {
            return Ok(f.clone());
        }
        let (f, mode) = (&self.q.ctx.f, self.q.mode);
        assert!(mode.join != Join::Trace || mode.two_columns, "step 2 by trace needs the trace of each piece");
        let part = &self.q.part;
        let hits = if mode.stay {
            // Step 1d: the places of the phrase in the text of the owners, as piece numbers.
            let t = std::time::Instant::now();
            let order = self.order.get_or_init(|| stay::order(&self.s, f, &segs, part, w));
            tick(w, 0, t);
            let mut all = Hits::default();
            for &o in segs.iter().filter(|o| !(plant("stay-owner-segment-without-pointers") && self.q.ctx.piece_terms[**o as usize].is_none())) {
                all.add(self.per_seg[o as usize].get_or_init(|| {
                    let near = self.near(o);
                    let mut step1 = stay::Step1::new(&self.s, f, &self.q.ctx.pointed);
                    let t = std::time::Instant::now();
                    let mut hits = step1.one(o, part, order, w);
                    let t = tick(w, 1, t);
                    step1.borders(&near, part, &mut hits, w);
                    tick(w, 2, t);
                    hits
                }));
            }
            all
        } else if mode.anchor || part.len == 1 {
            let order = self.order.get_or_init(|| if part.len > 1 { self.step1(&segs).order(part, w) } else { vec![0] });
            let mut all = Hits::default();
            for &o in &segs {
                // Each segment once for a search: its pieces with the part inside, its pieces at a border, and for
                // those the pieces before and after, which are in the segments of the same hours.
                all.add(self.per_seg[o as usize].get_or_init(|| {
                    let near = self.near(o);
                    let mut step1 = self.step1(&near);
                    let mut hits = step1.one(o, part, order, &*self.inside, w);
                    if part.len > 1 {
                        step1.borders(part, &mut hits, w);
                    }
                    hits
                }));
            }
            all
        } else {
            self.step1(&segs).all_at_once(part, w)
        };
        let t_sets = std::time::Instant::now();
        let sorted = |mut v: Vec<u32>| {
            v.sort_unstable();
            v.dedup();
            v
        };
        // The lists "piece -> spans" that step 2 by piece reads: of the pieces with the part inside (every span of
        // them is an answer), and of the pieces at a border (their spans are then tested). Step 1b: a match over a
        // border starts in a piece that ends with the start of the part, and every span names all its pieces.
        // Step 1d: a span names its pointers only, so the pieces at every place of a border are asked, and only
        // those that some span points to.
        let sure_all = sorted(hits.inside.iter().map(|k| num_of(*k)).collect());
        let every_place = mode.stay && !plant("stay-maybe-left-only");
        let border = hits.left.iter().map(|x| num_of(x.1)).chain(hits.right.iter().filter(|_| every_place).map(|x| num_of(x.1))).chain(hits.middle.iter().filter(|_| every_place).map(|x| num_of(x.1)));
        let maybe_all = sorted(border.filter(|k| sure_all.binary_search(k).is_err() && (!mode.stay || self.q.ctx.pointed.has(*k))).collect());
        let pieces = if mode.stay { (sure_all.len() + maybe_all.len()) as u64 } else { (hits.inside.len() + hits.left.len()) as u64 };
        let join = match mode.join {
            Join::Auto if pieces == 0 => Join::Piece,
            Join::Auto => {
                // Scan when the lists of the pieces would be longer than a pass over the spans.
                let [spans, terms, entries] = segs.iter().fold([0u64; 3], |a, o| [0, 1, 2].map(|k| a[k] + self.q.ctx.counts[*o as usize][k]));
                if pieces as f64 * (entries as f64 / terms.max(1) as f64) > (mode.scan_over * spans) as f64 {
                    Join::Scan
                } else {
                    Join::Piece
                }
            }
            j => j,
        };
        let (mut sure, mut maybe, mut sure_set, mut maybe_set) = (Vec::new(), Vec::new(), None, None);
        if join == Join::Piece {
            (sure, maybe) = (sure_all, maybe_all);
            let es = EnableScoring::disabled_from_searcher(&self.s);
            let set = |nums: &[u32]| -> tantivy::Result<Option<Box<dyn Weight>>> {
                if nums.len() <= FEW {
                    return Ok(None);
                }
                TermSetQuery::new(nums.iter().map(|k| Term::from_field_u64(f.r_piece, *k as u64))).weight(es).map(Some)
            };
            (sure_set, maybe_set) = (set(&sure)?, set(&maybe)?);
        }
        let found = Arc::new(Found { hits, by_trace: join == Join::Trace, by: OnceLock::new(), sure, maybe, sure_set, maybe_set, join });
        self.memo.lock().unwrap().insert(segs, found.clone());
        tick(w, 3, t_sets);
        Ok(found)
    }

    /// Do the recipes of span `doc` hold what step 1 found in its trace?
    fn test(&self, cols: &[Column<u64>; 2], doc: DocId, th: &TraceHits, runs: &mut Vec<(u32, u32)>, w: &mut Work) -> bool {
        let (bits, lazy) = (self.q.ctx.f.run_bits, self.q.mode.lazy);
        w.spans_tested += 1;
        let mut hit = false;
        let mut all: Vec<(u32, u32)> = Vec::new();
        for col in cols {
            if lazy && th.left.is_empty() {
                // One word, or a phrase with no border in this trace: the first run that holds a piece decides.
                for v in col.values_for_doc(doc) {
                    w.recipe_values += 1;
                    let (first, count) = run_of(v, bits);
                    if th.has_inside(first, count) {
                        return true;
                    }
                }
                if plant("lazy-input-only") {
                    return false;
                }
                continue;
            }
            runs.clear();
            runs.extend(col.values_for_doc(doc).map(|v| run_of(v, bits)));
            w.recipe_values += runs.len() as u64;
            hit = hit || holds(runs, th);
            if hit && lazy {
                return true;
            }
            if self.counting() {
                all.extend(runs.iter().copied());
            }
        }
        if self.counting() && !lazy && th.left.is_empty() {
            // With the pieces of a span as sorted runs with no overlap, each piece of the trace that matches is
            // one binary search; or one pass when that is less.
            all.sort_unstable();
            let mut merged: Vec<(u32, u32)> = Vec::new();
            for (first, count) in all {
                match merged.last_mut() {
                    Some(m) if first <= m.0 + m.1 => m.1 = m.1.max(first + count - m.0),
                    _ => merged.push((first, count)),
                }
            }
            let n = merged.len() as u64;
            let probes = (u64::BITS - n.leading_zeros()) as u64;
            w.sorted_sim += n.min(th.inside.len() as u64 * probes);
        } else if self.counting() && !lazy {
            w.sorted_sim += all.len() as u64; // a border needs the order of the pieces: the recipe as it is
        }
        hit
    }

    /// Step 2 tests the spans of the first filter one by one when they are fewer than the entries that the lists
    /// "piece -> spans" of this segment would give (the pieces found that the segment can name, times the spans
    /// that name a piece on average), and always in place of a scan.
    // ponytail: a guess from the counted steps (a test reads 1 recipe value or more; a list entry is 1 step). Not timed.
    fn test_one_by_one(&self, cands: &[DocId], found: &Found, ord: SegmentOrdinal) -> bool {
        match found.join {
            Join::Scan => true,
            Join::Piece => {
                let Some((lo, hi)) = self.q.ctx.piece_terms[ord as usize] else { return true };
                let here = |nums: &[u32]| nums.partition_point(|n| *n as u64 <= hi) - nums.partition_point(|n| (*n as u64) < lo);
                let [_, terms, entries] = self.q.ctx.counts[ord as usize];
                (cands.len() as f64) < (here(&found.sure) + here(&found.maybe)) as f64 * (entries as f64 / terms.max(1) as f64)
            }
            _ => false,
        }
    }

    fn step2(&self, ord: SegmentOrdinal, reader: &SegmentReader, found: &Found, cands: Option<&[DocId]>, boost: Score, w: &mut Work) -> tantivy::Result<Box<dyn Scorer>> {
        let (f, mode) = (&self.q.ctx.f, self.q.mode);
        let counting = self.counting();
        let ff = reader.fast_fields();
        let recipes = || -> tantivy::Result<[Column<u64>; 2]> { Ok([ff.u64("r_in")?, ff.u64("r_out")?]) };
        let mut runs: Vec<(u32, u32)> = Vec::new();
        let mut out: Vec<DocId> = Vec::new();
        if let Some(cands) = cands.filter(|c| self.test_one_by_one(c, found, ord)) {
            // The spans of the first filter, each tested: no list "piece -> spans" is read, and no span is scanned.
            let Some(th) = found.by().get(&0) else { return Ok(Box::new(EmptyScorer)) };
            let cols = recipes()?;
            w.filter_step2_segments += 1;
            for &doc in cands {
                if plant("prefilter-candidates-sure") || self.test(&cols, doc, th, &mut runs, w) {
                    out.push(doc);
                }
            }
            return Ok(Box::new(ConstScorer::new(Docs { docs: out, at: 0 }, boost)));
        }
        match found.join {
            Join::Piece => {
                // A piece term can be in this segment only when its number is between the first and the last
                // piece term of the segment.
                let Some((lo, hi)) = self.q.ctx.piece_terms[ord as usize] else { return Ok(Box::new(EmptyScorer)) };
                let here = |nums: &[u32]| -> std::ops::Range<usize> { nums.partition_point(|n| (*n as u64) < lo)..nums.partition_point(|n| *n as u64 <= hi) };
                let (sure, maybe) = (&found.sure[here(&found.sure)], &found.maybe[here(&found.maybe)]);
                let inv = reader.inverted_index(f.r_piece)?;
                if counting {
                    // One look-up for each of them.
                    let single = found.single();
                    for key in sure.iter().chain(maybe) {
                        (w.piece_terms, w.lookups) = (w.piece_terms + 1, w.lookups + 1);
                        if let Some(info) = inv.get_term_info(&Term::from_field_u64(f.r_piece, *key as u64))? {
                            w.piece_term_entries += info.doc_freq as u64;
                            if single.contains(key) {
                                w.count_skips += info.doc_freq as u64;
                            }
                        }
                    }
                }
                // The spans of the lists of `nums`, in the order of their numbers.
                let spans_of = |nums: &[u32], set: &Option<Box<dyn Weight>>| -> tantivy::Result<Vec<DocId>> {
                    let mut docs: Vec<DocId> = Vec::new();
                    match set {
                        _ if nums.is_empty() => {}
                        Some(set) => set.for_each_no_score(reader, &mut |d| docs.extend_from_slice(d))?,
                        None => {
                            for num in nums {
                                if let Some(mut p) = inv.read_postings(&Term::from_field_u64(f.r_piece, *num as u64), IndexRecordOption::Basic)? {
                                    while p.doc() != TERMINATED {
                                        docs.push(p.doc());
                                        p.advance();
                                    }
                                }
                            }
                            docs.sort_unstable();
                            docs.dedup();
                        }
                    }
                    Ok(docs)
                };
                if maybe.is_empty() {
                    // A word, or a phrase with no border here: the spans of the lists are the answer.
                    return match &found.sure_set {
                        _ if sure.is_empty() => Ok(Box::new(EmptyScorer)),
                        Some(set) => set.scorer(reader, boost),
                        None => Ok(Box::new(ConstScorer::new(Docs { docs: spans_of(sure, &None)?, at: 0 }, boost))),
                    };
                }
                // A phrase with a border: the spans that have a piece that ends with its start are tested.
                let (th, cols) = (found.by().get(&0), recipes()?);
                let sure = spans_of(sure, &found.sure_set)?;
                for doc in spans_of(maybe, &found.maybe_set)? {
                    if sure.binary_search(&doc).is_err() && (plant("piece-join-no-test") || th.is_some_and(|th| self.test(&cols, doc, th, &mut runs, w))) {
                        out.push(doc);
                    }
                }
                out.extend(sure);
                out.sort_unstable();
            }
            Join::Trace => {
                let by = found.by();
                if by.is_empty() {
                    return Ok(Box::new(EmptyScorer));
                }
                let (cols, trace_num) = (recipes()?, ff.u64("trace_num")?);
                let (lo, hi) = (trace_num.min_value(), trace_num.max_value());
                let inv = reader.inverted_index(f.s_trace)?;
                let pieces = reader.inverted_index(f.p_trace)?;
                for (trace, th) in by.iter().filter(|x| (lo..=hi).contains(x.0)) {
                    if mode.one_trace_list {
                        // One list held the pieces of the trace too.
                        w.lookups += 1;
                        w.trace_entries += pieces.doc_freq(&Term::from_field_u64(f.p_trace, *trace))? as u64;
                    }
                    w.lookups += 1;
                    let Some(mut p) = inv.read_postings(&Term::from_field_u64(f.s_trace, *trace), IndexRecordOption::Basic)? else { continue };
                    while p.doc() != TERMINATED {
                        w.trace_entries += 1;
                        if self.test(&cols, p.doc(), th, &mut runs, w) {
                            out.push(p.doc());
                        }
                        p.advance();
                    }
                }
                out.sort_unstable();
            }
            Join::Scan => {
                let Some(th) = found.by().get(&0) else { return Ok(Box::new(EmptyScorer)) };
                let cols = recipes()?;
                w.lookups += 1;
                let Some(mut p) = reader.inverted_index(f.doc_type)?.read_postings(&Term::from_field_u64(f.doc_type, 0), IndexRecordOption::Basic)? else {
                    return Ok(Box::new(EmptyScorer));
                };
                while p.doc() != TERMINATED {
                    w.scan_entries += 1;
                    if self.test(&cols, p.doc(), th, &mut runs, w) {
                        out.push(p.doc());
                    }
                    p.advance();
                }
            }
            Join::Auto => unreachable!("`found` has chosen"),
        }
        Ok(Box::new(ConstScorer::new(Docs { docs: out, at: 0 }, boost)))
    }
}

impl Weight for JoinWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let ord = self.s.segment_readers().iter().position(|r| r.segment_id() == reader.segment_id()).expect("a segment of the searcher") as SegmentOrdinal;
        let mut w = Work::default();
        // Step 1d: a segment where no span has a pointer runs no step. Its spans have the part in their own text
        // or not at all, and the plain query next to this one finds those.
        if self.q.mode.stay && self.q.ctx.piece_terms[ord as usize].is_none() {
            return Ok(Box::new(EmptyScorer));
        }
        // The first filter of a phrase: a segment with no span that has all its words runs no step.
        let cands = if self.q.mode.prefilter && self.q.part.words.len() > 1 { Some(candidates(reader, &self.q.ctx.f, &self.q.part, &mut w)?) } else { None };
        if cands.as_ref().is_some_and(Vec::is_empty) {
            w.filter_empty_segments += 1;
            if let Some(stats) = &self.q.stats {
                stats.lock().unwrap().add(&w);
            }
            return Ok(Box::new(EmptyScorer));
        }
        let found = self.found(ord, &mut w)?;
        w.step2_segments += 1;
        let t = std::time::Instant::now();
        let scorer = self.step2(ord, reader, &found, cands.as_deref(), boost, &mut w);
        tick(&mut w, 4, t);
        if let Some(stats) = &self.q.stats {
            let mut all = stats.lock().unwrap();
            if self.counting() && (w.pieces_found > 0 || w.queries > 0) {
                // step 1 ran in this call: its traces are counted once
                w.traces += found.by().len() as u64;
            }
            all.add(&w);
        }
        scorer
    }

    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("a text kept as pieces has the part", 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_holds_a_chain() {
        // Pieces 4 5 | 9 | 5 6: left(2) = piece 5, a middle of 8 positions = piece 9, right(10) = piece 5.
        let mut th = TraceHits::default();
        th.left.push((5, 2));
        th.middle.insert((2, 9), 8);
        th.right.insert((10, 5));
        assert!(holds(&[(4, 2), (9, 1), (5, 2)], &th));
        assert!(!holds(&[(4, 2), (9, 1), (6, 1)], &th));
        assert!(!holds(&[(4, 2), (5, 2)], &th));
        th.inside = vec![7];
        assert!(th.has_inside(6, 2) && !th.has_inside(8, 3) && !th.has_inside(5, 2));
        assert_eq!((trace_of(hit(77, 5)), num_of(hit(77, 5))), (77, 5));
    }
}
