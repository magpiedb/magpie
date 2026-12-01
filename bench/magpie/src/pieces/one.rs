// Step 1e of ANU-72: the phrase search on the index of step 1d (stay.rs), with one more part in the index.
//
// Measured first (`pieces-time ... split`, results/pieces-1e-split-*.json): on the index of step 1d the plain
// phrase query costs what today's query costs or less; the pointer search next to it (`PieceJoin`) is the whole
// loss. It read the list of the rarest word with its positions in every span that has a pointer or is pointed to.
//
// Where a match of a phrase can be, in a text that is cut:
//   (a) in pieces that are next to each other in the own text of ONE span (its owner): the owner has a plain
//       match, and every span whose recipe names those pieces one after the other has the match too;
//   (b) over a SEAM: two pieces that follow each other in the recipe and are not next to each other in the own
//       text of one span (`CutText::seam`). No span's own text has such a match.
// The index of step 1e has, for each seam of a text of a span, a STITCH (`x_in`, `x_out`, stay.rs `Kept`): the
// words of the 8 positions before the seam and of the 8 after it, with positions, not stored. A phrase of 9
// positions or fewer goes over one seam at most (a piece in the middle of a text has 8 positions or more), so
// (b) is a plain phrase match in the stitches of the span.
//
// `Short`: a phrase of `stitch + 1` positions or fewer. One pass over each segment:
//   - the plain phrase match on `input`, `output` (the own text) and on `x_in`, `x_out` (the stitches): each span
//     with a match is an answer;
//   - of a match in the own text of a span that brings a piece that some span points to (`Ctx::pointed_owner`):
//     the pieces it lies in (the first and the last). In each segment whose spans point to them
//     (`Ctx::points_to`), the spans of the list "piece -> spans" (`r_piece`) of the first one are answers; with
//     two pieces or more, those whose recipe names them one after the other.
// No word list of `w_in` / `w_out` is read, no span is a candidate, and a segment where no span points to a piece
// that has the phrase reads nothing more than the four plain matches.
//
// `Phrase`: a phrase of more positions (it can go over two seams), and every phrase on an index with no stitches.
// On an index with stitches it first takes the answers of `Short` for (a) (they hold for a phrase of any length:
// the plain matches, and the spans of the lists of the pieces that a match lies in) and tests only the candidates
// that are not among them: on data where each call holds its history, most candidates are such answers.
//   (1) The pass. For each text field: the spans that have EVERY word of the phrase in the text, where a word is
//       in the span's own text (the list of `input` / `output`) or in a pointer piece of it (the list of `w_in` /
//       `w_out`). The two lists of a word never share a span, and together they are today's list of the word. The
//       rarest word leads; a words list is looked up only when a span needs it.
//         - every word in the own text: the positions are compared, as today. A match: the span is an answer.
//         - else, or no match: the span is a CANDIDATE when it has a pointer in that text. Only a candidate can
//           have a match with a word in a pointer piece. No candidate: the search ends here.
//   (2) The candidates, each tested against the pieces that its recipe names. The pieces are read where they are:
//       in the text of their owners, which are spans of the same trace. For the traces of the candidates of a
//       segment, once for a search, in each segment that can own a piece that a candidate names (the candidate's
//       own segment, and the segments whose spans bring a piece number that its spans point to: `Ctx::own`,
//       `Ctx::piece_terms`): the list of the rarest word of the phrase (the anchor), and its positions in the
//       spans of those traces that bring pieces (`walk`). A place of the anchor gives a piece that has the phrase
//       inside, or a piece at a border of the phrase. A recipe holds the phrase when it names a piece with the
//       phrase inside, or a piece at a border whose neighbours IN THE RECIPE end with the words before and start
//       with the words after. The neighbours are asked for those pieces only, when a recipe needs it (`side`): the
//       owner of such a piece is found by its number, the segment by `Ctx::own`, and in it the span by a binary
//       search in the column `p_first` (in a segment the piece numbers grow with the document number:
//       `Ctx::in_order`). No list of a trace is read.
// On an index with no stitches `Phrase` is exact for every phrase, but every span with a pointer that has all the
// words of the phrase is a candidate: that is most of what today's query reads, and each needs its recipe and the
// pieces of its trace. With own rough timers (results/pieces-1e-split-*-search-only.json, a busy machine) the
// count of a phrase took 2.2 to 3.6 times today's time on five of the seven data sets. That is why the stitches
// are in the index.
//
// The work is counted here while the query runs (`Work`): every list entry and look-up of the pass too (step 1d
// counted Tantivy's plain query by a second walk).
//
// Step 1f (an index built with `first-seams`, pieces.rs). Measured first (`pieces-classes`): 27% to 98% of the seams
// of five data sets are the FIRST of their two pieces in the trace and hour, and under 6% where each call holds
// its whole history. The two pieces of a seam say what its stitch is, so the index has one stitch for a seam of a
// trace and hour, in the first span that has it, in a slot of positions of its own (`stay::SLOT`). And a stitch can
// be small (4 positions on each side in the runs of step 1f).
// `Phrase` then finds a phrase of 9 positions or fewer with no candidate (`Pass::seam_answers`):
//   - the answers of `ShortWeight` for (a), as before: the plain matches in the own text and the lists of the
//     pieces that a match lies in;
//   - (b), a match over a seam, with `k` positions before the seam: the stitch of the seam holds the words of the
//     offsets `k - K .. k + K` of the phrase, with offset `k` at the middle of its slot. For each `k`, the plain
//     match of those words in `x_in` / `x_out` at that place of a slot (`seam_pass`). The slot says which two
//     pieces the seam is between (`pair`). The words that the stitch does not hold are tested in the text of the
//     owners of the two pieces (`side`, the test that `Phrase` has for its candidates);
//   - the span with the stitch is an answer; a later span with the same seam points to both pieces: it is in the
//     list "piece -> spans" of the second, and its recipe names the first right before the second (`follows`).
// A phrase of 10 positions or more is searched as in step 1e (the stitches are not read).
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use tantivy::columnar::ColumnIndex;
use tantivy::postings::{Postings, SegmentPostings, TermInfo};
use tantivy::query::{ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::Field;
use tantivy::schema::IndexRecordOption;
use tantivy::{DocId, DocSet, Score, Searcher, SegmentOrdinal, SegmentReader, Term, TERMINATED};

use super::join::{tick, Ctx, Docs, Work};
use super::stay::{Cols, Table};
use super::{plant, run_of, Part, MIN_WORDS};

/// The clocks of `Mode::clock` in the search of step 1e (`Work::ns`). The first three are of `Short`: the plain
/// match on `input` / `output` with the pieces of each match; the plain match on `x_in` / `x_out`; the lists
/// "piece -> spans". The last three are of `Phrase`: the pass; the tests of the candidates; of those, the time to
/// read the lists of the anchor (`walk`) and to find the owners of the pieces at a border.
pub const CLOCKS: [&str; 6] = ["own_text", "stitches", "piece_lists", "long_pass", "long_candidate_tests", "long_of_which_anchor_lists"];

/// The spans whose input or output has the phrase: in their own text, or with a word in a pointer piece.
#[derive(Clone)]
pub struct Phrase {
    pub part: Part,
    pub ctx: Arc<Ctx>,
    pub stats: Option<Arc<Mutex<Work>>>,
    pub clock: bool,
    /// Only the pass, and no candidate is tested (for `pieces-time split`).
    pub pass_only: bool,
}

impl fmt::Debug for Phrase {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        write!(out, "Phrase1e({} words)", self.part.words.len())
    }
}

impl Query for Phrase {
    fn weight(&self, es: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let s = es.searcher().expect("a search gives its searcher").clone();
        // Each word once: a phrase can have a word at two offsets.
        let mut uniq: Vec<String> = Vec::new();
        let word_u: Vec<usize> = self.part.words.iter().map(|(_, x)| uniq.iter().position(|u| u == x).unwrap_or_else(|| (uniq.push(x.clone()), uniq.len() - 1).1)).collect();
        let known = (self.ctx.f.stitch > 0 && !self.pass_only).then(|| {
            let q = Short { part: self.part.clone(), ctx: self.ctx.clone(), stats: self.stats.clone(), clock: self.clock, pass_only: false };
            ShortWeight { q, s: s.clone(), uniq: uniq.clone(), word_u: Vec::clone(&word_u), segs: s.segment_readers().iter().map(|_| OnceLock::new()).collect() }
        });
        Ok(Box::new(PhraseWeight { q: self.clone(), s, uniq, word_u, shared: Mutex::new(Shared::default()), known }))
    }
}

struct PhraseWeight {
    q: Phrase,
    s: Searcher,
    uniq: Vec<String>,
    /// For each word of the part: its number in `uniq`.
    word_u: Vec<usize>,
    shared: Mutex<Shared>,
    /// On an index with stitches: the answers that need no candidate (`ShortWeight::answers`).
    known: Option<ShortWeight>,
}

/// What one search keeps between its segments.
#[derive(Default)]
struct Shared {
    /// The word of the part that leads the test of the candidates. One for the whole search: a match has it in
    /// one piece.
    anchor: Option<usize>,
    /// The list of a word in the own text of a segment, for the places of the word in single spans:
    /// (segment, text field, word of `uniq`).
    lists: HashMap<(SegmentOrdinal, usize, usize), Cursor>,
    /// The spans that bring a piece that a candidate names, by the number of their first piece.
    owners: BTreeMap<u32, Owner>,
    /// Pieces with the whole phrase inside.
    inside: BTreeSet<u32>,
    /// Pieces that have the anchor near a border: (the offset of the phrase where the piece starts, or 0 when the
    /// phrase starts inside it; the offset where the next piece starts, or the length when it ends inside).
    borders: BTreeMap<u32, Vec<(u32, u32)>>,
    /// (trace number, segment): the places of the anchor in the spans of the trace in that segment were read
    /// (`walk`).
    walked: std::collections::HashSet<(u64, SegmentOrdinal)>,
    /// (piece, offset, forward) -> what `side` said.
    sides: HashMap<(u32, u32, bool), Side>,
    /// Step 1f: what the stitches of a segment gave (`Pass::seam_pass`).
    seams: HashMap<SegmentOrdinal, SeamPass>,
}

/// Step 1f, of one segment: the spans that have a stitch with the phrase over its seam (in the order of their
/// numbers), and the two pieces of each such seam.
#[derive(Default)]
struct SeamPass {
    holders: Vec<DocId>,
    pairs: Vec<(u32, u32)>,
}

struct Cursor {
    inv: Arc<tantivy::InvertedIndexReader>,
    info: Option<TermInfo>,
    list: Option<SegmentPostings>,
    last: DocId,
}

/// A span that brings pieces.
struct Owner {
    /// How many pieces it has in the input and in the output.
    n: [u32; 2],
    ord: SegmentOrdinal,
    doc: DocId,
    tables: [Table; 2],
    /// The places of the words of `uniq` in its two texts, each read when first asked for.
    places: HashMap<(usize, usize), Vec<u32>>,
}

/// What a piece is for the phrase, at one side of a border.
#[derive(Clone, Copy)]
enum Side {
    /// It holds the rest of the phrase on this side.
    End,
    /// It lies inside the phrase and has this many positions: the next piece goes on.
    Middle(u32),
    No,
}

/// One call for one segment.
struct Pass<'a> {
    wt: &'a PhraseWeight,
    sh: &'a mut Shared,
    w: &'a mut Work,
    /// The clock of the owners (inside the clock of the tests).
    owners_ns: u64,
}

impl<'a> Pass<'a> {
    fn cols(&self, ord: SegmentOrdinal) -> &'a Cols {
        let wt = self.wt;
        &wt.q.ctx.cols[ord as usize]
    }

    /// (1) One text field of one segment: the spans with a match in their own text, and the candidates.
    /// Returns the number of spans that have each word of `uniq` in their own text.
    fn field(&mut self, ord: SegmentOrdinal, reader: &SegmentReader, fi: usize, plain: &mut Vec<DocId>, cands: &mut Vec<(DocId, usize)>) -> tantivy::Result<Vec<u32>> {
        let wt = self.wt;
        let (f, n) = (&wt.q.ctx.f, wt.uniq.len());
        let field = [f.input, f.output][fi];
        let inv = reader.inverted_index(field)?;
        // A segment with no word in the words field has no pointer in this text field: no words list is asked.
        let pointers = wt.q.ctx.has_words[ord as usize][fi] && !(fi == 1 && plant("1e-candidates-input-only"));
        // The lists of the own text, with positions.
        let mut own: Vec<Option<SegmentPostings>> = Vec::with_capacity(n);
        for u in 0..n {
            self.w.lookups += 1;
            own.push(match inv.get_term_info(&Term::from_field_text(field, &wt.uniq[u]))? {
                Some(info) => Some(inv.read_postings_from_terminfo(&info, IndexRecordOption::WithFreqsAndPositions)?),
                None => None,
            });
        }
        let df: Vec<u32> = own.iter().map(|p| p.as_ref().map_or(0, SegmentPostings::doc_freq)).collect();
        if !pointers && own.iter().any(Option::is_none) {
            return Ok(df);
        }
        // The lists of the words fields, each looked up when first needed. `Some(None)`: the word is not there.
        let mut more: Vec<Option<Option<SegmentPostings>>> = (0..n).map(|_| if pointers { None } else { Some(None) }).collect();
        let wfield = [f.w_in.expect("an index of step 1d has the words fields"), f.w_out.unwrap()][fi];
        let mut winv = None;
        let mut open = |u: usize, w: &mut Work| -> tantivy::Result<Option<SegmentPostings>> {
            w.lookups += 1;
            if winv.is_none() {
                winv = Some(reader.inverted_index(wfield)?);
            }
            Ok(winv.as_ref().unwrap().read_postings(&Term::from_field_text(wfield, &wt.uniq[u]), IndexRecordOption::Basic)?)
        };
        // The lead: the word with the fewest spans in the own text. Its two lists are read whole.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|u| (df[*u], *u));
        let lead = order.remove(0);
        if more[lead].is_none() {
            more[lead] = Some(if plant("1e-lead-own-only") { None } else { open(lead, self.w)? });
        }
        let mut places: Vec<Vec<u32>> = vec![Vec::new(); n];
        let at = |p: &Option<SegmentPostings>| p.as_ref().map_or(TERMINATED, |p| p.doc());
        loop {
            let (a, b) = (at(&own[lead]), at(more[lead].as_ref().unwrap()));
            let doc = a.min(b);
            if doc == TERMINATED {
                break;
            }
            self.w.entries += 1;
            // Every other word: in the own text, or else in the words of the pointer pieces.
            let (mut all_own, mut all) = (a == doc, true);
            for &u in &order {
                let mut has = false;
                if let Some(p) = &mut own[u] {
                    self.w.entries += 1;
                    if p.doc() < doc {
                        p.seek(doc);
                    }
                    has = p.doc() == doc;
                }
                if !has {
                    all_own = false;
                    if more[u].is_none() {
                        more[u] = Some(if plant("1e-candidates-own-only") { None } else { open(u, self.w)? });
                    }
                    if let Some(p) = more[u].as_mut().unwrap() {
                        self.w.entries += 1;
                        if p.doc() < doc {
                            p.seek(doc);
                        }
                        has = p.doc() == doc;
                    }
                }
                if !has {
                    all = false;
                    break;
                }
            }
            if all {
                let found = all_own && {
                    for u in 0..n {
                        let p = own[u].as_mut().unwrap();
                        self.w.positions += p.term_freq() as u64;
                        p.positions(&mut places[u]);
                    }
                    self.matches(&places)
                };
                if found {
                    plain.push(doc);
                } else if pointers && (!all_own || (!plant("1e-candidate-needs-a-word-in-w") && self.has_pointer(ord, doc, fi))) {
                    cands.push((doc, fi));
                }
            }
            if a == doc {
                own[lead].as_mut().unwrap().advance();
            } else {
                more[lead].as_mut().unwrap().as_mut().unwrap().advance();
            }
        }
        Ok(df)
    }

    /// The words of the phrase follow each other in one text: `places[u]` are the positions of word `u` there.
    fn matches(&self, places: &[Vec<u32>]) -> bool {
        let (part, word_u) = (&self.wt.q.part, &self.wt.word_u);
        // From the word with the fewest places.
        let i0 = (0..part.words.len()).min_by_key(|i| places[word_u[*i]].len()).unwrap();
        let o0 = part.words[i0].0;
        let firsts = &places[word_u[i0]][..if plant("1e-phrase-first-place-only") { 1 } else { places[word_u[i0]].len() }];
        firsts.iter().any(|p| *p >= o0 && (0..part.words.len()).all(|i| i == i0 || places[word_u[i]].binary_search(&(p - o0 + part.words[i].0)).is_ok()))
    }

    /// A text of a span has a pointer piece: its recipe names more pieces than the span brings.
    fn has_pointer(&mut self, ord: SegmentOrdinal, doc: DocId, fi: usize) -> bool {
        let cols = self.cols(ord);
        self.w.piece_columns += 1;
        let own = cols.o[fi].index.value_row_ids(doc).len() as u32;
        let mut named = 0;
        for v in cols.r[fi].values_for_doc(doc) {
            self.w.recipe_values += 1;
            named += run_of(v, self.wt.q.ctx.f.run_bits).1;
            if named > own {
                return true;
            }
        }
        false
    }

    /// The positions of word `u` in text field `fi` of a span, from the list of the own text.
    fn places(&mut self, ord: SegmentOrdinal, doc: DocId, fi: usize, u: usize) -> Vec<u32> {
        let wt = self.wt;
        let (s, f) = (&wt.s, &wt.q.ctx.f);
        let field = [f.input, f.output][fi];
        let w = &mut *self.w;
        let c = self.sh.lists.entry((ord, fi, u)).or_insert_with(|| {
            w.lookups += 1;
            let inv = s.segment_reader(ord).inverted_index(field).unwrap();
            Cursor { info: inv.get_term_info(&Term::from_field_text(field, &wt.uniq[u])).unwrap(), inv, list: None, last: 0 }
        });
        let mut out = Vec::new();
        let Some(info) = &c.info else { return out };
        // The spans are asked for in any order: a list is opened again for a span before the one it is at.
        if c.list.is_none() || c.last > doc {
            c.list = Some(c.inv.read_postings_from_terminfo(info, IndexRecordOption::WithFreqsAndPositions).unwrap());
        }
        c.last = doc;
        let l = c.list.as_mut().unwrap();
        w.entries += 1;
        if l.doc() < doc {
            l.seek(doc);
        }
        if l.doc() == doc {
            w.positions += l.term_freq() as u64;
            l.positions(&mut out);
        }
        out
    }

    /// The places of word `u` in text `fi` of the owner `first`, read once.
    fn owner_places(&mut self, first: u32, fi: usize, u: usize) -> &[u32] {
        if !self.sh.owners[&first].places.contains_key(&(fi, u)) {
            let (ord, doc) = (self.sh.owners[&first].ord, self.sh.owners[&first].doc);
            let v = self.places(ord, doc, fi, u);
            self.sh.owners.get_mut(&first).unwrap().places.insert((fi, u), v);
        }
        &self.sh.owners[&first].places[&(fi, u)]
    }

    /// The words of the part with offsets `from .. to` are in text `fi` of the owner `first` at `a + offset`.
    fn fits(&mut self, first: u32, fi: usize, a: i64, from: u32, to: u32, skip: Option<usize>) -> bool {
        let wt = self.wt;
        let part = &wt.q.part;
        for k in 0..part.words.len() {
            let off = part.words[k].0;
            if Some(k) == skip || off < from || off >= to {
                continue;
            }
            let x = a + off as i64;
            if x < 0 || self.owner_places(first, fi, wt.word_u[k]).binary_search(&(x as u32)).is_err() {
                return false;
            }
        }
        true
    }

    /// The span of segment `o` that brings piece `num`: (document, its first piece). The last span whose first
    /// piece is not after `num`: a binary search in the values of `p_first`, which grow with the document number
    /// (`Ctx::in_order`); else in the sorted list that `Ctx` made for the segment.
    fn find(&mut self, o: SegmentOrdinal, num: u32) -> Option<(DocId, u32)> {
        let ctx = &self.wt.q.ctx;
        if let Some(list) = &ctx.owner_list[o as usize] {
            let i = list.partition_point(|x| x.0 <= num).checked_sub(1)?;
            return Some((list[i].1, list[i].0));
        }
        let col = &self.cols(o).p_first;
        let (mut lo, mut hi) = (0u32, col.values.num_vals());
        while lo < hi {
            let mid = (lo + hi) / 2;
            self.w.piece_columns += 1;
            if col.values.get_val(mid) as u32 <= num {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let row = lo.checked_sub(1)?;
        let doc = match &col.index {
            ColumnIndex::Full => row,
            index => {
                let mut rows = vec![row];
                index.select_batch_in_place(0, &mut rows);
                rows[0]
            }
        };
        Some((doc, col.values.get_val(row) as u32))
    }

    /// The span `doc` of segment `o` that brings pieces from number `first` on: in `owners`, with its tables.
    fn owner(&mut self, o: SegmentOrdinal, doc: DocId, first: u32) {
        if !self.sh.owners.contains_key(&first) {
            let cols = self.cols(o);
            let n = [0, 1].map(|k| cols.o[k].index.value_row_ids(doc).len() as u32);
            let tables = [0, 1].map(|fi| if n[fi] > 0 { cols.table(doc, fi, self.w) } else { Table::default() });
            self.sh.owners.insert(first, Owner { n, ord: o, doc, tables, places: HashMap::new() });
        }
    }

    /// The owner of piece `num` (the key in `owners`), with its tables. `ord`: the segment of the candidate.
    fn owner_of(&mut self, ord: SegmentOrdinal, num: u32) -> Option<u32> {
        if let Some((first, o)) = self.sh.owners.range(..=num).next_back() {
            if num < first + o.n[0] + o.n[1] {
                return Some(*first);
            }
        }
        let clock = Instant::now();
        let wt = self.wt;
        let mut found = None;
        for o in self.owner_segments(ord, num as u64, num as u64) {
            if let Some((doc, first)) = self.find(o, num) {
                self.owner(o, doc, first);
                if num < first + self.sh.owners[&first].n.iter().sum::<u32>() {
                    found = Some(first);
                    break;
                }
            }
        }
        if wt.q.clock {
            self.owners_ns += clock.elapsed().as_nanos() as u64;
        }
        found
    }

    /// The segments whose spans can bring a piece with a number from `lo` to `hi`.
    fn owner_segments(&self, ord: SegmentOrdinal, lo: u64, hi: u64) -> Vec<SegmentOrdinal> {
        let wt = self.wt;
        let ctx = &wt.q.ctx;
        (0..ctx.own.len() as SegmentOrdinal)
            .filter(|o| {
                let Some((first, end)) = ctx.own[*o as usize] else { return false };
                let end = if plant("1e-owner-segments-by-the-first-piece") { ctx.own_first_last[*o as usize].1 + 1 } else { end };
                first as u64 <= hi && end as u64 > lo && !(*o != ord && plant("1e-owners-in-the-span-s-segment"))
            })
            .collect()
    }

    /// The list of the anchor in one segment: its places in each span of the traces `traces` that brings pieces
    /// (a span uses pieces of its own trace only). Let the anchor be at position `q` of a text, in the piece of positions `s .. e`, and at offset `o`
    /// of the phrase. Then offset 0 of the phrase is at `a = q - o` and its last offset at `b = a + len - 1` (as
    /// `stay::Step1::one`):
    ///   - s <= a and b < e: the phrase is inside the piece, when its other words are at their places;
    ///   - else the piece is at a border: it starts at offset `k_in = s - a` of the phrase (0: the phrase starts
    ///     in it) and the next piece starts at offset `k_out = e - a` (the length: the phrase ends in it). It is
    ///     kept when the words of the phrase that it must hold are at their places.
    fn walk(&mut self, o: SegmentOrdinal, traces: &[u64]) {
        let clock = Instant::now();
        let wt = self.wt;
        let (part, f) = (&wt.q.part, &wt.q.ctx.f);
        let anchor = self.sh.anchor.expect("the anchor is chosen before the first candidate");
        let (len, o_star, u_star) = (part.len as i64, part.words[anchor].0 as i64, wt.word_u[anchor]);
        let cols = self.cols(o);
        let (mut at, mut table) = (Vec::new(), Table::default());
        // The places of the other words in the text that is read now, each read when first asked for.
        let mut others: Vec<Option<Vec<u32>>> = vec![None; wt.uniq.len()];
        for (fi, field) in [f.input, f.output].into_iter().enumerate() {
            let inv = wt.s.segment_reader(o).inverted_index(field).unwrap();
            self.w.lookups += 1;
            let Some(mut p) = inv.read_postings(&Term::from_field_text(field, &wt.uniq[u_star]), IndexRecordOption::WithFreqsAndPositions).unwrap() else { continue };
            while p.doc() != TERMINATED {
                let doc = p.doc();
                self.w.entries += 1;
                // Only a span of these traces, and only a text that is cut: its span brings pieces in this field.
                self.w.piece_columns += 1;
                if traces.binary_search(&cols.trace.first(doc).unwrap_or(u64::MAX)).is_err() || cols.o[fi].index.value_row_ids(doc).is_empty() {
                    p.advance();
                    continue;
                }
                self.w.positions += p.term_freq() as u64;
                p.positions(&mut at);
                cols.table_into(doc, fi, self.w, &mut table);
                others.iter_mut().for_each(|x| *x = None);
                for &q in &at {
                    let Some(j) = table.at(q) else { continue };
                    let (s, e, num) = (table.start(j) as i64, table.end(j) as i64, table.num(j));
                    let a = q as i64 - o_star;
                    let b = a + len - 1;
                    let k_in = if a < s { (s - a) as u32 } else { 0 };
                    let k_out = if b >= e { (e - a) as u32 - plant("anchor-border-early") as u32 } else { part.len };
                    // The words of the phrase that this piece must hold, each at its place.
                    let fits = plant("anchor-no-own-words")
                        || (0..part.words.len()).filter(|k| *k != anchor && part.words[*k].0 >= k_in && part.words[*k].0 < k_out).all(|k| {
                            let (u, x) = (wt.word_u[k], a + part.words[k].0 as i64);
                            if u == u_star {
                                return x >= 0 && at.binary_search(&(x as u32)).is_ok();
                            }
                            if others[u].is_none() {
                                others[u] = Some(self.places(o, doc, fi, u));
                            }
                            x >= 0 && others[u].as_ref().unwrap().binary_search(&(x as u32)).is_ok()
                        });
                    if !fits {
                        continue;
                    }
                    self.w.pieces_found += 1;
                    if k_in == 0 && k_out == part.len {
                        self.sh.inside.insert(num);
                    } else {
                        self.sh.borders.entry(num).or_default().push((k_in, k_out));
                    }
                }
                p.advance();
            }
        }
        if wt.q.clock {
            self.owners_ns += clock.elapsed().as_nanos() as u64;
        }
    }

    /// What piece `num` is on one side of a border of the phrase.
    ///   forward:  the piece starts at offset `k`. `End`: it holds the words from `k` to the end of the phrase.
    ///   backward: the piece ends before offset `k`. `End`: it holds the words from the start of the phrase to `k`.
    /// `Middle`: the whole piece is words of the phrase (8 positions or more, C2), and the next piece goes on.
    fn side(&mut self, ord: SegmentOrdinal, num: u32, k: u32, forward: bool) -> Side {
        if let Some(s) = self.sh.sides.get(&(num, k, forward)) {
            return *s;
        }
        let len = self.wt.q.part.len;
        let out = match self.owner_of(ord, num) {
            None => Side::No,
            Some(first) => {
                let o = &self.sh.owners[&first];
                let (fi, j) = if num - first < o.n[0] { (0, (num - first) as usize) } else { (1, (num - first - o.n[0]) as usize) };
                let table = &o.tables[fi];
                let (s, e, n) = (table.start(j) as i64, table.end(j) as i64, table.len(j));
                let middle = n >= MIN_WORDS && !plant("no-middle");
                if forward {
                    match () {
                        _ if !self.fits(first, fi, s - k as i64, k, (k + n).min(len), None) => Side::No,
                        _ if k + n >= len => Side::End,
                        _ if middle => Side::Middle(n),
                        _ => Side::No,
                    }
                } else {
                    match () {
                        _ if !self.fits(first, fi, e - k as i64, k.saturating_sub(n), k, None) => Side::No,
                        _ if k <= n => Side::End,
                        _ if middle => Side::Middle(n),
                        _ => Side::No,
                    }
                }
            }
        };
        self.sh.sides.insert((num, k, forward), out);
        out
    }

    /// The recipe `runs` has the phrase over a border of two of its pieces.
    fn over_a_border(&mut self, ord: SegmentOrdinal, runs: &[(u32, u32)]) -> bool {
        let len = self.wt.q.part.len;
        // The piece after and before piece `num` of run `ri`.
        let next = |ri: usize, num: u32| -> Option<(usize, u32)> {
            if num + 1 < runs[ri].0 + runs[ri].1 {
                Some((ri, num + 1))
            } else {
                runs.get(ri + 1).filter(|_| !plant("no-run-border")).map(|r| (ri + 1, r.0))
            }
        };
        let prev = |ri: usize, num: u32| -> Option<(usize, u32)> {
            if num > runs[ri].0 {
                Some((ri, num - 1))
            } else {
                ri.checked_sub(1).filter(|_| !plant("no-run-border")).map(|r| (r, runs[r].0 + runs[r].1 - 1))
            }
        };
        for (ri, &(a, n)) in runs.iter().enumerate() {
            let here: Vec<(u32, u32, u32)> = self.sh.borders.range(a..a + n).flat_map(|(num, v)| v.iter().map(|(i, o)| (*num, *i, *o))).collect();
            for (num, k_in, k_out) in here {
                // Back to the start of the phrase, then on to its end.
                let (mut k, mut cur, mut ok) = (k_in, prev(ri, num), k_in == 0 || plant("1e-no-test-before-the-anchor"));
                while !ok {
                    let Some((r, p)) = cur else { break };
                    match self.side(ord, p, k, false) {
                        Side::End => ok = true,
                        Side::Middle(n) => (k, cur) = (k - n, prev(r, p)),
                        Side::No => break,
                    }
                }
                if !ok {
                    continue;
                }
                let (mut k, mut cur, mut ok) = (k_out, next(ri, num), k_out == len);
                while !ok {
                    let Some((r, p)) = cur else { break };
                    match self.side(ord, p, k, true) {
                        Side::End => ok = true,
                        Side::Middle(n) => (k, cur) = (k + n, next(r, p)),
                        Side::No => break,
                    }
                }
                if ok {
                    return true;
                }
            }
        }
        false
    }

    /// Step 1f. The stitches of one segment, for a phrase of 9 positions or fewer (it goes over one seam at most).
    /// An index of step 1f has one stitch for the FIRST seam of two pieces in a trace and hour, in a slot of
    /// positions of its own (`stay::SLOT`), with the seam in the middle of the slot.
    /// A match over a seam has `k` positions before the seam (1 <= k < len). The stitch then holds the words of
    /// the offsets `k - K .. k + K` of the phrase (K: the size of a stitch), with offset `k` at the middle of its
    /// slot. For each `k`: the plain match of those words in `x_in` / `x_out`, at that place of a slot. The slot
    /// says which two pieces the seam is between (`pair`). The words of the phrase that the stitch does not hold
    /// (K under 8) are tested in the text of the owners of the two pieces (`side`).
    /// Kept for the search: the spans with such a stitch, and the two pieces of each such seam.
    fn seam_pass(&mut self, o: SegmentOrdinal) -> tantivy::Result<()> {
        if self.sh.seams.contains_key(&o) {
            return Ok(());
        }
        let wt = self.wt;
        let (ctx, part) = (&wt.q.ctx, &wt.q.part);
        let (f, short) = (&ctx.f, wt.known.as_ref().expect("an index with stitches"));
        let (len, size) = (part.len, f.stitch);
        // The words of the phrase that a stitch holds for each place `k` of the seam; the places with the same
        // words are one match.
        let mut windows: Vec<(Vec<usize>, Vec<u32>)> = Vec::new();
        for k in 1..if plant("1f-seam-places-up-to-the-stitch") { (size + 1).min(len) } else { len } {
            let idx: Vec<usize> = (0..part.words.len()).filter(|i| part.words[*i].0 + size >= k && part.words[*i].0 < k + size).collect();
            match windows.iter_mut().find(|x| x.0 == idx) {
                Some(x) => x.1.push(k),
                None => windows.push((idx, vec![k])),
            }
        }
        // (span, text field, slot, k)
        let mut cands: Vec<(DocId, usize, u32, u32)> = Vec::new();
        let reader = wt.s.segment_reader(o);
        for (fi, field) in [f.x_in.expect("an index with stitches"), f.x_out.unwrap()].into_iter().enumerate() {
            if !ctx.has_stitches[o as usize][fi] || (fi == 1 && plant("1f-stitches-of-the-input-only")) {
                continue;
            }
            let mut infos = vec![None; wt.uniq.len()];
            for (idx, places) in &windows {
                short.field(reader, field, idx, &mut infos, self.w, |doc, starts, _| {
                    for &a in starts {
                        for &k in places {
                            if (a + k) % super::stay::SLOT == super::stay::SLOT / 2 {
                                cands.push((doc, fi, (a + k) / super::stay::SLOT, k));
                            }
                        }
                    }
                })?;
            }
        }
        cands.sort_unstable();
        cands.dedup();
        self.w.filter_spans += cands.len() as u64;
        let mut out = SeamPass::default();
        for (doc, fi, slot, k) in cands {
            let Some((pa, pb)) = self.pair(o, doc, fi, slot) else { continue };
            // The words before `k - K` are in the piece before the seam, the words from `k + K` on in the one after.
            if !plant("1f-no-test-outside-the-stitch") {
                if k > size {
                    self.w.spans_tested += 1;
                    if !matches!(self.side(o, pa, k, false), Side::End) {
                        continue;
                    }
                }
                if len - k > size && !plant("1f-no-test-after-the-stitch") {
                    self.w.spans_tested += 1;
                    if !matches!(self.side(o, pb, k, true), Side::End) {
                        continue;
                    }
                }
            }
            self.w.pieces_found += 1;
            out.holders.push(doc);
            out.pairs.push((pa, pb));
        }
        out.holders.dedup();
        out.pairs.sort_unstable();
        out.pairs.dedup();
        self.sh.seams.insert(o, out);
        Ok(())
    }

    /// The two pieces of the seam whose stitch is in slot `slot` of text `fi` of a span. The slots are counted
    /// from the end of the text: the seam before the last piece is slot 0 (`stay::Kept::slots`).
    fn pair(&mut self, o: SegmentOrdinal, doc: DocId, fi: usize, slot: u32) -> Option<(u32, u32)> {
        let bits = self.wt.q.ctx.f.run_bits;
        let runs: Vec<(u32, u32)> = self.cols(o).r[fi].values_for_doc(doc).map(|v| run_of(v, bits)).collect();
        self.w.recipe_values += runs.len() as u64;
        let n: u32 = runs.iter().map(|r| r.1).sum();
        // The seam is before piece `i` of the text.
        let i = if plant("1f-slots-from-the-start") { slot + 1 } else { n.checked_sub(1 + slot)? };
        if i == 0 || i >= n {
            return None;
        }
        let at = |mut j: u32| -> u32 {
            for &(a, count) in &runs {
                if j < count {
                    return a + j;
                }
                j -= count;
            }
            unreachable!("piece {j} of a recipe of {n} pieces")
        };
        Some((at(i - 1), at(i)))
    }

    /// The recipe of the input or of the output of a span names piece `pa` and right after it piece `pb`.
    fn follows(&mut self, cols: &Cols, doc: DocId, pa: u32, pb: u32) -> bool {
        let bits = self.wt.q.ctx.f.run_bits;
        for col in &cols.r {
            // The last piece of the value before this one.
            let mut last: Option<u32> = None;
            for v in col.values_for_doc(doc) {
                self.w.recipe_values += 1;
                let (a, n) = run_of(v, bits);
                if (last == Some(pa) && a == pb) || (pb == pa.wrapping_add(1) && a <= pa && pb < a + n) {
                    return true;
                }
                last = Some(a + n - 1);
            }
        }
        false
    }

    /// Step 1f: the spans of segment `ord` that have the phrase over a seam. The span with the stitch of the seam
    /// (the first span of its trace and hour that has the two pieces one after the other) is an answer. Every
    /// later span with that seam points to both pieces: it is in the list "piece -> spans" of the second one, and
    /// its recipe names the first right before the second. The span with the stitch can be in another segment:
    /// one whose spans bring or point to a piece number that the spans of this segment point to.
    fn seam_answers(&mut self, ord: SegmentOrdinal, reader: &SegmentReader, docs: &mut Vec<DocId>) -> tantivy::Result<()> {
        let wt = self.wt;
        let ctx = &wt.q.ctx;
        let terms = ctx.piece_terms[ord as usize];
        let mut segs = vec![ord];
        if let Some((lo, hi)) = terms.filter(|_| !plant("1f-seams-of-the-span-s-segment")) {
            let near = |r: Option<(u64, u64)>| r.is_some_and(|(a, z)| a <= hi && z >= lo);
            segs.extend((0..ctx.own.len() as SegmentOrdinal).filter(|o| *o != ord && (near(ctx.own[*o as usize].map(|(a, z)| (a as u64, z as u64 - 1))) || near(ctx.piece_terms[*o as usize]))));
        }
        for &o in &segs {
            self.seam_pass(o)?;
        }
        if !plant("1f-the-span-with-the-stitch-is-no-answer") {
            docs.extend(&self.sh.seams[&ord].holders);
        }
        let Some((lo_t, hi_t)) = terms else { return Ok(()) };
        let set = &ctx.points_to[ord as usize];
        let points = |p: u32| p as u64 >= lo_t && p as u64 <= hi_t && set.has((p as u64 - lo_t) as u32);
        let mut pairs: Vec<(u32, u32)> = segs.iter().flat_map(|o| self.sh.seams[o].pairs.iter().copied()).filter(|(a, b)| points(*a) && points(*b)).collect();
        pairs.sort_unstable();
        pairs.dedup();
        if pairs.is_empty() || plant("1f-no-spans-of-a-seam") {
            return Ok(());
        }
        self.w.step2_segments += 1;
        let inv = reader.inverted_index(ctx.f.r_piece)?;
        let cols = self.cols(ord);
        let mut list = tantivy::postings::BlockSegmentPostings::empty();
        for (pa, pb) in pairs {
            (self.w.piece_terms, self.w.lookups) = (self.w.piece_terms + 1, self.w.lookups + 1);
            let Some(info) = inv.terms().get((pb as u64).to_be_bytes())? else { continue };
            inv.reset_block_postings_from_terminfo(&info, &mut list)?;
            while !list.docs().is_empty() {
                self.w.piece_term_entries += list.docs().len() as u64;
                for &doc in list.docs() {
                    if plant("1f-a-seam-by-the-list-of-its-second-piece") || self.follows(cols, doc, pa, pb) {
                        docs.push(doc);
                    }
                }
                list.advance();
            }
        }
        Ok(())
    }

    /// (2) Text `fi` of a candidate has the phrase with a word in a pointer piece (or in two runs of the span's
    /// own pieces that follow each other in the recipe: then the plain match has it too).
    fn test(&mut self, ord: SegmentOrdinal, doc: DocId, fi: usize, runs: &mut Vec<(u32, u32)>) -> bool {
        let cols = self.cols(ord);
        let bits = self.wt.q.ctx.f.run_bits;
        runs.clear();
        runs.extend(cols.r[fi].values_for_doc(doc).map(|v| run_of(v, bits)));
        (self.w.spans_tested, self.w.recipe_values) = (self.w.spans_tested + 1, self.w.recipe_values + runs.len() as u64);
        let mut border = false;
        for (ri, &(a, n)) in runs.iter().enumerate() {
            if ri > 0 && plant("1e-owners-of-the-first-run") {
                break;
            }
            if self.sh.inside.range(a..a + n).next().is_some() {
                return true;
            }
            border |= self.sh.borders.range(a..a + n).next().is_some();
        }
        border && self.over_a_border(ord, runs)
    }
}

impl Weight for PhraseWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let ord = self.s.segment_readers().iter().position(|r| r.segment_id() == reader.segment_id()).expect("a segment of the searcher") as SegmentOrdinal;
        let mut w = Work::default();
        // The answers that need no candidate: the spans of the piece lists of the matches in the owners' text.
        let known: Vec<DocId> = match &self.known {
            Some(short) if !plant("1e-long-phrase-tests-every-candidate") => short.answers(ord, reader)?,
            _ => Vec::new(),
        };
        let mut sh = self.shared.lock().unwrap();
        let mut pass = Pass { wt: self, sh: &mut sh, w: &mut w, owners_ns: 0 };
        let (mut plain, mut cands) = (known, Vec::new());
        let known_any = !plain.is_empty();
        let mut clock = Instant::now();
        // Step 1f: a phrase of 9 positions or fewer goes over one seam at most, and the matches over a seam are
        // found in the stitches when a stitch holds a word of the phrase for every place of the seam in it. No
        // span is a candidate then.
        let (len, size) = (self.q.part.len, self.q.ctx.f.stitch);
        let by_seams = self.q.ctx.f.seam_first && self.known.is_some() && len <= MIN_WORDS + 1 && !plant("1f-candidates-for-every-phrase")
            && (1..len).all(|k| self.q.part.words.iter().any(|(o, _)| *o + size >= k && *o < k + size));
        if by_seams {
            pass.w.step1_segments += 1;
            let mut more = Vec::new();
            pass.seam_answers(ord, reader, &mut more)?;
            if !more.is_empty() {
                plain.extend(more);
                plain.sort_unstable();
                plain.dedup();
            }
            if self.q.clock {
                tick(pass.w, 1, clock);
            }
            drop(sh);
            if let Some(stats) = &self.q.stats {
                stats.lock().unwrap().add(&w);
            }
            if plain.is_empty() {
                return Ok(Box::new(EmptyScorer));
            }
            return Ok(Box::new(ConstScorer::new(Docs { docs: plain, at: 0 }, boost)));
        }
        let mut df = vec![0u64; self.uniq.len()];
        for fi in 0..2 {
            for (u, n) in pass.field(ord, reader, fi, &mut plain, &mut cands)?.into_iter().enumerate() {
                df[u] += n as u64;
            }
        }
        if self.q.clock {
            clock = tick(pass.w, 3, clock);
        }
        if cands.len() > 1 || plain.len() > 1 {
            plain.sort_unstable();
            plain.dedup();
        }
        if known_any && plant("1e-long-phrase-by-the-piece-lists-only") {
            cands.clear();
        }
        pass.w.step1_segments += 1;
        pass.w.filter_spans += cands.len() as u64;
        if !cands.is_empty() && !self.q.pass_only {
            pass.w.step2_segments += 1;
            if pass.sh.anchor.is_none() {
                // The rarest word in the own text of this segment (the first segment with a candidate).
                pass.sh.anchor = (0..self.q.part.words.len()).min_by_key(|i| (df[self.word_u[*i]], *i));
            }
            // The candidates that are not answers yet, and their traces that this search has not read.
            let ctx = &self.q.ctx;
            cands.retain(|c| plain.binary_search(&c.0).is_err());
            let trace = &ctx.cols[ord as usize].trace;
            let mut of_cands: Vec<u64> = cands.iter().map(|(doc, _)| trace.first(*doc).expect("a span has the number of its trace")).collect();
            pass.w.piece_columns += of_cands.len() as u64;
            of_cands.sort_unstable();
            of_cands.dedup();
            // The anchor in those traces, in each segment that can own a piece that a span of this segment names.
            let mut owners = vec![ord];
            if let Some((lo, hi)) = ctx.piece_terms[ord as usize] {
                owners.extend(pass.owner_segments(ord, lo, hi).into_iter().filter(|o| *o != ord));
            }
            for o in owners {
                let mut traces: Vec<u64> = Vec::new();
                for &t in &of_cands {
                    if pass.sh.walked.insert((t, if plant("1e-anchor-of-a-trace-in-one-segment") { 0 } else { o })) && !(plant("1e-anchor-in-the-first-trace-only") && !traces.is_empty()) {
                        traces.push(t);
                    }
                }
                if !traces.is_empty() {
                    pass.walk(o, &traces);
                }
            }
            let (mut more, mut runs) = (Vec::new(), Vec::new());
            for (doc, fi) in cands {
                if plain.binary_search(&doc).is_err() && more.last() != Some(&doc) && pass.test(ord, doc, fi, &mut runs) {
                    more.push(doc);
                }
            }
            if !more.is_empty() {
                plain.extend(more);
                plain.sort_unstable();
                plain.dedup();
            }
            if self.q.clock {
                pass.w.ns[5] += pass.owners_ns;
                tick(pass.w, 4, clock);
            }
        }
        drop(sh);
        if let Some(stats) = &self.q.stats {
            stats.lock().unwrap().add(&w);
        }
        if plain.is_empty() {
            return Ok(Box::new(EmptyScorer));
        }
        Ok(Box::new(ConstScorer::new(Docs { docs: plain, at: 0 }, boost)))
    }

    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("a text has the phrase, in the span's own pieces or in pointer pieces", 1.0))
    }
}

// ---------- a phrase of 9 positions or fewer, on an index with stitches ----------

#[derive(Clone)]
pub struct Short {
    pub part: Part,
    pub ctx: Arc<Ctx>,
    pub stats: Option<Arc<Mutex<Work>>>,
    pub clock: bool,
    /// Only the plain matches: no list "piece -> spans" is read (for `pieces-time split`).
    pub pass_only: bool,
}

impl fmt::Debug for Short {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        write!(out, "Short1e({} words)", self.part.words.len())
    }
}

impl Query for Short {
    fn weight(&self, es: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let s = es.searcher().expect("a search gives its searcher").clone();
        let mut uniq: Vec<String> = Vec::new();
        let word_u = self.part.words.iter().map(|(_, x)| uniq.iter().position(|u| u == x).unwrap_or_else(|| (uniq.push(x.clone()), uniq.len() - 1).1)).collect();
        let segs = s.segment_readers().iter().map(|_| OnceLock::new()).collect();
        Ok(Box::new(ShortWeight { q: self.clone(), s, uniq, word_u, segs }))
    }
}

/// What the pass found in one segment.
#[derive(Default)]
struct SegPass {
    /// The spans with a match in their own text or in a stitch, in the order of their numbers.
    plain: Vec<DocId>,
    /// (first piece, last piece) of each match in the own text of a span, when a span points to all of them.
    sure: Vec<(u32, u32)>,
}

struct ShortWeight {
    q: Short,
    s: Searcher,
    uniq: Vec<String>,
    word_u: Vec<usize>,
    /// The pass of each segment, made when a search first asks for it: for its own answers, or for the answers
    /// of a segment whose spans point to its pieces.
    segs: Vec<OnceLock<SegPass>>,
}

impl ShortWeight {
    /// The plain phrase match on one field of one segment, of the words `idx` of the part, each at its offset
    /// (all the words: the whole phrase; step 1f also asks for a part of them). `infos`: the look-ups of the words
    /// of `uniq` in the word list of this field, each made when first needed. `found`: (span, the positions where
    /// offset 0 of the phrase is).
    fn field(&self, reader: &SegmentReader, field: Field, idx: &[usize], infos: &mut [Option<Option<TermInfo>>], w: &mut Work, mut found: impl FnMut(DocId, &[u32], &mut Work)) -> tantivy::Result<()> {
        let part = &self.q.part;
        let inv = reader.inverted_index(field)?;
        // The words of `uniq` that the match needs, in the order of the phrase, and the list of each.
        let mut us: Vec<usize> = Vec::new();
        for &i in idx {
            if !us.contains(&self.word_u[i]) {
                us.push(self.word_u[i]);
            }
        }
        let n = us.len();
        let mut lists: Vec<SegmentPostings> = Vec::with_capacity(n);
        for &u in &us {
            if infos[u].is_none() {
                w.lookups += 1;
                infos[u] = Some(inv.get_term_info(&Term::from_field_text(field, &self.uniq[u]))?);
            }
            match infos[u].as_ref().unwrap() {
                Some(info) => lists.push(inv.read_postings_from_terminfo(info, IndexRecordOption::WithFreqsAndPositions)?),
                None => return Ok(()), // a word of the phrase is not in this field of the segment
            }
        }
        // From here on a word is its place in `us`.
        let word_u: Vec<usize> = part.words.iter().enumerate().map(|(i, _)| us.iter().position(|u| *u == self.word_u[i]).unwrap_or(usize::MAX)).collect();
        // The rarest word leads; the places are compared from the rarest word on.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|l| (lists[*l].doc_freq(), us[*l]));
        let mut by_rarity: Vec<usize> = idx.to_vec();
        by_rarity.sort_by_key(|i| order.iter().position(|l| *l == word_u[*i]));
        let lead = order.remove(0);
        let mut places: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut read = vec![false; n];
        let mut starts: Vec<u32> = Vec::new();
        let mut doc = lists[lead].doc();
        'docs: while doc != TERMINATED {
            w.entries += 1;
            for &u in &order {
                w.entries += 1;
                let p = &mut lists[u];
                if p.doc() < doc {
                    p.seek(doc);
                }
                if p.doc() != doc {
                    doc = lists[lead].advance();
                    continue 'docs;
                }
            }
            read.iter_mut().for_each(|r| *r = false);
            starts.clear();
            for (k, &i) in by_rarity.iter().enumerate() {
                let (u, off) = (word_u[i], part.words[i].0);
                if !read[u] {
                    read[u] = true;
                    w.positions += lists[u].term_freq() as u64;
                    lists[u].positions(&mut places[u]);
                }
                if k == 0 {
                    starts.extend(places[u].iter().filter(|p| **p >= off).map(|p| p - off));
                    if plant("1e-phrase-first-place-only") {
                        starts.truncate(1);
                    }
                } else {
                    starts.retain(|a| places[u].binary_search(&(a + off)).is_ok());
                }
                if starts.is_empty() {
                    break;
                }
            }
            if !starts.is_empty() {
                found(doc, &starts, w);
            }
            doc = lists[lead].advance();
        }
        Ok(())
    }

    fn seg(&self, ord: SegmentOrdinal) -> tantivy::Result<&SegPass> {
        if let Some(x) = self.segs[ord as usize].get() {
            return Ok(x);
        }
        let (ctx, reader) = (&self.q.ctx, self.s.segment_reader(ord));
        let f = &ctx.f;
        let (mut out, mut w) = (SegPass::default(), Work::default());
        let mut clock = Instant::now();
        w.step1_segments += 1;
        let cols: &Cols = &ctx.cols[ord as usize];
        let len = self.q.part.len;
        let mut table = Table::default();
        let all: Vec<usize> = (0..self.q.part.words.len()).collect();
        for (fi, field) in [f.input, f.output].into_iter().enumerate() {
            let (plain, sure) = (&mut out.plain, &mut out.sure);
            self.field(reader, field, &all, &mut vec![None; self.uniq.len()], &mut w, |doc, starts, w| {
                plain.push(doc);
                // The pieces that the match lies in, when a span points to a piece of this span.
                if !ctx.pointed_owner[ord as usize].has(doc) || (fi == 1 && plant("1e-pieces-of-a-match-in-the-input-only")) {
                    return;
                }
                cols.table_into(doc, fi, w, &mut table);
                if table.is_empty() {
                    return; // the pieces of the span are in its other text
                }
                for &a in starts {
                    let (Some(lo), Some(hi)) = (table.at(a), table.at(a + len - 1)) else { continue };
                    let (lo, hi) = (table.num(lo), table.num(if plant("1e-match-in-its-first-piece") { lo } else { hi }));
                    if sure.last() != Some(&(lo, hi)) {
                        w.pieces_found += 1;
                        sure.push((lo, hi));
                    }
                }
            })?;
        }
        if self.q.clock {
            clock = tick(&mut w, 0, clock);
        }
        // The stitches. Not for a phrase that is longer than a stitch can hold whole (`Phrase` asks for that).
        // (On an index of step 1f the stitches are in slots: `Pass::seam_pass` reads them.)
        for (fi, field) in [f.x_in.expect("an index with stitches"), f.x_out.unwrap()].into_iter().enumerate().filter(|_| len <= f.stitch + 1 && !f.seam_first) {
            if ctx.has_stitches[ord as usize][fi] && !plant("1e-no-search-in-the-stitches") && !(fi == 1 && plant("1e-stitches-of-the-input-only")) {
                self.field(reader, field, &all, &mut vec![None; self.uniq.len()], &mut w, |doc, _, _| out.plain.push(doc))?;
            }
        }
        if self.q.clock {
            tick(&mut w, 1, clock);
        }
        out.plain.sort_unstable();
        out.plain.dedup();
        out.sure.sort_unstable();
        out.sure.dedup();
        if let Some(stats) = &self.q.stats {
            stats.lock().unwrap().add(&w);
        }
        Ok(self.segs[ord as usize].get_or_init(|| out))
    }

    /// The recipe of the input or of the output of a span names the pieces `lo ..= hi` one after the other.
    /// (Its work is in `recipe_values`; `spans_tested` counts the candidates of `Phrase` only.)
    fn names(&self, cols: &Cols, doc: DocId, lo: u32, hi: u32, w: &mut Work) -> bool {
        let bits = self.q.ctx.f.run_bits;
        cols.r.iter().any(|col| {
            // Two values that follow each other in the numbers are one run (a value holds 2^bits pieces at most).
            let (mut from, mut to) = (0u32, 0u32);
            for v in col.values_for_doc(doc) {
                w.recipe_values += 1;
                let (a, n) = run_of(v, bits);
                if a == to && to > from {
                    to = a + n;
                } else {
                    (from, to) = (a, a + n);
                }
                if from <= lo && hi < to {
                    return true;
                }
            }
            false
        })
    }
}

impl ShortWeight {
    /// The spans of a segment with a plain match (in their own text, in a stitch), and the spans that point to
    /// pieces with a match. In the order of their numbers.
    fn answers(&self, ord: SegmentOrdinal, reader: &SegmentReader) -> tantivy::Result<Vec<DocId>> {
        let ctx = &self.q.ctx;
        let mut docs = self.seg(ord)?.plain.clone();
        // The spans of this segment that point to pieces with a match. Their owners are in the segments whose
        // spans bring a piece number that a span of this segment points to.
        if let Some((lo_t, hi_t)) = ctx.piece_terms[ord as usize].filter(|_| !self.q.pass_only) {
            let mut w = Work::default();
            let clock = Instant::now();
            let mut sure: Vec<(u32, u32)> = Vec::new();
            for o in 0..ctx.own.len() as SegmentOrdinal {
                let Some((lo, hi)) = ctx.own[o as usize] else { continue };
                if (lo as u64) <= hi_t && hi as u64 > lo_t && !(o != ord && plant("1e-pieces-of-the-span-s-segment")) {
                    sure.extend(self.seg(o)?.sure.iter().filter(|x| x.0 as u64 >= lo_t && x.1 as u64 <= hi_t));
                }
            }
            // Of those, the pieces that a span of this segment points to (all the pieces of a match).
            let set = &ctx.points_to[ord as usize];
            let points = |p: u32| p as u64 >= lo_t && set.has((p as u64 - lo_t) as u32);
            sure.retain(|x| (x.0..=x.1).all(points));
            if !sure.is_empty() {
                sure.sort_unstable();
                sure.dedup();
                w.step2_segments += 1;
                let f = &ctx.f;
                let inv = reader.inverted_index(f.r_piece)?;
                let cols: &Cols = &ctx.cols[ord as usize];
                let mut list = tantivy::postings::BlockSegmentPostings::empty();
                let whole = |x: &(u32, u32)| x.0 == x.1 || plant("1e-a-match-by-its-first-piece");
                let mut last = u32::MAX;
                for &(lo, hi) in &sure {
                    // A match in one piece: every span of the list of the piece. In two pieces or more: the spans
                    // of the list of the first that name them all in order.
                    if whole(&(lo, hi)) && lo == last {
                        continue;
                    }
                    (w.piece_terms, w.lookups) = (w.piece_terms + 1, w.lookups + 1);
                    let Some(info) = inv.terms().get((lo as u64).to_be_bytes())? else { continue };
                    inv.reset_block_postings_from_terminfo(&info, &mut list)?;
                    while !list.docs().is_empty() {
                        w.piece_term_entries += list.docs().len() as u64;
                        if whole(&(lo, hi)) {
                            docs.extend_from_slice(list.docs());
                        } else {
                            for &doc in list.docs() {
                                if self.names(cols, doc, lo, hi, &mut w) {
                                    docs.push(doc);
                                }
                            }
                        }
                        list.advance();
                    }
                    if whole(&(lo, hi)) {
                        last = lo;
                    }
                }
                docs.sort_unstable();
                docs.dedup();
            }
            if self.q.clock {
                tick(&mut w, 2, clock);
            }
            if let Some(stats) = &self.q.stats {
                stats.lock().unwrap().add(&w);
            }
        }
        Ok(docs)
    }
}

impl Weight for ShortWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let ord = self.s.segment_readers().iter().position(|r| r.segment_id() == reader.segment_id()).expect("a segment of the searcher") as SegmentOrdinal;
        let docs = self.answers(ord, reader)?;
        if docs.is_empty() {
            return Ok(Box::new(EmptyScorer));
        }
        Ok(Box::new(ConstScorer::new(Docs { docs, at: 0 }, boost)))
    }

    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("a text has the phrase: in the span's own pieces, in a stitch, or in pieces that it points to", 1.0))
    }
}
