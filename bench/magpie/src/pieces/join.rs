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
use tantivy::query::{BooleanQuery, ConstScorer, EmptyScorer, EnableScoring, Explanation, Occur, PhraseQuery, Query, RegexQuery, Scorer, TermQuery, TermSetQuery, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocAddress, DocId, DocSet, Score, Searcher, SegmentOrdinal, SegmentReader, Term, TERMINATED};

use super::index::F;
use super::{plant, run_of, Needle, Part, END, MIN_WORDS, START};

const HOUR_MS: i64 = 3_600_000;
/// The low bits of a piece key that hold the number of the piece in its trace.
pub const ORD_BITS: u32 = 24;

/// One number for "piece `ord` of trace `trace`": the column `p_key` of a piece, a term of `r_piece` of a span.
pub fn key(trace: u64, ord: u32) -> u64 {
    assert!(ord < 1 << ORD_BITS && trace < 1 << (64 - ORD_BITS), "a piece key does not fit");
    trace << ORD_BITS | ord as u64
}

fn trace_of(key: u64) -> u64 {
    key >> ORD_BITS
}

fn ord_of(key: u64) -> u32 {
    (key & ((1 << ORD_BITS) - 1)) as u32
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
    /// Step 2 by scan: entries of the list of all spans, and the trace number read for each.
    pub scan_entries: u64,
    pub scan_values: u64,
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
}

impl Work {
    pub fn steps(&self) -> u64 {
        self.entries + self.positions + self.words_walked + self.piece_columns + self.trace_entries + self.piece_term_entries + self.scan_entries + self.scan_values + self.recipe_values
    }
    /// The steps of step 2 alone (what a trace query of one word does not need).
    pub fn step2(&self) -> u64 {
        self.trace_entries + self.piece_term_entries + self.scan_entries + self.scan_values + self.recipe_values
    }
    pub fn add(&mut self, o: &Work) {
        for (a, b) in self.all().into_iter().zip(o.clone().all()) {
            *a += *b;
        }
    }
    fn all(&mut self) -> [&mut u64; 19] {
        [
            &mut self.queries, &mut self.lookups, &mut self.entries, &mut self.positions, &mut self.words_walked, &mut self.pieces_found, &mut self.piece_columns, &mut self.traces,
            &mut self.trace_entries, &mut self.piece_terms, &mut self.piece_term_entries, &mut self.scan_entries, &mut self.scan_values, &mut self.spans_tested, &mut self.recipe_values,
            &mut self.sorted_sim, &mut self.count_skips, &mut self.step1_segments, &mut self.step2_segments,
        ]
    }
    pub fn json(&self, pieces: bool) -> Value {
        let mut v = json!({"steps": self.steps(), "tantivy_queries": self.queries, "word_list_lookups": self.lookups, "list_entries": self.entries, "positions": self.positions, "words_of_word_lists_walked": self.words_walked});
        if pieces {
            for (k, n) in [
                ("pieces_found", self.pieces_found), ("piece_column_values", self.piece_columns), ("traces", self.traces), ("trace_list_entries", self.trace_entries),
                ("piece_terms_asked", self.piece_terms), ("piece_list_entries", self.piece_term_entries), ("scan_list_entries", self.scan_entries), ("scan_trace_numbers", self.scan_values),
                ("spans_tested", self.spans_tested), ("recipe_values", self.recipe_values), ("recipe_values_if_sorted_runs", self.sorted_sim), ("piece_list_entries_a_count_can_skip", self.count_skips),
                ("step2_steps", self.step2()),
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
    /// As step 1: two column values say which piece a document is (the trace, the number). Else one (`p_key`).
    pub two_columns: bool,
    /// The border of a phrase from its rarest word. Else by pairs of queries.
    pub anchor: bool,
    /// A recipe test stops at the first value that decides it.
    pub lazy: bool,
    /// Step 1 reads only the segments that overlap in time with the segment that step 2 is asked for.
    pub window: bool,
    /// `Join::Auto` scans when `pieces found * scan_over` is more than the spans of the segments.
    pub scan_over: u64,
}

impl Mode {
    /// ANU-72 step 1, as it was counted.
    pub const STEP1: Mode = Mode { join: Join::Trace, one_trace_list: true, two_columns: true, anchor: false, lazy: false, window: false, scan_over: 4 };
    /// What this step proposes.
    pub const NEW: Mode = Mode { join: Join::Auto, one_trace_list: false, two_columns: false, anchor: true, lazy: true, window: true, scan_over: 4 };
}

/// What step 1 found in one trace, for one part of a needle.
#[derive(Default)]
struct TraceHits {
    /// Pieces that have the whole part inside (sorted).
    inside: Vec<u32>,
    /// (k, piece): the piece ends with the words before offset k.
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

/// What step 1 found, as piece keys.
#[derive(Default)]
struct Hits {
    inside: Vec<u64>,
    left: Vec<(u32, u64)>,
    right: Vec<(u32, u64)>,
    middle: Vec<(u32, u64, u32)>,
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

/// A needle on the pieces index: each part in an inline text of the span, or in a text kept as pieces.
pub fn pieces_query(f: &F, needle: &Needle, mode: Mode, stats: Option<&Arc<Mutex<Work>>>) -> Box<dyn Query> {
    all_of(
        needle
            .parts
            .iter()
            .map(|p| any_of(vec![text_query(f.input, p), text_query(f.output, p), Box::new(PieceJoin { part: p.clone(), f: *f, mode, stats: stats.cloned() })]))
            .collect(),
    )
}

/// The traces that have a span with the needle, the short way (design 3.7): the traces of the pieces that have it,
/// and of the spans that have it inline. No step 2. Only for one word, or letters inside a word: a live piece
/// always has a live span that uses it. `None`: the needle needs the spans.
pub fn pieces_trace_query(f: &F, needle: &Needle) -> Option<Box<dyn Query>> {
    match &needle.parts[..] {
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
    /// (p_key, p_len) of the segments that were asked.
    cols: HashMap<SegmentOrdinal, (Column<u64>, Column<u64>)>,
}

impl Step1<'_> {
    fn cols(&mut self, ord: SegmentOrdinal) -> &(Column<u64>, Column<u64>) {
        let s = self.s;
        self.cols.entry(ord).or_insert_with(|| {
            let ff = s.segment_reader(ord).fast_fields();
            (ff.u64("p_key").unwrap(), ff.u64("p_len").unwrap())
        })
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

    /// The pieces that a query finds, as keys.
    fn keys(&mut self, docs: Vec<DocAddress>, w: &mut Work) -> Vec<u64> {
        (w.pieces_found, w.piece_columns) = (w.pieces_found + docs.len() as u64, w.piece_columns + docs.len() as u64 * if self.mode.two_columns { 2 } else { 1 });
        docs.into_iter().map(|a| self.cols(a.segment_ord).0.first(a.doc_id).expect("only a piece has p_text")).collect()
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

    fn run(&mut self, part: &Part, w: &mut Work) -> Hits {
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
            if self.mode.anchor {
                self.anchor(part, &mut hits, w);
            } else {
                self.pairs(part, &mut hits, w);
            }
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

    /// The borders from the rarest word of the phrase. A match of the phrase in a text has this word in exactly
    /// one piece. Let the word be at position `q` of a piece of `n` positions (1 ..= n; the marks are at 0 and
    /// n + 1), and at offset `o` of the phrase. Then offset 0 of the phrase is at position `a = q - o`, and its
    /// last offset at `b = a + len - 1`:
    ///   - 1 <= a and b <= n: the match is inside the piece: (I) has it;
    ///   - a < 1: the piece starts at offset `k_in = 1 - a` of the phrase;
    ///   - b > n: the next piece starts at offset `k_out = n + 1 - a`.
    /// So the list of the word, its positions and one column value (`p_len`) give every piece that can be at a
    /// border, with the one place of the border. The other words of the piece are then checked at their places,
    /// and the pieces before and after are asked for only in the traces of the pieces that passed.
    fn anchor(&mut self, part: &Part, hits: &mut Hits, w: &mut Work) {
        let (s, pt, len) = (self.s, self.f.p_text, part.len);
        // The words by how many pieces have them, in these segments.
        let mut df = vec![0u64; part.words.len()];
        for &ord in self.segs {
            let inv = s.segment_reader(ord).inverted_index(pt).unwrap();
            for (i, (_, x)) in part.words.iter().enumerate() {
                w.lookups += 1;
                df[i] += inv.doc_freq(&self.t(x)).unwrap() as u64;
            }
        }
        let mut order: Vec<usize> = (0..part.words.len()).collect();
        order.sort_by_key(|i| (df[*i], *i));
        let ai = order[0];
        let o_star = part.words[ai].0 as i64;
        let (mut need_before, mut need_after): (BTreeMap<u32, BTreeSet<u64>>, BTreeMap<u32, BTreeSet<u64>>) = Default::default();
        let (mut at, mut other_at) = (Vec::new(), Vec::new());
        for &ord in self.segs {
            let inv = s.segment_reader(ord).inverted_index(pt).unwrap();
            w.lookups += 1;
            let Some(mut p) = inv.read_postings(&self.t(&part.words[ai].1), IndexRecordOption::WithFreqsAndPositions).unwrap() else { continue };
            let (p_key, p_len) = self.cols(ord).clone();
            // The lists of the other words, opened when the first piece at a border asks.
            let mut others: Vec<Option<Option<SegmentPostings>>> = part.words.iter().map(|_| None).collect();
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
                    w.piece_columns += 1;
                    let key = p_key.first(doc).unwrap();
                    if k_in > 0 {
                        need_before.entry(k_in).or_default().insert(trace_of(key));
                    }
                    if k_out < len {
                        need_after.entry(k_out).or_default().insert(trace_of(key));
                    }
                    match (k_in > 0, k_out < len) {
                        (false, _) => hits.left.push((k_out, key)),
                        (true, false) => hits.right.push((k_in, key)),
                        (true, true) => hits.middle.push((k_in, key, n as u32)),
                    }
                }
                p.advance();
            }
        }
        // The pieces before and after, only in the traces that have a piece at a border. A piece that lies wholly
        // inside the phrase (8 positions or more, C2) asks for the piece on its other side again.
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
                    for (s, key) in self.middles(part, docs, &traces, &|n| (n < k).then(|| k - n), hits, w) {
                        need_before.entry(s).or_default().insert(trace_of(key));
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
                    let found = self.middles(part, docs, &traces, &|n| (k + n < len).then_some(k), hits, w);
                    for (s, key) in found {
                        let n = hits.middle.iter().rev().find(|m| (m.0, m.1) == (s, key)).unwrap().2;
                        need_after.entry(s + n).or_default().insert(trace_of(key));
                    }
                }
            } else {
                break;
            }
        }
    }

    /// Of `docs`, the pieces that lie wholly inside the phrase: with `n` positions, `start(n)` says at which offset
    /// such a piece starts (None: it is not inside). The whole piece is then checked with one query for each `n`.
    /// Returns (offset, key) of the pieces that are new in `hits.middle`.
    fn middles(&mut self, part: &Part, docs: Vec<DocAddress>, traces: &[u64], start: &dyn Fn(u32) -> Option<u32>, hits: &mut Hits, w: &mut Work) -> Vec<(u32, u64)> {
        let mut by: BTreeMap<(u32, u32), Vec<DocAddress>> = BTreeMap::new();
        for a in docs {
            w.piece_columns += 1;
            let n = self.cols(a.segment_ord).1.first(a.doc_id).unwrap() as u32;
            if let Some(s) = start(n).filter(|_| n >= MIN_WORDS) {
                by.entry((s, n)).or_default().push(a);
            }
        }
        let mut out = Vec::new();
        for ((s, n), docs) in by {
            let ok: HashSet<DocAddress> = self.within(&self.from_terms(part, s, n, true), traces, w).into_iter().collect();
            let docs: Vec<DocAddress> = docs.into_iter().filter(|a| ok.contains(a)).collect();
            for key in self.keys(docs, w) {
                if !hits.middle.iter().any(|m| (m.0, m.1) == (s, key)) {
                    hits.middle.push((s, key, n));
                    out.push((s, key));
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
    for &(k, a) in &th.left {
        for (ri, &(first, count)) in runs.iter().enumerate() {
            if a < first || a >= first + count {
                continue;
            }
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
    pub f: F,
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
        // The time range of each segment, from the header of its time column.
        let times = if self.mode.window {
            s.segment_readers().iter().map(|r| r.fast_fields().i64("started_at").map(|c| (c.min_value(), c.max_value()))).collect::<tantivy::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        Ok(Box::new(JoinWeight { q: self.clone(), s, times, memo: Mutex::new(HashMap::new()) }))
    }
}

/// What step 1 found in a set of segments.
struct Found {
    hits: Hits,
    /// trace -> its hits; without the traces that have no piece that can start a match.
    by: OnceLock<HashMap<u64, TraceHits>>,
    /// The lists "piece -> spans": of the pieces with the part inside (every span of them is an answer), and of
    /// the pieces that end with the start of the part (their spans are then tested).
    sure: Option<Box<dyn Weight>>,
    maybe: Option<Box<dyn Weight>>,
    join: Join,
}

impl Found {
    fn by(&self) -> &HashMap<u64, TraceHits> {
        self.by.get_or_init(|| {
            let mut by: HashMap<u64, TraceHits> = HashMap::new();
            let h = &self.hits;
            h.inside.iter().for_each(|k| by.entry(trace_of(*k)).or_default().inside.push(ord_of(*k)));
            h.left.iter().for_each(|(k, key)| by.entry(trace_of(*key)).or_default().left.push((*k, ord_of(*key))));
            for (k, key) in &h.right {
                by.entry(trace_of(*key)).or_default().right.insert((*k, ord_of(*key)));
            }
            for (s, key, n) in &h.middle {
                by.entry(trace_of(*key)).or_default().middle.insert((*s, ord_of(*key)), *n);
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
    times: Vec<(i64, i64)>,
    memo: Mutex<HashMap<Vec<SegmentOrdinal>, Arc<Found>>>,
}

/// Span documents in the order of their numbers.
struct Docs {
    docs: Vec<DocId>,
    at: usize,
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
    /// The segments that can hold a piece of a span of segment `ord`: a span uses pieces of its own hour only
    /// (rule S1), and a piece holds the start of its hour.
    fn window(&self, ord: SegmentOrdinal) -> Vec<SegmentOrdinal> {
        if !self.q.mode.window {
            return (0..self.s.segment_readers().len() as SegmentOrdinal).collect();
        }
        let (lo, hi) = self.times[ord as usize];
        let lo = if plant("window-without-the-hour") { lo } else { lo.div_euclid(HOUR_MS) * HOUR_MS };
        (0..self.times.len()).filter(|i| self.times[*i].0 <= hi && self.times[*i].1 >= lo).map(|i| i as SegmentOrdinal).collect()
    }

    fn found(&self, ord: SegmentOrdinal, w: &mut Work) -> tantivy::Result<Arc<Found>> {
        let segs = self.window(ord);
        if let Some(f) = self.memo.lock().unwrap().get(&segs) {
            return Ok(f.clone());
        }
        let (f, mode) = (&self.q.f, self.q.mode);
        let hits = Step1 { s: &self.s, f, mode, segs: &segs, counting: self.q.stats.is_some(), cols: HashMap::new() }.run(&self.q.part, w);
        let pieces = (hits.inside.len() + hits.left.len()) as u64;
        let join = match mode.join {
            Join::Auto if pieces == 0 => Join::Piece,
            Join::Auto => {
                // Scan when the pieces are many against the spans. The spans of a segment: the list of the type.
                let docs: u64 = segs.iter().map(|o| self.s.segment_reader(*o).max_doc() as u64).sum();
                let many = pieces * mode.scan_over;
                if many > docs || (many * 64 > docs && many > self.spans(&segs, w)?) {
                    Join::Scan
                } else {
                    Join::Piece
                }
            }
            j => j,
        };
        let (mut sure, mut maybe) = (None, None);
        if join == Join::Piece {
            let es = EnableScoring::disabled_from_searcher(&self.s);
            let set = |keys: Vec<u64>| -> tantivy::Result<Option<Box<dyn Weight>>> {
                if keys.is_empty() {
                    return Ok(None);
                }
                TermSetQuery::new(keys.into_iter().map(|k| Term::from_field_u64(f.r_piece, k))).weight(es).map(Some)
            };
            sure = set(hits.inside.clone())?;
            if !hits.left.is_empty() {
                let inside: HashSet<u64> = hits.inside.iter().copied().collect();
                maybe = set(hits.left.iter().map(|x| x.1).filter(|k| !inside.contains(k)).collect())?;
            }
        }
        let found = Arc::new(Found { hits, by: OnceLock::new(), sure, maybe, join });
        self.memo.lock().unwrap().insert(segs, found.clone());
        Ok(found)
    }

    /// The spans of these segments.
    fn spans(&self, segs: &[SegmentOrdinal], w: &mut Work) -> tantivy::Result<u64> {
        let all = Term::from_field_u64(self.q.f.doc_type, 0);
        let mut n = 0;
        for o in segs {
            w.lookups += 1;
            n += self.s.segment_reader(*o).inverted_index(self.q.f.doc_type)?.doc_freq(&all)? as u64;
        }
        Ok(n)
    }

    /// Do the recipes of span `doc` hold what step 1 found in its trace?
    fn test(&self, cols: &[Column<u64>; 2], doc: DocId, th: &TraceHits, runs: &mut Vec<(u32, u32)>, w: &mut Work) -> bool {
        let (bits, lazy) = (self.q.f.run_bits, self.q.mode.lazy);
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
            if self.q.stats.is_some() {
                all.extend(runs.iter().copied());
            }
        }
        if self.q.stats.is_some() && !lazy && th.left.is_empty() {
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
        } else if self.q.stats.is_some() && !lazy {
            w.sorted_sim += all.len() as u64; // a border needs the order of the pieces: the recipe as it is
        }
        hit
    }

    fn step2(&self, ord: SegmentOrdinal, reader: &SegmentReader, found: &Found, boost: Score, w: &mut Work) -> tantivy::Result<Box<dyn Scorer>> {
        let (f, mode) = (&self.q.f, self.q.mode);
        let counting = self.q.stats.is_some();
        let ff = reader.fast_fields();
        let recipes = || -> tantivy::Result<[Column<u64>; 2]> { Ok([ff.u64("r_in")?, ff.u64("r_out")?]) };
        let mut runs: Vec<(u32, u32)> = Vec::new();
        let mut out: Vec<DocId> = Vec::new();
        match found.join {
            Join::Piece => {
                let by = (counting || found.maybe.is_some()).then(|| found.by());
                if counting {
                    // One look-up for each piece term in each segment that can hold its trace.
                    let trace_num = ff.u64("trace_num")?;
                    let (lo, hi) = (trace_num.min_value(), trace_num.max_value());
                    let inv = reader.inverted_index(f.r_piece)?;
                    let keys: BTreeSet<u64> = found.hits.inside.iter().copied().chain(found.hits.left.iter().map(|x| x.1)).collect();
                    for key in keys.into_iter().filter(|k| (lo..=hi).contains(&trace_of(*k))) {
                        (w.piece_terms, w.lookups) = (w.piece_terms + 1, w.lookups + 1);
                        if let Some(info) = inv.get_term_info(&Term::from_field_u64(f.r_piece, key))? {
                            w.piece_term_entries += info.doc_freq as u64;
                            if by.unwrap().get(&trace_of(key)).is_some_and(|th| th.inside.len() == 1 && th.left.is_empty()) {
                                w.count_skips += info.doc_freq as u64;
                            }
                        }
                    }
                }
                let Some(maybe) = &found.maybe else {
                    // A word: the spans of the lists are the answer.
                    return match &found.sure {
                        Some(sure) => sure.scorer(reader, boost),
                        None => Ok(Box::new(EmptyScorer)),
                    };
                };
                // A phrase with a border: the spans that have a piece that ends with its start are tested.
                let (by, cols, trace_num) = (by.unwrap(), recipes()?, ff.u64("trace_num")?);
                let mut sure: Vec<DocId> = Vec::new();
                if let Some(weight) = &found.sure {
                    weight.for_each_no_score(reader, &mut |docs| sure.extend_from_slice(docs))?;
                }
                let mut cand = maybe.scorer(reader, boost)?;
                while cand.doc() != TERMINATED {
                    let doc = cand.doc();
                    if sure.binary_search(&doc).is_err() {
                        w.scan_values += 1;
                        let th = trace_num.first(doc).and_then(|t| by.get(&t));
                        if plant("piece-join-no-test") || th.is_some_and(|th| self.test(&cols, doc, th, &mut runs, w)) {
                            out.push(doc);
                        }
                    }
                    cand.advance();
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
                let by = found.by();
                if by.is_empty() {
                    return Ok(Box::new(EmptyScorer));
                }
                let (cols, trace_num) = (recipes()?, ff.u64("trace_num")?);
                w.lookups += 1;
                let Some(mut p) = reader.inverted_index(f.doc_type)?.read_postings(&Term::from_field_u64(f.doc_type, 0), IndexRecordOption::Basic)? else {
                    return Ok(Box::new(EmptyScorer));
                };
                while p.doc() != TERMINATED {
                    (w.scan_entries, w.scan_values) = (w.scan_entries + 1, w.scan_values + 1);
                    if let Some(th) = trace_num.first(p.doc()).and_then(|t| by.get(&t)) {
                        if self.test(&cols, p.doc(), th, &mut runs, w) {
                            out.push(p.doc());
                        }
                    }
                    p.advance();
                }
            }
            Join::Auto => unreachable!("`found` has chosen"),
        }
        let _ = ord;
        Ok(Box::new(ConstScorer::new(Docs { docs: out, at: 0 }, boost)))
    }
}

impl Weight for JoinWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let ord = self.s.segment_readers().iter().position(|r| r.segment_id() == reader.segment_id()).expect("a segment of the searcher") as SegmentOrdinal;
        let mut w = Work::default();
        let found = self.found(ord, &mut w)?;
        w.step2_segments += 1;
        let scorer = self.step2(ord, reader, &found, boost, &mut w);
        if let Some(stats) = &self.q.stats {
            let mut all = stats.lock().unwrap();
            if w.pieces_found > 0 || w.queries > 0 {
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
        th.left.push((2, 5));
        th.middle.insert((2, 9), 8);
        th.right.insert((10, 5));
        assert!(holds(&[(4, 2), (9, 1), (5, 2)], &th));
        assert!(!holds(&[(4, 2), (9, 1), (6, 1)], &th));
        assert!(!holds(&[(4, 2), (5, 2)], &th));
        th.inside = vec![7];
        assert!(th.has_inside(6, 2) && !th.has_inside(8, 3) && !th.has_inside(5, 2));
        assert_eq!((trace_of(key(77, 5)), ord_of(key(77, 5))), (77, 5));
    }
}
