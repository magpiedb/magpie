//! The search of a text with a pointer, for one part of a text condition on one text field, and the test-only list
//! of what the index says about the pieces of each span (ANU-72 build step 3; docs/DESIGN-PIECES.md 6.6, 6.7 and
//! 12.1). Both read the index as it is.
//!
//! `Store::build` wraps today's query of each part on `input` and on `output` in a `Scan`, always. For each segment
//! (`ScanWeight::answer`):
//! - a segment with no recipe in the field is answered by today's query alone, by every way Tantivy asks a weight
//!   (`count`, `for_each_no_score`, ...): a store with no pieces searches as before;
//! - else the word limit is counted first (gate 5, below), then the fast prefix (pfast.rs) and the fast search
//!   (fast.rs, gate 4) answer when they can;
//! - when none of them answers, THE SCAN answers the candidates and today's query the other spans. The scan is the
//!   streaming scan (scan_stream.rs, gate 6): each text is read as a stream under the byte lease of the store
//!   (`ScanState::stream`, 64 MiB), one run of texts at a time under the scan lock of the store
//!   (`ScanState::turn`). The product has no other scan. (The scan of whole texts in a small index that this file
//!   had until gate 6 is `scan_reference.rs` now: the reference of the tests, in no build of the product.)
//!
//! A candidate: a live span with a POINTER in the field (a recipe that is not its own run). With the test switch
//! `testing::SCAN_SEARCH` on: every live span with a cut text in the field (own pieces or a recipe; change 3b-2:
//! only a text with a pointer has a recipe), and neither fast search is asked.
//!
//! The word limit of `contains` and `prefix` of several pieces (`contains::MAX_WORDS`) is counted for each segment
//! and text field on the words of its WHOLE texts: the own word list and the words field W (`expand::walk`,
//! gate 5, D320 to D324). It is asked first, where Tantivy asks today's query (`answer`), before the fast search,
//! today's query and the scan: a refusal reads no stored text, and a legal count leaves no way for today's query on
//! the own words to be over the limit. So the store refuses where a store with pieces off and the same segments
//! refuses, and only there.

use std::sync::{Arc, OnceLock};

use tantivy::postings::Postings as _;
use tantivy::query::{BitSetDocSet, ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, RegexPhraseQuery, Scorer, Weight};
use tantivy::schema::{IndexRecordOption, Value as _};
use tantivy::{BitSet, DocId, DocSet, Searcher, SeekDangerResult, SegmentReader, TantivyDocument, TERMINATED};

use crate::owners::{Owners, Texts, CALL_CACHE};
use crate::span::{f, Fields};
use crate::store::{testing, ScanState};
use crate::{cut, Result, Store};

/// See the module doc. `today`: today's query of one part of a text condition on the input (`which` 0) or the
/// output (1).
pub(crate) struct Scan {
    pub today: Box<dyn Query>,
    pub which: usize,
    pub fields: Fields,
    /// Of the store: the scan lock, the byte lease of the scan, and the counts of what the scan read.
    pub state: Arc<ScanState>,
    /// The test switch `testing::SCAN_SEARCH` when the query was built: every cut text (own pieces or a recipe) is a
    /// candidate.
    pub every: bool,
    /// The part for the fast search (fast.rs, gate 4). None: a `contains` or `prefix` of several words, which the
    /// scan answers when the fast prefix does not.
    pub fast: Option<Arc<crate::fast::Part>>,
    /// A `contains` or `prefix` of several pieces: its requirements (the word limit, the kept words: expand.rs).
    pub pattern: Option<Arc<crate::expand::Pattern>>,
    /// The cells of that text part in this call (pfast.rs): the count and the one match pass of each segment and text
    /// field, shared by the searches of both text fields.
    pub cells: Option<Arc<crate::pfast::Cells>>,
    /// The time range of the filter level that holds this text part (`from <= started_at < to`). The level asks for
    /// it too, so a span outside it is no answer of the level: D tests only the candidates inside it (D455).
    pub range: (Option<i64>, Option<i64>),
    /// The call (its search budget holds the kept words).
    pub ask: Arc<crate::fast::Ask>,
    /// The requirements of the part for the streaming scan (scan_stream.rs, gate 6): what scans the candidates.
    pub needs: Arc<crate::scan_stream::Needs>,
}

impl Clone for Scan {
    fn clone(&self) -> Scan {
        Scan {
            today: self.today.box_clone(),
            which: self.which,
            fields: self.fields,
            state: self.state.clone(),
            every: self.every,
            fast: self.fast.clone(),
            pattern: self.pattern.clone(),
            cells: self.cells.clone(),
            range: self.range,
            ask: self.ask.clone(),
            needs: self.needs.clone(),
        }
    }
}

impl std::fmt::Debug for Scan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Scan({}, {:?})", ["input", "output"][self.which], self.today)
    }
}

impl Query for Scan {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(ScanWeight {
            // The fast search, but with the test switch of the scan. Made at the first segment that has a recipe in
            // the field: a store with no pieces makes none of it.
            fast: self.fast.clone().filter(|_| !self.every),
            fast_weight: OnceLock::new(),
            today: self.today.weight(scoring)?,
            pattern: self.pattern.clone(),
            cells: self.cells.clone(),
            range: self.range,
            ask: self.ask.clone(),
            which: self.which,
            fields: self.fields,
            // The owners of a text are looked for in the segments of the searcher that the query runs on.
            searcher: scoring.searcher().cloned(),
            state: self.state.clone(),
            every: self.every,
            part: crate::scan_stream::Part { needs: self.needs.clone(), which: self.which, fields: self.fields, searcher: scoring.searcher().cloned(), state: self.state.clone(), every: self.every, ws: self.state.stream.clone() },
        }))
    }
}

struct ScanWeight {
    fast: Option<Arc<crate::fast::Part>>,
    fast_weight: OnceLock<crate::fast::FastWeight>,
    today: Box<dyn Weight>,
    /// A `contains` or `prefix` of several pieces: its requirements (`expand::walk`). Only it has the word limit.
    pattern: Option<Arc<crate::expand::Pattern>>,
    cells: Option<Arc<crate::pfast::Cells>>,
    range: (Option<i64>, Option<i64>),
    ask: Arc<crate::fast::Ask>,
    which: usize,
    fields: Fields,
    searcher: Option<Searcher>,
    state: Arc<ScanState>,
    every: bool,
    /// The streaming scan of this part and field (gate 6): the scan of the product.
    part: crate::scan_stream::Part,
}

/// The answer of one segment (`ScanWeight::answer`).
enum Answer {
    /// Today's query answers the segment, in every way Tantivy asks a weight: no span has a recipe in the field.
    Today,
    /// An answer that is made: of the fast search, of the fast prefix, of the kept words, or no span.
    Made(Box<dyn Scorer>),
    /// The streaming scan answers the candidates (from this first one on), and this scorer of today's answer the
    /// other spans. No text is read yet.
    Scan(crate::scan_stream::Cands, DocId, Box<dyn Scorer>),
}

/// Gate 5's answer of a segment (a bit set) with the lease of its bytes: counted while the scorer lives.
struct Kept {
    docs: ConstScorer<BitSetDocSet>,
    _lease: crate::fast::Lease,
}

impl DocSet for Kept {
    fn advance(&mut self) -> DocId {
        self.docs.advance()
    }

    fn seek(&mut self, target: DocId) -> DocId {
        self.docs.seek(target)
    }

    fn doc(&self) -> DocId {
        self.docs.doc()
    }

    fn size_hint(&self) -> u32 {
        self.docs.size_hint()
    }
}

impl Scorer for Kept {
    fn score(&mut self) -> tantivy::Score {
        self.docs.score()
    }
}

/// `testing::IN_GATE5` on this thread while it lives.
struct Gate5;

impl Gate5 {
    fn on() -> Gate5 {
        testing::IN_GATE5.with(|c| c.set(true));
        Gate5
    }
}

impl Drop for Gate5 {
    fn drop(&mut self) {
        testing::IN_GATE5.with(|c| c.set(false));
    }
}

impl ScanWeight {
    /// The fast search of this weight, made when a segment first needs it. None: a part with no fast search, the
    /// test switch of the scan, or no searcher (a query of a delete).
    fn fast(&self) -> tantivy::Result<Option<&crate::fast::FastWeight>> {
        let (Some(part), Some(searcher)) = (&self.fast, &self.searcher) else { return Ok(None) };
        if let Some(w) = self.fast_weight.get() {
            return Ok(Some(w));
        }
        let mut w = crate::fast::FastWeight::new(part.clone(), self.which, self.fields, searcher.clone(), self.state.clone())?;
        w.range = self.range;
        Ok(Some(self.fast_weight.get_or_init(|| w)))
    }

    /// A span of the segment has a recipe in the field: a text with a pointer (or, with the test switch, the scan
    /// looks for every cut text). With none, today's query answers the segment and nothing else is made. The whole
    /// answer is free work (a free tank: the check is always known; `true`, the safe side, if it ever is not).
    fn recipes(&self, seg: &SegmentReader) -> tantivy::Result<bool> {
        Ok(self.every || crate::fast::has_recipe(&self.state.reader, seg, self.which, &mut crate::prim::Tank::free())?.unwrap_or(true))
    }

    /// A scorer of gate 5's answer of a segment with the lease of its bit set, counted while the scorer lives (the
    /// review of 7c048d4, lead 3). `testing::fast_hold` waits here once it is made, before its answers are read.
    fn kept(&self, docs: BitSet, lease: crate::fast::Lease, boost: tantivy::Score) -> Box<dyn Scorer> {
        let out = Box::new(Kept { docs: ConstScorer::new(BitSetDocSet::from(docs), boost), _lease: lease });
        crate::fast::hold(&self.state.reader);
        out
    }

    /// Today's query, for a segment it answers. A `contains` or `prefix` of several pieces walks the own word list
    /// there, once for each requirement (at most): counted (`testing::walks`).
    fn today(&self) -> &dyn Weight {
        if let Some(p) = &self.pattern {
            self.state.walks.add(crate::expand::TODAY, p.regexes.len() as u64);
        }
        &*self.today
    }

    /// The answer of a segment. A segment with a recipe in the field is answered by the fast search; when that has
    /// no room, or for a `contains` or `prefix` of several words that the fast search of pfast.rs does not answer,
    /// by the streaming scan of its candidates. A segment with no recipe in the field has no W there (the writer
    /// gives W only to a text with a pointer, and a pointer comes with a recipe; a dead document keeps its column
    /// values until a merge drops both): its own word list is the whole one, and today's query counts the limit as
    /// it is.
    fn answer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Answer> {
        let several = self.pattern.as_ref().zip(self.cells.as_ref());
        let recipe = self.recipes(seg)?;
        // The other text field is asked next, for the same segment: the word lists of both with one read.
        crate::fast::open_lists(seg, &self.fields, true, recipe)?;
        if !recipe {
            // A field with no recipe in which spans OWN pieces (a store with pieces: the answers of a chat own what
            // the next inputs point to) is an owner field of B: its own text is matched once in the call, by its
            // cell (pfast.rs), and answered from it here: the same documents and the same refusal as today's query
            // gives (its words are its own list: it has no W), with no second walk of its word list. Any other
            // field with no recipe (every field of a store with no pieces) is today's, as before.
            let owner = match several {
                Some((p, _)) if p.len <= crate::pfast::MOST && self.searcher.is_some() => crate::fast::owns_pieces(&self.state.reader, seg, self.which, &mut crate::prim::Tank::free())?.unwrap_or(false),
                _ => false,
            };
            if !owner {
                return Ok(Answer::Today);
            }
        }
        // The word limit of several pieces, on the whole text of the field (own words and W), FIRST: before the fast
        // search, today's query and the scan, here where the query asks this text of this segment (gate 5, D320).
        // Legal: the own words cannot be over it. No word for a requirement: no span of the field matches. The count
        // keeps the own words it meets (D323), and the cell of the field (pfast.rs) matches the own text with them
        // once for the call: today's answer of the own text comes from it, with no second walk of the word list.
        let mut own = None;
        if let Some((p, cells)) = several {
            // `testing::IN_GATE5`: what this thread allocates now is gate 5's (the count, the match pass, the fast
            // search), for the allocator test; set back when the block ends, also on an early return.
            let _gate5 = Gate5::on();
            let budget = crate::expand::Budget { state: &self.state.reader, ask: &self.ask };
            let ctx = crate::pfast::Ctx { fs: &self.fields, searcher: self.searcher.as_ref(), state: &self.state.reader, ask: &self.ask, walks: &self.state.walks, every: self.every };
            let cell = cells.cell(&ctx, p, seg, self.which)?;
            match &cell.verdict {
                crate::pfast::Verdict::Refused(m) => return Err(tantivy::TantivyError::InvalidArgument(m.clone())),
                crate::pfast::Verdict::Empty => return Ok(Answer::Made(Box::new(EmptyScorer))),
                crate::pfast::Verdict::Legal => {}
            }
            if !recipe {
                // An owner field with no recipe: its cell's A is its whole answer; with no room, today's query.
                if let Some(docs) = &cell.docs {
                    let mut lease = budget.lease();
                    if budget.grow(&mut lease, crate::expand::bitset_bytes(seg.max_doc())) {
                        self.state.walks.add(crate::expand::FROM_CELL, 1);
                        return Ok(Answer::Made(self.kept(docs.clone(), lease, boost)));
                    }
                }
                return Ok(Answer::Today);
            }
            // At most 9 positions: A, B and C answer the field (pfast.rs, D325 and gate 5 step 3).
            let fast = p.len <= crate::pfast::MOST && !self.every;
            if fast {
                if let Some((found, lease)) = cells.answer(&ctx, p, seg, self.which, &cell)? {
                    self.state.walks.add(crate::expand::FAST, 1);
                    return Ok(Answer::Made(self.kept(found, lease, boost)));
                }
                self.state.walks.add(crate::expand::FELL_BACK, 1);
            }
            // The scan answers the candidates; the own text comes from the cell when it has it.
            if let Some(docs) = &cell.docs {
                let mut lease = budget.lease();
                if budget.grow(&mut lease, crate::expand::bitset_bytes(seg.max_doc())) {
                    self.state.walks.add(crate::expand::ANSWERED, 1);
                    own = Some((docs.clone(), lease));
                }
            }
        }
        if !self.every {
            match self.fast()? {
                Some(fast) => {
                    if let Some(s) = fast.answer(seg, boost)? {
                        return Ok(Answer::Made(s));
                    }
                }
                None => self.state.reader.count(crate::fast::SCAN_SEVERAL, 1),
            }
        }
        // The streaming scan (scan_stream.rs): the candidates are asked from the columns, and each text is read as
        // a stream under the byte lease of the store when the answer is walked. Today's answer first, for the spans
        // that are no candidates (the word limit was asked above): from the kept words of the count when it has
        // them, else today's query, which refuses before a text is read.
        match (self.part.first(seg)?, own) {
            (None, Some((own, lease))) => Ok(Answer::Made(self.kept(own, lease, boost))),
            (None, None) => Ok(Answer::Today),
            (Some((candidates, first)), own) => {
                let today: Box<dyn Scorer> = match own {
                    Some((own, lease)) => Box::new(Kept { docs: ConstScorer::new(BitSetDocSet::from(own), boost), _lease: lease }),
                    None => self.today().scorer(seg, boost)?,
                };
                Ok(Answer::Scan(candidates, first, today))
            }
        }
    }

    /// The answer of a segment as a scorer (None: today's query answers it). A scorer cannot fail while it is
    /// walked, so the scan runs here, and the scorer keeps the candidates that matched in the workspace of the scan.
    fn made(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Option<Box<dyn Scorer>>> {
        Ok(match self.answer(seg, boost)? {
            Answer::Today => None,
            Answer::Made(s) => Some(s),
            Answer::Scan(candidates, first, today) => Some(self.part.scorer(seg, candidates, first, today, boost)?),
        })
    }
}

impl Weight for ScanWeight {
    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        match self.made(seg, boost)? {
            None => self.today().scorer(seg, boost),
            Some(s) => Ok(s),
        }
    }

    // A segment with no candidate is today's in every way Tantivy asks it (a count of a word can then be the length
    // of its list, a collect can read blocks): a store with no pieces searches as before. A segment that the scan
    // answers is walked with no list of its answer where Tantivy asks no scorer (`count`, the three `for_each`):
    // the matches go to the caller as the texts are read (`scan_stream::Part`).

    fn scorer_danger(&self, seg: &SegmentReader, target: DocId, boost: tantivy::Score) -> tantivy::Result<(SeekDangerResult, Box<dyn Scorer>)> {
        let Some(mut scorer) = self.made(seg, boost)? else { return self.today().scorer_danger(seg, target, boost) };
        let doc = scorer.doc();
        let found = match doc.cmp(&target) {
            std::cmp::Ordering::Less => scorer.seek_danger(target),
            std::cmp::Ordering::Equal => SeekDangerResult::Found,
            std::cmp::Ordering::Greater => SeekDangerResult::SeekLowerBound(doc),
        };
        Ok((found, scorer))
    }

    fn count(&self, seg: &SegmentReader) -> tantivy::Result<u32> {
        match self.answer(seg, 1.0)? {
            Answer::Today => self.today().count(seg),
            Answer::Made(mut scorer) => Ok(match seg.alive_bitset() {
                Some(alive) => scorer.count(alive),
                None => scorer.count_including_deleted(),
            }),
            Answer::Scan(candidates, first, today) => self.part.count(seg, &candidates, first, today),
        }
    }

    fn for_each(&self, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score)) -> tantivy::Result<()> {
        match self.answer(seg, 1.0)? {
            Answer::Today => self.today().for_each(seg, callback),
            Answer::Made(mut scorer) => {
                let mut doc = scorer.doc();
                while doc != TERMINATED {
                    callback(doc, scorer.score());
                    doc = scorer.advance();
                }
                Ok(())
            }
            Answer::Scan(candidates, first, today) => self.part.for_each(seg, &candidates, first, today, callback),
        }
    }

    fn for_each_no_score(&self, seg: &SegmentReader, callback: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        match self.answer(seg, 1.0)? {
            Answer::Today => self.today().for_each_no_score(seg, callback),
            Answer::Made(mut scorer) => {
                let mut docs = Vec::new();
                let mut doc = scorer.doc();
                while doc != TERMINATED {
                    docs.push(doc);
                    doc = scorer.advance();
                }
                docs.chunks(tantivy::COLLECT_BLOCK_BUFFER_LEN).for_each(|chunk| callback(chunk));
                Ok(())
            }
            Answer::Scan(candidates, first, today) => self.part.for_each_no_score(seg, &candidates, first, today, callback),
        }
    }

    fn for_each_pruning(&self, threshold: tantivy::Score, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score) -> tantivy::Score) -> tantivy::Result<()> {
        match self.answer(seg, 1.0)? {
            Answer::Today => self.today().for_each_pruning(threshold, seg, callback),
            Answer::Made(mut scorer) => {
                let mut threshold = threshold;
                let mut doc = scorer.doc();
                while doc != TERMINATED {
                    let score = scorer.score();
                    if score > threshold {
                        threshold = callback(doc, score);
                    }
                    doc = scorer.advance();
                }
                Ok(())
            }
            Answer::Scan(candidates, first, today) => self.part.for_each_pruning(threshold, seg, &candidates, first, today, callback),
        }
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.scorer(seg, 1.0)?.seek(doc) == doc {
            true => Ok(Explanation::new("the search of a text with pieces", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}

/// The cost of the word limit of a `contains` or `prefix` of several pieces on a store (gate 5 step 1, F81; for
/// `tests/limit.rs` `validator_cost`, never for an answer): `expand::walk` for every segment and text field of
/// the store's searcher that has a recipe in the field (where a query that reaches the field asks it). [fields
/// asked, legal, empty, refused, the nanoseconds of the calls of `walk` alone].
pub fn limit_cost(store: &Store, text: &crate::Text) -> Result<[u64; 5]> {
    let (t, inside) = match text {
        crate::Text::Contains(t) => (t, true),
        crate::Text::Prefix(t) => (t, false),
        _ => return Err(crate::Error::InvalidQuery("limit_cost: a `contains` or a `prefix`".into())),
    };
    let words = crate::query::tokenize(t);
    let q = crate::contains::query(store.fields.input, &words, inside, crate::contains::MAX_WORDS)?;
    let Some(q) = q.downcast_ref::<RegexPhraseQuery>() else { return Ok([0; 5]) };
    let p = crate::expand::Pattern::new(&words, inside, q, crate::contains::MAX_WORDS)?;
    let mut out = [0u64; 5];
    for seg in store.searcher().segment_readers() {
        for which in 0..2 {
            if !crate::fast::has_recipe(&store.scan.reader, seg, which, &mut crate::prim::Tank::free())?.unwrap_or(true) {
                continue;
            }
            let (own, w) = (seg.inverted_index([store.fields.input, store.fields.output][which])?, seg.inverted_index(store.fields.w[which])?);
            let started = std::time::Instant::now();
            let got = crate::expand::walk(&p, &own, &w, None, None, None, &store.scan.walks);
            out[4] += started.elapsed().as_nanos() as u64;
            out[0] += 1;
            out[match got {
                Ok(crate::expand::Walk::Legal(_)) => 1,
                Ok(crate::expand::Walk::Empty) => 2,
                Err(_) => 3,
            }] += 1;
        }
    }
    Ok(out)
}

/// What the span index says about one text (the input or the output) of a live span.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextPieces {
    /// The numbers of the span's own pieces, in order (`p_in`).
    pub own: Vec<u64>,
    /// For each own piece: the position after its last one, and if a gap follows it (`o_in`).
    pub ends: Vec<(u64, bool)>,
    /// `r_in` has a value. (From gate 3 on: only when the text has a pointer.)
    pub has_recipe: bool,
    /// The numbers of all pieces of the text, in order: `r_in` when it has a value, else the own numbers.
    pub recipe: Vec<u64>,
    /// The slots of `x_in` that hold a word (a slot is `cut::SLOT_POSITIONS` positions), in order.
    pub stitches: Vec<u32>,
    /// The words of `w_in`, sorted.
    pub words: Vec<String>,
    /// `pv_in`.
    pub preview: Option<String>,
    /// The values of the text field in the stored document: their lengths in bytes (0: a gap).
    pub values: Vec<usize>,
    /// The values that are not empty (the own pieces, in order): their texts.
    pub own_texts: Vec<String>,
    /// The end bytes (`r_in_end`).
    pub end: String,
}

/// What the span index says about the pieces of one live span.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpanPieces {
    pub trace_id: String,
    pub span_id: String,
    pub started_at: i64,
    /// The pieces that the span points to: the terms of `r_piece`, sorted.
    pub pointers: Vec<u64>,
    /// The input, the output.
    pub texts: [TextPieces; 2],
}

/// For every live span of the last commit: what its document says about pieces (`testing::pieces_of`). Made by
/// reading the index (columns, word lists with their span lists and positions, stored documents), never from the
/// memory of the writer: the tests of the invariants of pieces (docs/DESIGN-PIECES.md 1.5) read the store with
/// it. In the order of the segments and their documents. It reads every stored document: for tests only.
pub fn pieces_of(store: &Store) -> Result<Vec<SpanPieces>> {
    pieces_in(&store.searcher(), &store.fields)
}

fn pieces_in(searcher: &tantivy::Searcher, fs: &Fields) -> Result<Vec<SpanPieces>> {
    let mut out = Vec::new();
    for seg in searcher.segment_readers() {
        let at = out.len();
        let alive = seg.alive_bitset();
        // The place in `out` of each live document.
        let mut place = vec![usize::MAX; seg.max_doc() as usize];
        let stored = seg.get_store_reader(1)?;
        let columns = f::PIECE_COLUMNS.map(|name| seg.fast_fields().u64(name));
        let [p_in, p_out, o_in, o_out, r_in, r_out] = columns;
        let (p, o, r) = ([p_in?, p_out?], [o_in?, o_out?], [r_in?, r_out?]);
        for doc in (0..seg.max_doc()).filter(|doc| alive.is_none_or(|a| a.is_alive(*doc))) {
            let d: TantivyDocument = stored.get(doc)?;
            let text = |field| d.get_first(field).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let mut span = SpanPieces { trace_id: text(fs.trace_id), span_id: text(fs.span_id), started_at: d.get_first(fs.started_at).and_then(|v| v.as_i64()).unwrap_or_default(), ..Default::default() };
            for (which, t) in span.texts.iter_mut().enumerate() {
                t.own = p[which].values_for_doc(doc).flat_map(cut::run_of).collect();
                t.ends = o[which].values_for_doc(doc).map(|v| (v >> 1, v & 1 == 1)).collect();
                t.recipe = r[which].values_for_doc(doc).flat_map(cut::run_of).collect();
                t.has_recipe = !t.recipe.is_empty();
                if !t.has_recipe {
                    t.recipe = t.own.clone();
                }
                t.preview = d.get_first(fs.pv[which]).and_then(|v| v.as_str()).map(str::to_string);
                t.values = d.get_all([fs.input, fs.output][which]).filter_map(|v| v.as_str()).map(str::len).collect();
                t.own_texts = d.get_all([fs.input, fs.output][which]).filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_string).collect();
                t.end = text(fs.r_end[which]);
            }
            place[doc as usize] = out.len();
            out.push(span);
        }
        // Every word of a field with the documents that have it (and the positions, when `positions`).
        let mut walk = |field, positions: bool, put: &mut dyn FnMut(&mut SpanPieces, &[u8], &[u32])| -> Result<()> {
            let inv = seg.inverted_index(field)?;
            let mut terms = inv.terms().stream()?;
            let mut at_positions = Vec::new();
            while terms.advance() {
                let option = if positions { IndexRecordOption::WithFreqsAndPositions } else { IndexRecordOption::Basic };
                let mut list = inv.read_postings_from_terminfo(terms.value(), option)?;
                while list.doc() != TERMINATED {
                    if positions {
                        list.positions(&mut at_positions);
                    }
                    if let Some(span) = out.get_mut(place[list.doc() as usize]) {
                        put(span, terms.key(), &at_positions);
                    }
                    list.advance();
                }
            }
            Ok(())
        };
        walk(fs.r_piece, false, &mut |span, key, _| span.pointers.extend(<[u8; 8]>::try_from(key).ok().map(u64::from_be_bytes)))?;
        for which in 0..2 {
            walk(fs.w[which], false, &mut |span, key, _| span.texts[which].words.push(String::from_utf8_lossy(key).into_owned()))?;
            walk(fs.x[which], true, &mut |span, _, positions| span.texts[which].stitches.extend(positions.iter().map(|p| p / cut::SLOT_POSITIONS)))?;
        }
        for span in &mut out[at..] {
            span.pointers.sort_unstable();
            for t in &mut span.texts {
                t.words.sort_unstable();
                t.stitches.sort_unstable();
                t.stitches.dedup();
            }
        }
    }
    Ok(out)
}

/// One live span document of the last commit, as the index has it (`testing::documents`): what is stored, what
/// the columns say, and its entries in the word lists. For the test "a rebuilt document is the document that the
/// write path makes" (docs/DESIGN-PIECES.md 3.7, and check 5 of 12.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexedSpan {
    pub trace_id: String,
    pub span_id: String,
    pub started_at: i64,
    /// The stored values in the stored order: the name of the field, and the value as Rust shows it for a debug
    /// print (it has the type: `U64(3)` is not `I64(3)`).
    pub stored: Vec<(String, String)>,
    /// Each column that has a value for the document: the name of the field, and its values in their order.
    pub columns: Vec<(String, Vec<String>)>,
    /// Each entry of the document in a word list, in the order of the schema and then of the words: the name of
    /// the field, the bytes of the word, how often the document has it, and its positions (none for a field that
    /// keeps no positions).
    pub terms: Vec<(String, Vec<u8>, u32, Vec<u32>)>,
    /// A text of the document has a pointer (change 3b-2): `stored` has its two texts WHOLE, put together from their
    /// owners (owners.rs); its words of `input` and `output` in the index are those of its own pieces only.
    pub pointed: bool,
}

/// Every live span document of the last commit, in the order of the segments and their documents. Made by reading
/// the index (the document store, every column, every word list of every indexed field), never from the memory
/// of the writer. It reads everything: for tests only.
pub fn documents(store: &Store) -> Result<Vec<IndexedSpan>> {
    use tantivy::schema::FieldType;
    let ((searcher, packs), fs) = (store.spans(), &store.fields);
    let schema = searcher.schema().clone();
    let text = |column: &tantivy::columnar::StrColumn, doc: DocId| -> Result<Vec<String>> {
        let mut out = Vec::new();
        for ord in column.term_ords(doc) {
            let mut value = String::new();
            column.ord_to_str(ord, &mut value)?;
            out.push(value);
        }
        Ok(out)
    };
    let mut out = Vec::new();
    let mut texts = Texts::new(*fs, Owners::Commit(&searcher), CALL_CACHE, crate::owners::counts(), packs);
    for seg in searcher.segment_readers() {
        let (at, ff) = (out.len(), seg.fast_fields());
        let mut place = vec![usize::MAX; seg.max_doc() as usize];
        let stored = seg.get_store_reader(1)?;
        for doc in (0..seg.max_doc()).filter(|doc| !seg.is_deleted(*doc)) {
            let d: TantivyDocument = stored.get(doc)?;
            // (A packed span too: its document has no text, and `whole` takes both from its pack.)
            let pointed = texts.pointed(seg, doc)?.contains(&true);
            let d = if texts.apart(seg, doc)? { texts.whole(seg, doc, d)? } else { d };
            let one = |field| d.get_first(field).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let mut span = IndexedSpan { trace_id: one(fs.trace_id), span_id: one(fs.span_id), started_at: d.get_first(fs.started_at).and_then(|v| v.as_i64()).unwrap_or_default(), ..Default::default() };
            span.stored = d.field_values().map(|(field, value)| (schema.get_field_name(field).to_string(), format!("{:?}", tantivy::schema::OwnedValue::from(value)))).collect();
            span.pointed = pointed;
            place[doc as usize] = out.len();
            out.push(span);
        }
        for (field, entry) in schema.fields() {
            let name = entry.name();
            if entry.is_fast() {
                let live = (0..seg.max_doc()).filter(|doc| place[*doc as usize] != usize::MAX);
                let mut put = |doc: DocId, values: Vec<String>| {
                    if !values.is_empty() {
                        out[place[doc as usize]].columns.push((name.to_string(), values));
                    }
                };
                match entry.field_type() {
                    FieldType::U64(_) => {
                        let column = ff.u64(name)?;
                        live.for_each(|doc| put(doc, column.values_for_doc(doc).map(|v| v.to_string()).collect()));
                    }
                    FieldType::I64(_) => {
                        let column = ff.i64(name)?;
                        live.for_each(|doc| put(doc, column.values_for_doc(doc).map(|v| v.to_string()).collect()));
                    }
                    FieldType::F64(_) => {
                        let column = ff.f64(name)?;
                        live.for_each(|doc| put(doc, column.values_for_doc(doc).map(|v| format!("{:016x}", v.to_bits())).collect()));
                    }
                    FieldType::Bool(_) => {
                        let column = ff.bool(name)?;
                        live.for_each(|doc| put(doc, column.values_for_doc(doc).map(|v| v.to_string()).collect()));
                    }
                    FieldType::Str(_) => {
                        if let Some(column) = ff.str(name)? {
                            for doc in live {
                                put(doc, text(&column, doc)?);
                            }
                        }
                    }
                    other => return Err(crate::Error::Io(std::io::Error::other(format!("testing::documents does not read the column of {name:?} ({other:?})")))),
                }
            }
            if entry.is_indexed() {
                let inv = seg.inverted_index(field)?;
                let (mut terms, mut positions) = (inv.terms().stream()?, Vec::new());
                while terms.advance() {
                    let mut list = inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::WithFreqsAndPositions)?;
                    while list.doc() != TERMINATED {
                        list.positions(&mut positions);
                        if let Some(span) = out.get_mut(place[list.doc() as usize]) {
                            span.terms.push((name.to_string(), terms.key().to_vec(), list.term_freq(), positions.clone()));
                        }
                        list.advance();
                    }
                }
            }
        }
        debug_assert!(out[at..].iter().all(|span| !span.stored.is_empty()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use tantivy::tokenizer::{PreTokenizedString, Token};
    use tantivy::{Index, Term};

    use super::*;
    use crate::tokenizer;

    /// A value given as tokens (`add_pre_tokenized_text`) keeps its positions in a field of the store's schema
    /// (`x_in`, `x_out`): the stitches of a text are one such value, each stitch in a slot of 32 positions. And
    /// `pieces_in` reads from an index what no writer makes yet: pointers, a recipe that is not the own numbers,
    /// a gap, the words of W, the slots with a stitch, a stored preview. Documents made by hand, with the schema
    /// and the analyzer of a store. A dead document is not in the list.
    #[test]
    fn the_list_of_pieces_reads_what_the_index_has() {
        let schema = crate::span::schema();
        let fs = Fields::new(&schema).unwrap();
        let index = Index::create_in_ram(schema);
        tokenizer::register(&index);
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
        let span = |id: &str, at: i64| {
            let mut d = TantivyDocument::default();
            d.add_text(fs.trace_id, "t");
            d.add_text(fs.span_id, id);
            d.add_i64(fs.started_at, at);
            d
        };
        let slot = cut::SLOT_POSITIONS as usize;
        let tokens = |words: &[(usize, &str)]| PreTokenizedString {
            text: String::new(),
            tokens: words.iter().map(|(position, word)| Token { offset_from: 0, offset_to: 0, position: *position, text: word.to_string(), position_length: 1 }).collect(),
        };
        // A span with the own pieces 10, 11 and 12 of its input, a gap after 11 (the pieces 3 and 4 of another span
        // are there), a stitch in the slots 0 and 2, and an output of one pointer piece and nothing of its own.
        let mut d = span("pointers", 7);
        for v in ["one two ", "three ", "", "four"] {
            d.add_text(fs.input, v);
        }
        cut::runs(10..13).for_each(|run| d.add_u64(fs.p[0], run));
        [2 << 1, 3 << 1 | 1, 4 << 1].into_iter().for_each(|v| d.add_u64(fs.o[0], v));
        [10..12, 3..5, 12..13].into_iter().flat_map(cut::runs).for_each(|run| d.add_u64(fs.r[0], run));
        cut::runs(4..5).for_each(|run| d.add_u64(fs.r[1], run));
        [3, 4].into_iter().for_each(|n| d.add_u64(fs.r_piece, n));
        d.add_text(fs.w[0], "zeta eta zeta");
        d.add_text(fs.w[1], "theta");
        d.add_pre_tokenized_text(fs.x[0], tokens(&[(14, "two"), (15, "three"), (16, "seven"), (2 * slot + 15, "three"), (2 * slot + 16, "four")]));
        d.add_text(fs.pv[1], "the first characters");
        d.add_text(fs.r_end[0], " .");
        w.add_document(d).unwrap();
        // A dead document: it has a pointer and a stitch too.
        let mut d = span("dead", 8);
        d.add_u64(fs.r_piece, 99);
        d.add_pre_tokenized_text(fs.x[1], tokens(&[(5 * slot, "gone")]));
        w.add_document(d).unwrap();
        // A plain span, and a second span with a stitch: the positions of a document start at 0 again.
        let mut d = span("plain", 9);
        d.add_text(fs.output, "a text that is not cut");
        d.add_pre_tokenized_text(fs.x[1], tokens(&[(slot + 3, "three"), (4 * slot + 31, "last")]));
        w.add_document(d).unwrap();
        w.commit().unwrap();
        w.delete_term(Term::from_field_text(fs.span_id, "dead"));
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        assert!(s.segment_readers().len() == 1 && s.segment_reader(0).num_deleted_docs() == 1);
        // The positions as they were given: (document, positions) of a word in `x_in` and in `x_out`.
        let places = |field, word: &str| {
            let mut out = Vec::new();
            let Some(mut list) = s.segment_reader(0).inverted_index(field).unwrap().read_postings(&Term::from_field_text(field, word), IndexRecordOption::WithFreqsAndPositions).unwrap() else { return out };
            while list.doc() != TERMINATED {
                let mut at = Vec::new();
                list.positions(&mut at);
                out.push((list.doc(), at));
                list.advance();
            }
            out
        };
        assert_eq!(places(fs.x[0], "three"), [(0, vec![15, 79])]);
        assert_eq!((places(fs.x[0], "two"), places(fs.x[0], "seven"), places(fs.x[0], "four")), (vec![(0, vec![14])], vec![(0, vec![16])], vec![(0, vec![80])]));
        assert_eq!((places(fs.x[1], "three"), places(fs.x[1], "last"), places(fs.x[1], "gone")), (vec![(2, vec![35])], vec![(2, vec![159])], vec![(1, vec![160])]));
        assert!(places(fs.x[0], "Three").is_empty() && places(fs.input, "three") == [(0, vec![2])]);
        let want = vec![
            SpanPieces {
                trace_id: "t".into(),
                span_id: "pointers".into(),
                started_at: 7,
                pointers: vec![3, 4],
                texts: [
                    TextPieces {
                        own: vec![10, 11, 12],
                        ends: vec![(2, false), (3, true), (4, false)],
                        has_recipe: true,
                        recipe: vec![10, 11, 3, 4, 12],
                        stitches: vec![0, 2],
                        words: vec!["eta".into(), "zeta".into()],
                        preview: None,
                        values: vec![8, 6, 0, 4],
                        own_texts: vec!["one two ".into(), "three ".into(), "four".into()],
                        end: " .".into(),
                    },
                    TextPieces { has_recipe: true, recipe: vec![4], words: vec!["theta".into()], preview: Some("the first characters".into()), ..Default::default() },
                ],
            },
            SpanPieces { trace_id: "t".into(), span_id: "plain".into(), started_at: 9, pointers: vec![], texts: [TextPieces::default(), TextPieces { stitches: vec![1, 4], values: vec![22], own_texts: vec!["a text that is not cut".into()], ..Default::default() }] },
        ];
        assert_eq!(pieces_in(&s, &fs).unwrap(), want);
    }
}
