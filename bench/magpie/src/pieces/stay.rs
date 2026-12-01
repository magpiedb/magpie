// Step 1d of ANU-72: a new piece stays in the span that brings it. Only a piece that an earlier span of the same
// trace and hour holds is a pointer. There are no piece documents.
//
// What a span document has (index.rs, `F::span_stay`), for each text field that is cut:
//   input / output    one value for each NEW piece, stored and indexed with positions as today. The new pieces
//                     that are next to each other in the text (a run) follow each other in the positions, so a
//                     phrase inside a run is a plain phrase query. Between two runs is a gap of `GAP` positions
//                     (an empty value), so no phrase of under `GAP` positions matches across it.
//   p_first           the number of its first new piece; its new pieces have the numbers that follow
//   o_in / o_out      for each new piece: the position after its last one, and if a gap follows it. From a place
//                     of a word in the span's text to the piece there, and to the number of that piece
//   r_in / r_out      the recipe: all the pieces of the text in order, its own and the pointers (as step 1)
//   r_piece           one term for each POINTER piece (step 2 by piece, as step 1b)
//   w_in / w_out      the words of its pointer pieces that are not in its own new text of that field, span ids
//                     only. The list of a word in `input` and its list in `w_in` never share a span
//
// The search (join.rs, `Mode::STAY`):
//   one word    `input:w OR output:w OR w_in:w OR w_out:w`. On data with no repeats: today's query.
//   a phrase    (1) the plain phrase query on `input` and `output`: every match whose words are all in one run
//               of the span's own pieces (and every match in a text that is not cut);
//               (2) `PieceJoin`: every match in pieces as steps 1 and 1b found it, but the pieces are read where
//               they are, in the text of their owners. Step 1 (`Step1` here) reads the list of the rarest word of
//               the phrase with its positions in `input` and `output`, maps each place to a piece (`Table`), and
//               says what the piece is for the phrase: it has the phrase inside, it ends with its start, it starts
//               with its end, or it lies inside it. The pieces before and after a piece at a border are looked for
//               in the spans of its trace. Step 2 is the step 2 by piece of step 1b: the lists `piece -> spans`
//               of the pieces found, and the neighbour test of the recipes (`join::holds`).
//               A piece with the phrase inside is kept only when some span points to it (`Pointed`); a segment
//               where no span has a pointer runs no step of (2).
// Not in the bench, as in steps 1 to 1c: `contains` with several pieces of letters, and `prefix`. `contains` with
// one piece of letters follows the rule of one word.
//
// Changed against the brief of step 1d, and why:
//   - a new piece is one stored value, not one value for each run: the bytes of a piece are then found by its
//     index, with no column of byte places. The pieces of a run still follow each other in the positions (`Glue`
//     in pieces.rs);
//   - a text field that is empty has no value in the document (today: an empty value), because an empty value is
//     the gap between two runs here.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tantivy::columnar::{Column, StrColumn};
use tantivy::postings::{Postings, SegmentPostings};
use tantivy::schema::{IndexRecordOption, Schema, Value as _};
use tantivy::{DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, TantivyDocument, Term, TERMINATED};

use super::index::{self, Build, Idx, Seg, F};
use super::join::{self, hit, Hits, Mode, Work};
use super::query::{ratio, seqs};
use super::{hash64, plant, run_of, shown, sig_hash, Counts, CutText, Cutter, Opt, Part, Side, Spans, Tok, CASES, END, GAP_MARK, LONG, MIN_WORDS, NONE, PIECES, SHORT, STAY_KINDS};

/// The positions between two runs of new pieces of one text. No phrase of fewer positions matches across it.
// ponytail: a phrase of 4,096 positions or more is not exact; the store would refuse such a phrase.
pub const GAP: u32 = 1 << 12;

/// Step 1f: the positions that the stitch of one seam has for itself in `x_in` / `x_out`. The seam is in the
/// middle of its slot: the words before it are at the positions under `slot * SLOT + SLOT / 2`, the words after it
/// from there on. A stitch holds 8 positions at most on each side, so the words of two slots are 17 positions or
/// more apart: no phrase of 9 positions or fewer matches across two slots.
pub const SLOT: u32 = 32;

/// `PIECES_GAP=<positions>`: another gap, for a measurement of what the gap costs (step 1f: a gap makes every
/// position after it in the text large, and Tantivy packs the positions of a word in blocks of 128 with the bits
/// of the largest one). Never for a result of the design: a phrase of that many positions is then not exact.
pub fn gap() -> u32 {
    static NOW: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    if plant("stay-no-gap") {
        0
    } else {
        *NOW.get_or_init(|| std::env::var("PIECES_GAP").map_or(GAP, |v| v.parse().expect("PIECES_GAP=<positions>")))
    }
}

// ---------- the writer ----------

/// What a span keeps of one text that is cut.
#[derive(Default)]
pub struct Kept {
    /// The values of the text field: the new pieces in order, and an empty value for each gap.
    pub values: Vec<String>,
    /// For each new piece: `end << 1 | gap` (the column `o_in` / `o_out`).
    pub table: Vec<u64>,
    /// The numbers of the new pieces.
    pub new: Vec<u32>,
    /// The numbers of the pointer pieces (a number can be there twice).
    pub pointers: Vec<u32>,
    /// The words of the pointer pieces that the new pieces of this text do not have, each once.
    pub words: String,
    pub words_count: u32,
    pub gaps: u32,
    /// Step 1e: the seams of the text; the stitch of each seam that has a word on both sides (the values of
    /// `x_in` / `x_out`); the stitches whose words alone are not the words of the text at that place.
    pub seams: u32,
    pub stitches: Vec<String>,
    pub stitch_bad: u32,
    /// Step 1f (`first-seams`): the words of the stitches as one value of `x_in` / `x_out` with given positions,
    /// (position, word), in the order of the positions; and how many stitches they are. The stitch of the seam
    /// before piece `i` of a text of `n` pieces is in slot `n - 1 - i` (counted from the end of the text: a text
    /// that is a long history and a little new text has its first seams at its end, so their positions are small).
    pub slots: Vec<(u32, String)>,
    pub slot_stitches: u32,
}

impl Kept {
    /// `toks`: the words of the text after the filters, (position, bytes in `arena`).
    /// `raw`: the words of the text before the filters. `stitch`: step 1e, the positions on each side of a seam
    /// that a stitch holds (0: no stitches).
    ///
    /// A SEAM (`CutText::seam`) is a place where two pieces follow each other in this text and are not next to
    /// each other in the own text of one span. A phrase over a seam is in no span's own text. Its stitch is the
    /// bytes of this text from the first word of the last `stitch` positions before the seam to the last word of
    /// the first `stitch` positions after it. A piece in the middle of a text has 8 positions or more (C2), so a
    /// stitch of 8 lies in the two pieces of its seam, and a phrase of 9 positions or fewer goes over one seam at
    /// most and is then inside the stitch of that seam.
    pub fn new(text: &str, cut: &CutText, arena: &str, toks: &[(u32, u32, u32)], raw: &[Tok], stitch: u32, first_only: bool, cutter: &mut Cutter) -> Kept {
        let mut k = Kept::default();
        for i in (1..cut.ords.len()).filter(|i| cut.seam[i - 1]) {
            k.seams += 1;
            if stitch == 0 {
                continue;
            }
            // The seam is before position `p`: the first position of piece `i`.
            let p = cut.first_pos[i];
            if first_only {
                // Step 1f. Only the first seam of these two pieces in the trace and hour, and with a word on one
                // side or more: a phrase can have its one word of that side further away than the stitch goes.
                if !cut.seam_first[i - 1] && !plant("1f-a-stitch-for-every-seam") {
                    continue;
                }
                let size = stitch - plant("1f-stitch-of-one-less") as u32;
                let (lo, hi) = (p.saturating_sub(size).max(cut.first_pos[i - 1]), (p + size).min(cut.first_pos.get(i + 1).copied().unwrap_or(u32::MAX)));
                let (a, z) = (toks.partition_point(|t| t.0 < lo), toks.partition_point(|t| t.0 < hi));
                if a == z || (plant("1f-no-stitch-after-a-pointer") && !cut.own[i - 1]) {
                    continue;
                }
                let slot = (cut.ords.len() - 1 - i) as u32;
                k.slot_stitches += 1;
                k.slots.extend(toks[a..z].iter().map(|t| (slot * SLOT + SLOT / 2 + t.0 - p, arena[t.1 as usize..t.2 as usize].to_string())));
                continue;
            }
            let (lo, hi) = (p.saturating_sub(stitch - plant("1e-stitch-of-seven") as u32).max(cut.first_pos[i - 1]), (p + stitch - plant("1e-stitch-of-seven") as u32).min(cut.first_pos.get(i + 1).copied().unwrap_or(u32::MAX)));
            let (a, m, z) = (raw.partition_point(|t| t.pos < lo), raw.partition_point(|t| t.pos < p), raw.partition_point(|t| t.pos < hi));
            if a == m || m == z || (plant("1e-no-stitch-after-a-pointer") && !cut.own[i - 1]) {
                continue; // no word on one side: no phrase goes over this seam
            }
            // The tokenizer counts the backslashes before a word (JSON escapes): they go with the first word.
            let mut from = raw[a].from as usize;
            while from > 0 && text.as_bytes()[from - 1] == b'\\' && !plant("1e-stitch-from-its-first-word") {
                from -= 1;
            }
            let to = raw[z - 1].to as usize;
            let alone = cutter.alone(&text[from..to]);
            let here = (raw[z - 1].pos - raw[a].pos + 1, (z - a) as u32, sig_hash(raw[a..z].iter().map(|t| (t.pos - raw[a].pos, t.from - from as u32, t.to - from as u32))));
            k.stitch_bad += (alone != here) as u32;
            k.stitches.push(text[from..to].to_string());
        }
        k.slots.sort_by_key(|x| x.0);
        let (mut base, mut new_at, mut last_own): (u32, usize, Option<usize>) = (0, 0, None);
        for i in 0..cut.ords.len() {
            if !cut.own[i] {
                k.pointers.push(cut.ords[i]);
                continue;
            }
            let (ord, range, positions) = &cut.new[new_at];
            new_at += 1;
            assert!(*ord == cut.ords[i] && *range == cut.ranges[i], "the new pieces of a text are in its order");
            if last_own.is_some_and(|l| l + 1 != i) && gap() > 0 {
                k.values.push(String::new());
                *k.table.last_mut().unwrap() |= 1;
                (base, k.gaps) = (base + gap(), k.gaps + 1);
            }
            if !(k.gaps > 0 && plant("stay-drop-second-run")) {
                k.values.push(text[range.clone()].to_string());
            }
            base += positions;
            k.table.push((base as u64) << 1);
            k.new.push(*ord);
            last_own = Some(i);
        }
        if !k.pointers.is_empty() {
            let piece = |pos: u32| cut.first_pos.partition_point(|p| *p <= pos).saturating_sub(1);
            let word = |t: &(u32, u32, u32)| &arena[t.1 as usize..t.2 as usize];
            let own: HashSet<&str> = toks.iter().filter(|t| cut.own[piece(t.0)]).map(word).collect();
            let first_pointer = cut.own.iter().position(|o| !*o);
            let mut words: BTreeSet<&str> = BTreeSet::new();
            for t in toks {
                let i = piece(t.0);
                if !cut.own[i] && (plant("stay-w-all-words") || !own.contains(word(t))) && !(plant("stay-w-first-pointer-only") && Some(i) != first_pointer) {
                    words.insert(word(t));
                }
            }
            k.words_count = words.len() as u32;
            k.words = words.into_iter().collect::<Vec<_>>().join(" ");
        }
        k
    }
}

// ---------- step 1: the pieces, read in the text of their owners ----------

#[derive(Default)]
pub struct Bits(Vec<u64>);

impl Bits {
    pub(super) fn bytes(&self) -> usize {
        self.0.len() * 8
    }
    pub(super) fn set(&mut self, n: usize) {
        if n / 64 >= self.0.len() {
            self.0.resize(n / 64 + 1, 0);
        }
        self.0[n / 64] |= 1 << (n % 64);
    }
    pub fn has(&self, n: u32) -> bool {
        self.0.get(n as usize / 64).is_some_and(|w| w >> (n % 64) & 1 == 1)
    }
    pub fn count(&self) -> u64 {
        self.0.iter().map(|w| w.count_ones() as u64).sum()
    }
}

/// What a reader makes once for step 1, from the word lists of `r_piece` and from columns. It is not counted in
/// the work of a query; a store would have to bring it up to date at each commit.
#[derive(Default)]
pub struct Pointed {
    /// The pieces that some span names as a pointer: one bit for each piece number.
    pub pieces: Bits,
    /// For each segment, the spans that step 1 must read: a span that has a pointer, or that brings a piece that
    /// some span points to. Every match with a word in a pointer piece has its rarest word in such a span: in a
    /// piece that is pointed to, or in a new piece of a span whose text goes on with a pointer.
    pub spans: Vec<Bits>,
}

impl Pointed {
    pub fn new(s: &Searcher, f: &F) -> Pointed {
        let mut pieces = Bits::default();
        for r in s.segment_readers() {
            let inv = r.inverted_index(f.r_piece).unwrap();
            let mut st = inv.terms().stream().unwrap();
            while st.advance() {
                pieces.set(u64::from_be_bytes(st.key()[..8].try_into().expect("a number term has 8 bytes")) as usize);
            }
        }
        let spans = s
            .segment_readers()
            .iter()
            .map(|r| {
                let ff = r.fast_fields();
                let (p_first, o, rec) = (ff.u64("p_first").unwrap(), [ff.u64("o_in").unwrap(), ff.u64("o_out").unwrap()], [ff.u64("r_in").unwrap(), ff.u64("r_out").unwrap()]);
                let mut bits = Bits::default();
                for doc in 0..r.max_doc() {
                    let own: [u32; 2] = [0, 1].map(|k| o[k].index.value_row_ids(doc).len() as u32);
                    let pointer = (0..2).any(|k| rec[k].values_for_doc(doc).map(|v| run_of(v, f.run_bits).1).sum::<u32>() > own[k]);
                    let pointed = p_first.first(doc).is_some_and(|a| (a as u32..a as u32 + own[0] + own[1]).any(|n| pieces.has(n)));
                    if pointed || (pointer && !plant("stay-read-owners-of-pointed-pieces-only")) {
                        bits.set(doc as usize);
                    }
                }
                bits
            })
            .collect();
        Pointed { pieces, spans }
    }
    pub fn has(&self, n: u32) -> bool {
        self.pieces.has(n)
    }
}

/// The new pieces of one text field of one span, in the positions of the index.
#[derive(Default)]
pub struct Table {
    /// The number of its first piece.
    first: u32,
    /// For each piece: `end << 1 | gap`.
    ends: Vec<u64>,
}

impl Table {
    pub(super) fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
    pub(super) fn end(&self, j: usize) -> u32 {
        (self.ends[j] >> 1) as u32
    }
    pub(super) fn start(&self, j: usize) -> u32 {
        match j {
            0 => 0,
            _ => self.end(j - 1) + if self.ends[j - 1] & 1 == 1 && !plant("stay-table-without-gaps") { gap() } else { 0 },
        }
    }
    pub(super) fn len(&self, j: usize) -> u32 {
        self.end(j) - self.start(j)
    }
    /// The piece that holds position `q`.
    pub(super) fn at(&self, q: u32) -> Option<usize> {
        let j = self.ends.partition_point(|v| (*v >> 1) as u32 <= q);
        (j < self.ends.len() && self.start(j) <= q).then_some(j)
    }
    /// The piece whose first position is `s`.
    fn starting_at(&self, s: i64) -> Option<usize> {
        u32::try_from(s).ok().and_then(|s| self.at(s).filter(|j| self.start(*j) == s))
    }
    /// The piece whose last position is `e - 1`.
    fn ending_at(&self, e: i64) -> Option<usize> {
        let e = u32::try_from(e).ok()?;
        let j = self.ends.partition_point(|v| ((*v >> 1) as u32) < e);
        (j < self.ends.len() && self.end(j) == e && self.start(j) < e).then_some(j)
    }
    pub(super) fn num(&self, j: usize) -> u32 {
        self.first + j as u32
    }
}

pub(super) struct Cols {
    pub p_first: Column<u64>,
    pub o: [Column<u64>; 2],
    pub r: [Column<u64>; 2],
    pub trace: Column<u64>,
    pub trace_id: StrColumn,
}

impl Cols {
    pub(super) fn open(reader: &tantivy::SegmentReader) -> Cols {
        let ff = reader.fast_fields();
        Cols { p_first: ff.u64("p_first").unwrap(), o: [ff.u64("o_in").unwrap(), ff.u64("o_out").unwrap()], r: [ff.u64("r_in").unwrap(), ff.u64("r_out").unwrap()], trace: ff.u64("trace_num").unwrap(), trace_id: ff.str("trace_id").unwrap().expect("a span has the id of its trace") }
    }

    /// The table of text field `fi` (0: input, 1: output) of a span. Empty: the text is not cut.
    pub(super) fn table(&self, doc: DocId, fi: usize, w: &mut Work) -> Table {
        let mut table = Table::default();
        self.table_into(doc, fi, w, &mut table);
        table
    }

    /// `table`, into a table that is used again (no new list for each span).
    pub(super) fn table_into(&self, doc: DocId, fi: usize, w: &mut Work, table: &mut Table) {
        w.piece_columns += 1;
        table.ends.clear();
        table.ends.extend(self.o[fi].values_for_doc(doc));
        if table.ends.is_empty() {
            return;
        }
        let mut first = self.p_first.first(doc).expect("a span with new pieces has the number of the first") as u32;
        if fi == 1 && !plant("stay-output-numbers-from-first") {
            first += self.o[0].index.value_row_ids(doc).len() as u32;
        }
        w.piece_columns += table.ends.len() as u64 + 1 + fi as u64;
        table.first = first;
    }

    /// Piece `j` of a text of a span is at the border of a run of its new pieces, and a POINTER piece is on its
    /// other side (`after`: after it; else before it). False: a new piece of the span is there, or the text ends
    /// there. Inside the text of a span, the table says it (a gap is where pointers are). At the two ends of its
    /// new pieces, the recipe says it: the text goes on there only with pointers.
    fn pointer_next_to(&self, doc: DocId, fi: usize, table: &Table, j: usize, after: bool, run_bits: u32, w: &mut Work) -> bool {
        let last = table.ends.len() - 1;
        match (after, j) {
            (true, j) if j < last => table.ends[j] & 1 == 1,
            (false, j) if j > 0 => table.ends[j - 1] & 1 == 1,
            _ if plant("stay-no-pointer-at-the-ends") => false,
            _ => {
                w.recipe_values += 1;
                let rows = self.r[fi].index.value_row_ids(doc);
                let (a, n) = run_of(self.r[fi].values.get_val(if after { rows.end - 1 } else { rows.start }), run_bits);
                table.num(j) != if after { a + n - 1 } else { a }
            }
        }
    }
}

/// The words of the part, the rarest first (by the spans that have them in their own text, in these segments).
/// The first is the anchor of step 1. It must be the same word in every segment of a search.
pub fn order(s: &Searcher, f: &F, segs: &[SegmentOrdinal], part: &Part, w: &mut Work) -> Vec<usize> {
    let mut df = vec![0u64; part.words.len()];
    if part.words.len() > 1 {
        for &ord in segs {
            for field in [f.input, f.output] {
                let inv = s.segment_reader(ord).inverted_index(field).unwrap();
                for (i, (_, x)) in part.words.iter().enumerate() {
                    w.lookups += 1;
                    df[i] += inv.doc_freq(&Term::from_field_text(field, x)).unwrap() as u64;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..part.words.len()).collect();
    order.sort_by_key(|i| (df[*i], *i));
    order
}

/// What a piece is for a phrase, when it is before or after a piece at a border.
enum Side1 {
    /// It ends with the words before offset k.
    Left(u32),
    /// It starts with the words from offset k on.
    Right(u32),
    /// It lies inside the phrase: it starts at offset k and has n positions.
    Middle(u32, u32),
}

pub struct Step1<'a> {
    s: &'a Searcher,
    f: &'a F,
    pointed: &'a Pointed,
    cols: HashMap<SegmentOrdinal, Rc<Cols>>,
    /// The id of each trace that has a piece at a border, by its number.
    ids: HashMap<u64, String>,
    /// For `borders`: the open list of each word of the part, by (segment, text field, word).
    /// With each: the last span it was asked for.
    lists: HashMap<(SegmentOrdinal, usize, usize), (Option<SegmentPostings>, DocId)>,
}

/// One text of a span that `borders` looks at: its table, and the places of the words of the part in it (`None`:
/// the word was not asked for in this trace yet).
struct Text {
    ord: SegmentOrdinal,
    doc: DocId,
    fi: usize,
    table: Table,
    places: Vec<Option<Vec<u32>>>,
}

impl<'a> Step1<'a> {
    pub fn new(s: &'a Searcher, f: &'a F, pointed: &'a Pointed) -> Step1<'a> {
        Step1 { s, f, pointed, cols: HashMap::new(), ids: HashMap::new(), lists: HashMap::new() }
    }

    fn cols(&mut self, ord: SegmentOrdinal) -> Rc<Cols> {
        let s = self.s;
        self.cols
            .entry(ord)
            .or_insert_with(|| Rc::new(Cols::open(s.segment_reader(ord))))
            .clone()
    }

    /// Step 1 in one segment: the list of the rarest word of the part (`order[0]`), with its positions, in the
    /// text of the spans of the segment.
    ///
    /// A match of the part in a text has this word in exactly one piece. Let the word be at position `q` of a
    /// span's text, in the piece of positions `s .. e`, and at offset `o` of the part. Then offset 0 of the part is
    /// at `a = q - o`, and its last offset at `b = a + len - 1`:
    ///   - s <= a and b < e: the match is inside the piece. It is kept when some span points to the piece (the
    ///     span that has the piece as its own is found by the plain query);
    ///   - a < s: the piece starts at offset `k_in = s - a` of the part;
    ///   - b >= e: the next piece starts at offset `k_out = e - a`.
    /// The other words of the part that the piece holds are checked at their places. The pieces before and after
    /// a piece at a border are looked for by `borders`, in the spans of its trace.
    ///
    /// A piece at a border that NO span points to is in one text only: the text of its own span. When the piece on
    /// its other side there is a new piece of that span too, the two are in one run and the plain query finds the
    /// match; when the text ends there, there is no match. So such a piece asks for nothing, and is kept only when
    /// a pointer piece is on its other side. This holds for a part of under 10 positions, which crosses one border
    /// at most (C2); a longer part can go on over a new piece into a pointer, so its pieces always ask.
    pub fn one(&mut self, ord: SegmentOrdinal, part: &Part, order: &[usize], w: &mut Work) -> Hits {
        let mut hits = Hits::default();
        w.step1_segments += 1;
        let (reader, cols) = (self.s.segment_reader(ord), self.cols(ord));
        let (len, anchor) = (part.len as i64, order[0]);
        let o_star = part.words[anchor].0 as i64;
        let mut at = Vec::new();
        for (fi, field) in [self.f.input, self.f.output].into_iter().enumerate() {
            let inv = reader.inverted_index(field).unwrap();
            w.lookups += 1;
            let Some(mut p) = inv.read_postings(&Term::from_field_text(field, &part.words[anchor].1), IndexRecordOption::WithFreqsAndPositions).unwrap() else { continue };
            // The lists of the other words, opened when the first piece asks; and their places in the span that is
            // read now (`None`: not asked yet).
            let mut others: Vec<Option<Option<SegmentPostings>>> = part.words.iter().map(|_| None).collect();
            let mut other_at: Vec<Option<Vec<u32>>> = part.words.iter().map(|_| None).collect();
            while p.doc() != TERMINATED {
                let doc = p.doc();
                w.entries += 1;
                if !self.pointed.spans[ord as usize].has(doc) {
                    p.advance();
                    continue; // no match with a pointer piece has this span's text in it
                }
                w.positions += p.term_freq() as u64;
                other_at.iter_mut().for_each(|x| *x = None);
                let table = cols.table(doc, fi, w);
                if table.ends.is_empty() {
                    p.advance();
                    continue; // a text that is not cut: the plain query has it
                }
                p.positions(&mut at);
                for &q in &at {
                    let Some(j) = table.at(q) else { continue };
                    let (s, e, num) = (table.start(j) as i64, table.end(j) as i64, table.num(j));
                    let a = q as i64 - o_star;
                    let b = a + len - 1;
                    let inside = s <= a && b < e;
                    if inside && !self.pointed.has(num) {
                        continue;
                    }
                    // The other words of the part that this piece must hold, each at its place.
                    let own = order[1..].iter().all(|&i| {
                        let x = a + part.words[i].0 as i64;
                        if x < s || x >= e || plant("anchor-no-own-words") {
                            return true;
                        }
                        let places = other_at[i].get_or_insert_with(|| {
                            let list = others[i].get_or_insert_with(|| {
                                w.lookups += 1;
                                inv.read_postings(&Term::from_field_text(field, &part.words[i].1), IndexRecordOption::WithFreqsAndPositions).unwrap()
                            });
                            let mut places = Vec::new();
                            if let Some(list) = list {
                                w.entries += 1;
                                if list.doc() < doc {
                                    list.seek(doc);
                                }
                                if list.doc() == doc {
                                    w.positions += list.term_freq() as u64;
                                    list.positions(&mut places);
                                }
                            }
                            places
                        });
                        places.binary_search(&(x as u32)).is_ok()
                    });
                    if !own {
                        continue;
                    }
                    w.pieces_found += 1;
                    let key = hit(0, num as u64);
                    if inside {
                        hits.inside.push(key);
                        continue;
                    }
                    if plant("stay-border-of-pointed-only") && !self.pointed.has(num) {
                        continue;
                    }
                    let k_in = if a < s { (s - a) as u32 } else { 0 };
                    let k_out = if b >= e { (e - a) as u32 - plant("anchor-border-early") as u32 } else { part.len };
                    if !self.pointed.has(num) && (part.len < MIN_WORDS + 2 || plant("stay-own-run-rule-for-long-parts")) {
                        let pointer = |after: bool, w: &mut Work| cols.pointer_next_to(doc, fi, &table, j, after, self.f.run_bits, w);
                        if (k_in > 0 && !pointer(false, w)) || (k_out < part.len && !pointer(true, w)) {
                            w.pieces_found -= 1;
                            continue;
                        }
                    }
                    // Its trace: the pieces on its other sides are in the spans of that trace.
                    w.piece_columns += 2;
                    let trace = cols.trace.first(doc).expect("a span has the number of its trace");
                    self.ids.entry(trace).or_insert_with(|| {
                        let mut id = String::new();
                        cols.trace_id.ord_to_str(cols.trace_id.term_ords(doc).next().expect("a span has the id of its trace"), &mut id).unwrap();
                        id
                    });
                    if k_in > 0 {
                        hits.need_before.push((k_in, trace));
                    }
                    if k_out < part.len {
                        hits.need_after.push((k_out, trace));
                    }
                    match (k_in > 0, k_out < part.len) {
                        (false, _) => hits.left.push((k_out, key)),
                        (true, false) => hits.right.push((k_in, key)),
                        (true, true) => hits.middle.push((k_in, key, (e - s) as u32)),
                    }
                }
                p.advance();
            }
        }
        hits
    }

    /// The spans of a trace in the segments `near`.
    fn trace_docs(&mut self, near: &[SegmentOrdinal], trace: u64, w: &mut Work) -> Vec<(SegmentOrdinal, DocId)> {
        let term = Term::from_field_text(self.f.trace_id, &self.ids[&trace]);
        let mut out = Vec::new();
        for &ord in near {
            w.lookups += 1;
            if let Some(mut p) = self.s.segment_reader(ord).inverted_index(self.f.trace_id).unwrap().read_postings(&term, IndexRecordOption::Basic).unwrap() {
                while p.doc() != TERMINATED {
                    out.push((ord, p.doc()));
                    p.advance();
                }
            }
        }
        w.trace_entries += out.len() as u64;
        out
    }

    /// The positions of word `wi` of the part in text field `fi` of a span. The spans are asked for in the order of
    /// their numbers; a list is opened again for a span before the one it is at.
    fn places(&mut self, ord: SegmentOrdinal, doc: DocId, fi: usize, wi: usize, part: &Part, w: &mut Work) -> Vec<u32> {
        let (s, field) = (self.s, [self.f.input, self.f.output][fi]);
        let open = |w: &mut Work| {
            w.lookups += 1;
            s.segment_reader(ord).inverted_index(field).unwrap().read_postings(&Term::from_field_text(field, &part.words[wi].1), IndexRecordOption::WithFreqsAndPositions).unwrap()
        };
        let (list, last) = self.lists.entry((ord, fi, wi)).or_insert_with(|| (open(w), 0));
        if list.is_some() && *last > doc {
            *list = open(w);
        }
        *last = doc;
        let mut out = Vec::new();
        if let Some(l) = list {
            w.entries += 1;
            if l.doc() < doc {
                l.seek(doc);
            }
            if l.doc() == doc {
                w.positions += l.term_freq() as u64;
                l.positions(&mut out);
            }
        }
        out
    }

    /// The places of word `wi` in every text of the trace, read when the word is first asked for (the texts are in
    /// the order of their spans, so each list goes forward).
    fn load(&mut self, texts: &mut [Text], wi: usize, part: &Part, w: &mut Work) {
        if texts.first().is_some_and(|t| t.places[wi].is_none()) {
            for t in texts.iter_mut() {
                t.places[wi] = Some(self.places(t.ord, t.doc, t.fi, wi, part, w));
            }
        }
    }

    /// The words of the part with offsets `from .. to` are in text `ti` at `a + offset`.
    #[allow(clippy::too_many_arguments)]
    fn fits(&mut self, texts: &mut [Text], ti: usize, part: &Part, a: i64, from: u32, to: u32, w: &mut Work) -> bool {
        (0..part.words.len()).filter(|i| (from..to).contains(&part.words[*i].0)).all(|i| {
            self.load(texts, i, part, w);
            let x = a + part.words[i].0 as i64;
            x >= 0 && texts[ti].places[i].as_ref().unwrap().binary_search(&(x as u32)).is_ok()
        })
    }

    /// The pieces of text `ti` that can stand after (`after`) or before a piece at a border, where the border is
    /// at offset `k` of the part: (the number of the piece, what it is).
    ///   after:  the piece starts at offset k. The first word of the part from k on says where: each of its places
    ///           gives one place for offset 0, and the piece must start there plus k.
    ///   before: the piece ends at offset k - 1. The last word of the part before k says where.
    /// A piece that holds no word of the part (the part has 8 offsets or more with no word, C2) fits anywhere.
    #[allow(clippy::too_many_arguments)]
    fn neighbours(&mut self, after: bool, k: u32, texts: &mut [Text], ti: usize, part: &Part, w: &mut Work) -> Vec<(u32, Side1)> {
        let mut out = Vec::new();
        let middle = |n: u32| n >= MIN_WORDS && !plant("no-middle");
        let pieces = texts[ti].table.ends.len();
        if after {
            let (wi, o_f) = part.words.iter().enumerate().filter(|x| x.1 .0 >= k).map(|(i, x)| (i, x.0)).min_by_key(|x| x.1).expect("the last word of a part is at its last offset");
            self.load(texts, wi, part, w);
            for x in texts[ti].places[wi].clone().unwrap() {
                let a = x as i64 - o_f as i64;
                let Some(j) = texts[ti].table.starting_at(a + k as i64) else { continue };
                let (n, num) = (texts[ti].table.len(j), texts[ti].table.num(j));
                if !self.fits(texts, ti, part, a, k, (k + n).min(part.len), w) {
                    continue;
                }
                if k + n >= part.len {
                    out.push((num, Side1::Right(k)));
                } else if middle(n) {
                    out.push((num, Side1::Middle(k, n)));
                }
            }
            if o_f - k >= MIN_WORDS {
                let t = &texts[ti].table;
                out.extend((0..pieces).filter(|j| middle(t.len(*j)) && t.len(*j) <= o_f - k).map(|j| (t.num(j), Side1::Middle(k, t.len(j)))));
            }
        } else {
            let (wi, o_l) = part.words.iter().enumerate().filter(|x| x.1 .0 < k).map(|(i, x)| (i, x.0)).max_by_key(|x| x.1).expect("the first word of a part is at offset 0");
            self.load(texts, wi, part, w);
            for x in texts[ti].places[wi].clone().unwrap() {
                let a = x as i64 - o_l as i64;
                let Some(j) = texts[ti].table.ending_at(a + k as i64) else { continue };
                let (s, n, num) = (texts[ti].table.start(j) as i64, texts[ti].table.len(j), texts[ti].table.num(j));
                if !self.fits(texts, ti, part, a, (s - a).max(0) as u32, k, w) {
                    continue;
                }
                if a >= s {
                    out.push((num, Side1::Left(k)));
                } else if middle(n) {
                    out.push((num, Side1::Middle((s - a) as u32, n)));
                }
            }
            if k - 1 - o_l >= MIN_WORDS {
                let t = &texts[ti].table;
                out.extend((0..pieces).filter(|j| middle(t.len(*j)) && t.len(*j) <= k - 1 - o_l).map(|j| (t.num(j), Side1::Middle(k - t.len(j), t.len(j)))));
            }
        }
        out
    }

    /// The pieces before and after the pieces at a border, in the spans of their traces, in the segments `near`
    /// (a span uses pieces of its own trace and hour only). A piece that lies inside the part asks for the piece on
    /// its other side again.
    pub fn borders(&mut self, near: &[SegmentOrdinal], part: &Part, hits: &mut Hits, w: &mut Work) {
        // trace -> [before, after]: the offsets of the borders
        let mut need: BTreeMap<u64, [BTreeSet<u32>; 2]> = BTreeMap::new();
        for (k, t) in std::mem::take(&mut hits.need_before) {
            need.entry(t).or_default()[0].insert(k);
        }
        for (k, t) in std::mem::take(&mut hits.need_after) {
            need.entry(t).or_default()[1].insert(k);
        }
        let mut middles: HashSet<(u32, u64)> = hits.middle.iter().map(|m| (m.0, m.1)).collect();
        for (trace, mut need) in need {
            // The texts of the spans of the trace that have new pieces.
            let mut texts: Vec<Text> = Vec::new();
            for (ord, doc) in self.trace_docs(near, trace, w) {
                let cols = self.cols(ord);
                for fi in 0..2 {
                    let table = cols.table(doc, fi, w);
                    if !table.ends.is_empty() {
                        texts.push(Text { ord, doc, fi, table, places: part.words.iter().map(|_| None).collect() });
                    }
                }
            }
            let mut done: HashSet<(bool, u32)> = HashSet::new();
            loop {
                let after = need[0].is_empty();
                let Some(k) = need[after as usize].pop_first() else { break };
                if !done.insert((after, k)) {
                    continue;
                }
                for ti in 0..texts.len() {
                    for (num, side) in self.neighbours(after, k, &mut texts, ti, part, w) {
                        w.pieces_found += 1;
                        let key = hit(0, num as u64);
                        match side {
                            Side1::Left(k) => hits.left.push((k, key)),
                            Side1::Right(k) => hits.right.push((k, key)),
                            Side1::Middle(s, n) if middles.insert((s, key)) => {
                                hits.middle.push((s, key, n));
                                need[after as usize].insert(if after { s + n } else { s });
                            }
                            Side1::Middle(..) => {}
                        }
                    }
                }
            }
        }
    }
}

// ---------- the index: checks and bytes ----------

/// Builds the text of EVERY span again from the index and compares it with the file. A piece of the span's own
/// is a value of its document; a pointer piece is a value of the document of its owner (the span whose numbers
/// hold it; a store finds it among the spans of the trace). Also: how many other span documents a span needs.
fn read_back(idx: &Idx, f: &F, segs: &[Seg], spans: &Spans) -> Value {
    let s = &idx.searcher;
    struct C {
        p_first: Column<u64>,
        o: [Column<u64>; 2],
        started_at: Column<i64>,
    }
    let cols: Vec<C> = s
        .segment_readers()
        .iter()
        .map(|r| {
            let ff = r.fast_fields();
            C { p_first: ff.u64("p_first").unwrap(), o: [ff.u64("o_in").unwrap(), ff.u64("o_out").unwrap()], started_at: ff.i64("started_at").unwrap() }
        })
        .collect();
    let count = |so: usize, doc: DocId| -> [u64; 2] { [0, 1].map(|k| cols[so].o[k].index.value_row_ids(doc).len() as u64) };
    // (first number, pieces, segment, document) of every span that brings pieces
    let mut owners: Vec<(u64, u64, u32, DocId)> = Vec::new();
    for (so, r) in s.segment_readers().iter().enumerate() {
        for doc in 0..r.max_doc() {
            if let Some(first) = cols[so].p_first.first(doc) {
                let n = count(so, doc);
                owners.push((first, n[0] + n[1], so as u32, doc));
            }
        }
    }
    owners.sort_unstable();
    let owner_of = |ord: u64| -> Option<(u32, DocId, u64)> {
        let o = owners[..owners.partition_point(|o| o.0 <= ord)].last()?;
        (ord < o.0 + o.1).then_some((o.2, o.3, ord - o.0))
    };
    // The new pieces of a document: [input, output]. A text that is not cut has no piece: its one value is the text.
    let pieces_of = |so: u32, doc: DocId, d: &TantivyDocument| -> [Vec<String>; 2] {
        let n = count(so as usize, doc);
        [(f.input, n[0]), (f.output, n[1])].map(|(field, n)| d.get_all(field).filter_map(|v| v.as_str()).filter(|x| n > 0 && !x.is_empty()).map(str::to_string).collect())
    };
    fn take(p: &[Vec<String>; 2], i: u64) -> Option<&String> {
        let n_in = p[0].len() as u64;
        if i < n_in {
            p[0].get(i as usize)
        } else {
            p[1].get((i - n_in) as usize)
        }
    }
    let mut cache: HashMap<(u32, DocId), Rc<[Vec<String>; 2]>> = HashMap::new();
    let mut cache_trace = u64::MAX;
    let (mut read, mut differ, mut missing, mut out_of_scope, mut named, mut pointers) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut others_per_span: Vec<u32> = Vec::new();
    for (so, seg) in segs.iter().enumerate() {
        for doc in 0..seg.seq.len() as DocId {
            let seq = seg.seq[doc as usize];
            assert!(seq != NONE, "an index of step 1d has span documents only");
            let trace = seg.trace_num.first(doc).unwrap();
            if trace != cache_trace || cache.len() > 4096 {
                cache.clear();
                cache_trace = trace;
            }
            let d: TantivyDocument = s.doc(DocAddress::new(so as u32, doc)).unwrap();
            let own = Rc::new(pieces_of(so as u32, doc, &d));
            cache.insert((so as u32, doc), own.clone());
            let hour = cols[so].started_at.first(doc).unwrap().div_euclid(3_600_000);
            let (first, n_own) = (cols[so].p_first.first(doc), (own[0].len() + own[1].len()) as u64);
            let want = spans.text[seq as usize];
            let mut others: HashSet<(u32, DocId)> = HashSet::new();
            for (which, (col, (field, end))) in [&seg.r_in, &seg.r_out].into_iter().zip([(f.input, f.r_in_end), (f.output, f.r_out_end)]).enumerate() {
                let stored = |field| d.get_first(field).and_then(|v| v.as_str()).unwrap_or("");
                let runs: Vec<u64> = col.values_for_doc(doc).collect();
                let mut text = String::new();
                if runs.is_empty() {
                    text.push_str(stored(field));
                }
                for run in &runs {
                    let (a, n) = run_of(*run, f.run_bits);
                    for ord in a as u64..(a + n) as u64 {
                        named += 1;
                        let piece = match first.filter(|p| (*p..*p + n_own).contains(&ord)) {
                            Some(p) => take(&own, ord - p).cloned(),
                            None => owner_of(ord).and_then(|(so2, doc2, i)| {
                                pointers += 1;
                                others.insert((so2, doc2));
                                let p = cache.entry((so2, doc2)).or_insert_with(|| Rc::new(pieces_of(so2, doc2, &s.doc(DocAddress::new(so2, doc2)).unwrap()))).clone();
                                // The owner is a span of the same trace and hour.
                                let same = segs[so2 as usize].trace_num.first(doc2) == Some(trace) && cols[so2 as usize].started_at.first(doc2).unwrap().div_euclid(3_600_000) == hour;
                                out_of_scope += !same as u64;
                                take(&p, i).cloned()
                            }),
                        };
                        match piece {
                            Some(p) => text.push_str(&p),
                            None => missing += 1,
                        }
                    }
                }
                if !runs.is_empty() {
                    text.push_str(stored(end));
                }
                differ += (hash64(&text) != [want.0, want.1][which]) as u64;
            }
            read += 1;
            others_per_span.push(others.len() as u32);
        }
    }
    others_per_span.sort_unstable();
    let at = |share: f64| others_per_span.get(((others_per_span.len() as f64 * share) as usize).min(others_per_span.len().saturating_sub(1))).copied().unwrap_or(0);
    json!({
        "what": "The input and the output of EVERY span built again from the index and compared with the file (a hash of the text). `other_span_documents_a_span_needs`: the documents of other spans that hold a piece of the span (its own document is not counted).",
        "spans_read": read, "texts_that_differ": differ, "pieces_not_found": missing, "pointer_pieces_whose_owner_is_not_of_the_same_trace_and_hour": out_of_scope,
        "pieces_named": named, "pointer_pieces_read": pointers,
        "other_span_documents_a_span_needs": {
            "median": at(0.5), "p90": at(0.9), "p99": at(0.99), "max": others_per_span.last().copied().unwrap_or(0),
            "mean": (others_per_span.iter().map(|n| *n as f64).sum::<f64>() / others_per_span.len().max(1) as f64 * 100.0).round() / 100.0,
            "spans_that_need_none": others_per_span.partition_point(|n| *n == 0),
        },
    })
}

/// The gap marks of the index against the tables: in each text field of each span, the positions of the mark are
/// the ends of the pieces that a gap follows. A gap is after everything before it, so this checks the positions of
/// the pieces as Tantivy counted them against the positions that the writer put into `o_in` / `o_out`.
fn check_gaps(idx: &Idx, f: &F) -> Value {
    let (mut marks, mut flags, mut docs, mut differ) = (0u64, 0u64, 0u64, 0u64);
    let mut at = Vec::new();
    for reader in idx.searcher.segment_readers() {
        for (field, name) in [(f.input, "o_in"), (f.output, "o_out")] {
            let o = reader.fast_fields().u64(name).unwrap();
            flags += (0..reader.max_doc()).flat_map(|doc| o.values_for_doc(doc)).map(|v| v & 1).sum::<u64>();
            let Some(mut p) = reader.inverted_index(field).unwrap().read_postings(&Term::from_field_text(field, GAP_MARK), IndexRecordOption::WithFreqsAndPositions).unwrap() else { continue };
            while p.doc() != TERMINATED {
                p.positions(&mut at);
                let want: Vec<u32> = o.values_for_doc(p.doc()).filter(|v| v & 1 == 1).map(|v| (v >> 1) as u32).collect();
                (docs, marks, differ) = (docs + 1, marks + at.len() as u64, differ + (at != want) as u64);
                p.advance();
            }
        }
    }
    json!({"texts_with_a_gap": docs, "gap_marks_in_the_index": marks, "gaps_in_the_tables": flags, "texts_whose_gap_places_differ": differ})
}

/// The bytes of the lists and positions of a mark in `input` and `output`.
fn mark_bytes(idx: &Idx, f: &F, mark: &str) -> Value {
    let (mut lists, mut places, mut entries) = (0u64, 0u64, 0u64);
    for seg in idx.searcher.segment_readers() {
        for field in [f.input, f.output] {
            if let Some(info) = seg.inverted_index(field).unwrap().get_term_info(&Term::from_field_text(field, mark)).unwrap() {
                (lists, places, entries) = (lists + info.postings_range.len() as u64, places + info.positions_range.len() as u64, entries + info.doc_freq as u64);
            }
        }
    }
    json!({"list_entries": entries, "list_bytes": lists, "position_bytes": places})
}

#[allow(clippy::too_many_arguments)]
pub fn finish(opt: &Opt, _schema: &Schema, f: &F, mut pieces: Build, mut today: Option<Build>, spans: &Spans, c: Counts, bad: Vec<Value>) -> Value {
    assert!(opt.today_from.is_none(), "`stay` builds its own control index");
    pieces.commit(true);
    today.iter_mut().for_each(|t| t.commit(true));
    let mut stop: Vec<String> = Vec::new();
    if c.c1_bad_texts > 0 {
        stop.push(format!("{} texts whose words or positions change with the cut (C1)", c.c1_bad_texts));
    }
    if c.c2_bad_pieces > 0 {
        stop.push(format!("{} pieces that are not the last of their text and have under 8 positions (C2)", c.c2_bad_pieces));
    }
    if c.stitch_bad > 0 {
        stop.push(format!("{} stitches whose words alone are not the words of the text at that place", c.stitch_bad));
    }
    eprintln!("check: the recipes, before the merges");
    let unmerged = Idx { dir: pieces.dir.clone(), searcher: pieces.index.reader().unwrap().searcher() };
    let recipes_before = index::check_recipes(&unmerged.segs(&spans.by_id), spans);
    drop(unmerged);
    eprintln!("merge");
    let (pieces, segments_before, groups_merged) = pieces.merge();
    let today = today.map(|t| t.merge().0);
    let segs = pieces.segs(&spans.by_id);
    eprintln!("check: the recipes after the merges, the gaps, and every text read back");
    let recipes_after = index::check_recipes(&segs, spans);
    let gaps = check_gaps(&pieces, f);
    let back = read_back(&pieces, f, &segs, spans);
    for (v, key) in [
        (&recipes_before, "spans_whose_recipe_differs"), (&recipes_after, "spans_whose_recipe_differs"), (&back, "texts_that_differ"), (&back, "pieces_not_found"),
        (&back, "pointer_pieces_whose_owner_is_not_of_the_same_trace_and_hour"), (&gaps, "texts_whose_gap_places_differ"),
    ] {
        if v[key].as_u64() != Some(0) {
            stop.push(format!("{key}: {}", v[key]));
        }
    }
    if gaps["gap_marks_in_the_index"] != gaps["gaps_in_the_tables"] {
        stop.push(format!("{} gap marks in the index, {} gaps in the tables", gaps["gap_marks_in_the_index"], gaps["gaps_in_the_tables"]));
    }
    if recipes_after["spans_checked"].as_u64() != Some(c.spans) || back["spans_read"].as_u64() != Some(c.spans) {
        stop.push(format!("{} spans in the index, {} read back, {} in the file", recipes_after["spans_checked"], back["spans_read"], c.spans));
    }

    eprintln!("measure: bytes");
    let raw = c.file_bytes - c.file_text_bytes + c.text_bytes;
    // One index: its files, what Tantivy says of it by kind and field, and its stored documents written again
    // with each doc store setting.
    let measure = |idx: &Idx, segs: &[Seg], fields: &[(&str, tantivy::schema::Field)]| -> Value {
        let (files, u, st) = (index::files(&idx.dir), index::usage(&idx.searcher), index::stored(idx, segs));
        let total = index::sum(&files);
        json!({"bytes": total, "bytes_per_raw": total as f64 / raw as f64, "bytes_with_other_doc_store_settings": index::other_settings(total, &files, &st), "files": files, "tantivy": u,
            "stored_documents_bytes_before_compression": st["span_documents_bytes_before_compression"], "text_fields": index::text_counts(&idx.searcher, fields)})
    };
    let mut text_fields = vec![("input", f.input), ("output", f.output), ("w_in", f.w_in.unwrap()), ("w_out", f.w_out.unwrap())];
    text_fields.extend([("x_in", f.x_in), ("x_out", f.x_out)].into_iter().filter_map(|(n, x)| x.map(|x| (n, x))));
    let mut p = measure(&pieces, &segs, &text_fields);
    let t = today.as_ref().map_or(Value::Null, |today| measure(today, &today.segs(&spans.by_id), &[("input", f.input), ("output", f.output)]));
    let b = |kind: &str, field: &str| index::bytes_of(&p["tantivy"], kind, field);
    let index_of = |field: &str| json!({"span_lists": b("span_lists", field), "positions": b("positions", field), "word_lists": b("word_lists", field)});
    let three = |field: &str| b("span_lists", field) + b("positions", field) + b("word_lists", field);
    let (total, store) = (p["bytes"].as_u64().unwrap(), p["files"]["store"].as_u64().unwrap_or(0));
    let own_text = three("input") + three("output");
    let words = three("w_in") + three("w_out");
    let recipes = b("columns", "r_in") + b("columns", "r_out");
    let tables = b("columns", "o_in") + b("columns", "o_out") + b("columns", "p_first");
    let pointers = b("span_lists", "r_piece") + b("word_lists", "r_piece");
    let stitches = three("x_in") + three("x_out");
    p["parts"] = json!({
        "stitches": {"what": "Step 1e: the lists, positions and word lists of `x_in` and `x_out` (the words around each seam; not stored). 0 on an index of step 1d.", "x_in": index_of("x_in"), "x_out": index_of("x_out"), "sum": stitches},
        "what": "Real bytes of the span index of step 1d, by part. `stored_documents`: its .store files (the new pieces of each span, the end bytes, the other stored fields). `own_text_index`: the lists, positions and word lists of `input` and `output` (the new pieces, and the texts that are not cut). `words_fields`: `w_in` and `w_out`. `recipe_columns`: `r_in`, `r_out`. `piece_tables`: the columns `o_in`, `o_out`, `p_first`. `pointer_terms`: the lists and word lists of `r_piece`. `rest`: everything else (the other fields of a span, file ends). The marks (the end mark after a word too long to index, the gap mark) are inside `own_text_index`.",
        "total": total, "stored_documents": store,
        "own_text_index": {"input": index_of("input"), "output": index_of("output"), "sum": own_text},
        "words_fields": {"w_in": index_of("w_in"), "w_out": index_of("w_out"), "sum": words},
        "recipe_columns": {"r_in": b("columns", "r_in"), "r_out": b("columns", "r_out"), "sum": recipes},
        "piece_tables": {"o_in": b("columns", "o_in"), "o_out": b("columns", "o_out"), "p_first": b("columns", "p_first"), "sum": tables},
        "pointer_terms": {"r_piece_lists": b("span_lists", "r_piece"), "r_piece_word_lists": b("word_lists", "r_piece"), "sum": pointers},
        "marks": {"end_mark": mark_bytes(&pieces, f, END), "gap_mark": mark_bytes(&pieces, f, GAP_MARK)},
        "rest": total - store - own_text - words - recipes - tables - pointers - stitches,
    });
    let pointed = Pointed::new(&pieces.searcher, f);
    let (pointed, spans_step_1_reads) = (pointed.pieces.count(), pointed.spans.iter().map(Bits::count).sum::<u64>());
    json!({
        "what": "magpie-bench pieces ... stay (bench/magpie/src/pieces/stay.rs): step 1d of ANU-72 built as a throw-away Tantivy index with the store's tokenizer and schema. A new piece stays in the span that brings it; a piece that an earlier span of the trace and hour holds is a pointer. `today_index` is the control: the same spans with their whole texts, built by this program with the same commits and merges. Real bytes and counted work. No times. The traces index of a store is not built here.",
        // The folder of the data set and the file: not the whole path of the machine.
        "data": opt.name, "file": Path::new(&opt.file).components().rev().take(2).collect::<Vec<_>>().into_iter().rev().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"), "full_history": opt.full,
        "settings": {"zstd_level": opt.zstd, "block_bytes": opt.block, "piece_target_bytes": opt.target, "inline_under_bytes": super::INLINE_UNDER, "min_positions_of_a_middle_piece": MIN_WORDS, "known_end_piece_rule": opt.known_end,
            "recipe_value": format!("first * 2^{} + count - 1", opt.run_bits), "gap_positions": gap(), "stitch_positions_on_each_side_of_a_seam": opt.stitch,
            "a_stitch_only_for_the_first_seam_of_two_pieces_in_a_trace_and_hour": opt.seam_first, "a_run_of_pointer_pieces_under_these_bytes_stays_own_text": opt.own_under, "commit_every_text_bytes": opt.commit_bytes, "one_segment_per_text_bytes": opt.group_bytes, "indexing_threads": 1},
        "raw_bytes": raw,
        "stop": stop,
        "counts": {
            "spans": c.spans, "traces": c.traces, "file_bytes": c.file_bytes, "text_bytes": c.text_bytes, "texts": c.texts, "positions_of_all_text": c.positions,
            "texts_not_cut": c.inline_texts, "bytes_of_texts_not_cut": c.inline_bytes, "texts_cut": c.cut_texts, "bytes_of_texts_cut": c.cut_bytes, "end_bytes_kept_in_recipes": c.end_bytes,
            "new_pieces": c.pieces, "bytes_of_new_pieces": c.piece_bytes, "biggest_piece": c.biggest_piece,
            "share_of_cut_text_that_is_a_pointer": 1.0 - (c.piece_bytes + c.end_bytes) as f64 / c.cut_bytes.max(1) as f64,
            "pieces_named_by_recipes": c.named, "pointers_named_by_recipes": c.named - c.pieces, "recipe_runs": c.runs, "pieces_found_by_their_start": c.taken_by_start,
            "pieces_that_a_span_points_to": pointed, "spans_that_step_1_of_a_phrase_reads": spans_step_1_reads, "texts_with_a_pointer": c.stay_texts_with_a_pointer, "gaps_between_two_runs_of_new_pieces": c.stay_gaps, "words_in_the_words_fields": c.stay_words,
            "seams": c.seams, "stitches": c.stitches, "stitch_text_bytes": c.stitch_bytes, "stitches_whose_words_alone_are_not_the_words_of_the_text": c.stitch_bad,
            "words_of_the_stitches_in_slots": c.stitch_words, "repeated_pieces_that_stay_own_text": c.copies, "bytes_of_repeated_pieces_that_stay_own_text": c.copy_bytes,
        },
        "cut_check": {
            "what": "C1: for every text that is cut, each piece was tokenized alone with the store's tokenizer and compared, word by word (position, start byte, end byte), with the words of the whole text at that place. C2: a piece that is not the last of its text has 8 positions or more.",
            "texts_checked": c.cut_texts, "texts_whose_words_or_positions_differ": c.c1_bad_texts, "middle_pieces_under_8_positions": c.c2_bad_pieces, "examples": bad,
        },
        "index_check": {
            "what": "Every recipe (the values of r_in and r_out of each span, in order) read from the columns and compared with what was written, before and after the merges of segments. `gaps`: the positions of the gap marks against the tables of the pieces (stay.rs, `check_gaps`). `texts_read_back`: every text of every span.",
            "segments_before_the_merges": segments_before, "merges_of_2_segments_or_more": groups_merged, "segments_after": pieces.searcher.segment_readers().len(),
            "recipes_before": recipes_before, "recipes_after": recipes_after, "gaps": gaps, "texts_read_back": back,
        },
        "index": p,
        "today_index": t,
        "queries": Value::Null,
    })
}

// ---------- the counted queries ----------

/// Each needle on the control (the queries of today) and on the index of step 1d (`Mode::STAY`). Every answer is
/// compared with the scan of the raw texts; the work is counted with the rule of join.rs. Sums for each kind of
/// needle, and one short row for each needle. No times.
pub fn queries(work: &Path) -> Value {
    let side = Side::load(work);
    assert!(side.stay, "{}: not an index of step 1d (build it with `stay`)", work.display());
    let (schema, mut f) = index::schema(side.run_bits, true, true, side.stitch);
    f.seam_first = side.seam_first;
    let (pieces, today) = (Idx::open(&work.join("pieces"), &schema, true), Idx::open(&work.join("today"), &schema, false));
    let (psegs, tsegs) = (pieces.segs(&side.by_id), today.segs(&side.by_id));
    let all = |idx: &Idx| -> Vec<SegmentOrdinal> { (0..idx.searcher.segment_readers().len() as SegmentOrdinal).collect() };
    let (all_p, all_t) = (all(&pieces), all(&today));
    let ctx = join::Ctx::new(&pieces.searcher, &f);
    #[derive(Default)]
    struct Kind {
        needles: u64,
        spans: u64,
        today: Work,
        stay: Work,
        /// Of `stay`: the work of `PieceJoin` (part 2 of a phrase) alone.
        part2: Work,
        ratios: Vec<f64>,
        cases: [u64; 6],
        only_pointers: u64,
        places: [u64; 3],
        /// Needles for which no step of part 2 ran (no segment of their search has a pointer, or one word).
        no_part2: u64,
        /// Step 1e: the whole work, and for the phrases: the needles that went to `Short` and to `Phrase`, the
        /// candidates of `Phrase`, and the needles for which nothing but the plain matches was read.
        e: Work,
        e_ratios: Vec<f64>,
        e_short: u64,
        e_long: u64,
        e_plain_only: u64,
    }
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    let (mut rows, mut differences) = (Vec::new(), Vec::new());
    let (mut wrong_p, mut wrong_t, mut one_word, mut one_word_differs, mut wrong_e, mut wrong_count) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    // On an index of step 1f the column `1e` is the search of step 1f (`Mode::F`).
    let mode_e = if f.seam_first { Mode::F } else { Mode::E };
    let kinds_1f = side.needles.iter().any(|n| super::SEAM_KINDS.contains(&n.why.as_str()));
    let mut right: Vec<bool> = Vec::new();
    for (i, needle) in side.needles.iter().enumerate() {
        let want = &side.want[i];
        let mut diff = |got: &[u32], which: &str| -> bool {
            if got == &want.spans[..] {
                return true;
            }
            let (g, w): (HashSet<u32>, HashSet<u32>) = (got.iter().copied().collect(), want.spans.iter().copied().collect());
            if differences.len() < 50 {
                differences.push(json!({"index": which, "needle": shown(side.hide, &needle.why, &needle.text), "kind": needle.kind, "group": want.group, "want": want.spans.len(), "got": got.len(),
                    "spans_not_found": w.difference(&g).count(), "spans_too_many": g.difference(&w).count()}));
            }
            false
        };
        let mut wt = Work::default();
        let mut ws = Work::default();
        // Step 1e counts a phrase inside its query; a part of one word is the query of step 1d.
        let mut we = Work::default();
        for part in &needle.parts {
            let phrase = part.words.len() > 1 && !part.contains;
            for field in [f.input, f.output] {
                join::count_text(&today.searcher, &all_t, field, part, &mut wt);
                join::count_text(&pieces.searcher, &all_p, field, part, &mut ws);
                if !phrase {
                    join::count_text(&pieces.searcher, &all_p, field, part, &mut we);
                }
            }
            for (fi, field) in join::word_fields(&f, part, Mode::STAY).into_iter().enumerate() {
                join::count_text(&pieces.searcher, &all_p, field, part, &mut ws);
                if mode_e.f && part.contains {
                    join::count_inside(&pieces.searcher, &ctx, &all_p, fi, part, &mut we);
                } else {
                    join::count_text(&pieces.searcher, &all_p, field, part, &mut we);
                }
            }
        }
        let today_ok = diff(&seqs(&today, &tsegs, &*join::today_query(&f, needle)), "today");
        let stats = Arc::new(Mutex::new(Work::default()));
        let ok = diff(&seqs(&pieces, &psegs, &*join::pieces_query(&ctx, needle, Mode::STAY, Some(&stats))), "1d");
        let part2 = *stats.lock().unwrap();
        ws.add(&part2);
        let stats_e = Arc::new(Mutex::new(Work::default()));
        let ok_e = diff(&seqs(&pieces, &psegs, &*join::pieces_query(&ctx, needle, mode_e, Some(&stats_e))), "1e");
        // The count of the same query (a count can take another way than a list: `Weight::count`).
        wrong_count += (pieces.searcher.search(&*join::pieces_query(&ctx, needle, mode_e, None), &tantivy::collector::Count).unwrap() != want.spans.len()) as u64;
        let in_e = *stats_e.lock().unwrap();
        we.add(&in_e);
        (wrong_t, wrong_p, wrong_e) = (wrong_t + !today_ok as u64, wrong_p + !ok as u64, wrong_e + !ok_e as u64);
        right.push(ok && ok_e);
        if needle.kind == "word" {
            // The lists of the own text and of the words fields hold each span of today's lists once.
            (one_word, one_word_differs) = (one_word + 1, one_word_differs + (ws.steps() != wt.steps()) as u64);
        }
        let k = kinds.entry(want.group.clone()).or_default();
        (k.needles, k.spans, k.only_pointers, k.no_part2) = (k.needles + 1, k.spans + want.spans.len() as u64, k.only_pointers + want.only_pointers, k.no_part2 + (part2.step1_segments == 0) as u64);
        k.today.add(&wt);
        k.stay.add(&ws);
        k.part2.add(&part2);
        k.e.add(&we);
        if needle.one_phrase() {
            // Step 1f: a phrase of 9 positions or fewer is found with no candidate (one.rs, `seam_pass`).
            let short = if f.seam_first { needle.parts[0].len <= MIN_WORDS + 1 } else { join::short_1e(&f, &needle.parts[0]) };
            (k.e_short, k.e_long) = (k.e_short + short as u64, k.e_long + !short as u64);
            k.e_plain_only += (in_e.step2_segments == 0) as u64;
        }
        if wt.steps() > 0 {
            k.ratios.push(ws.steps() as f64 / wt.steps() as f64);
            k.e_ratios.push(we.steps() as f64 / wt.steps() as f64);
        }
        (0..6).for_each(|c| k.cases[c] += want.case_matches[c]);
        let at = |bit: u8| (0..8).filter(|m| m & 1 << bit != 0).map(|m| want.place_spans[m]).sum::<u64>();
        [SHORT, LONG, PIECES].into_iter().enumerate().for_each(|(n, bit)| k.places[n] += at(bit));
        // A result file of step 1f has sums for each kind only (no row for each needle).
        if !f.seam_first && !kinds_1f {
            rows.push(json!([want.group, want.spans.len(), wt.steps(), ws.steps(), wt.lookups, ws.lookups, part2.steps(), want.only_pointers, ok && today_ok, we.steps(), we.lookups, ok_e]));
        }
        if (i + 1) % 50 == 0 {
            eprintln!("  {} needles", i + 1);
        }
    }

    // The benchmark's checks, with the numbers of truth.json (not for full-history: its inputs are other texts).
    let mut bench = serde_json::Map::new();
    let dir = Path::new(&side.file).parent().unwrap();
    let read = |name: &str| std::fs::read(dir.join(name)).ok().map(|b| serde_json::from_slice::<Value>(&b).unwrap());
    let strs = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect() };
    if !side.full {
        let mut check = |q: &str, tr: &Value, count_key: &str, list_key: Option<&str>| {
            let Some(i) = side.needles.iter().position(|n| n.why == q) else { return };
            let want = &side.want[i];
            let count_ok = tr[count_key].as_u64() == Some(want.spans.len() as u64);
            let list_ok = side.retimed || list_key.is_none_or(|k| strs(&tr[k]) == want.newest_spans);
            bench.insert(q.into(), json!({"ok": count_ok && list_ok && right[i], "needle": shown(side.hide, q, &side.needles[i].text), "want_spans": tr[count_key], "spans_of_the_scan": want.spans.len(), "the_answer_is_the_scan": right[i], "newest_50_equal": list_key.map(|_| list_ok)}));
        };
        if let Some(tr) = read("truth.json") {
            for (q, count_key, list_key) in [("Q1", "q1_rare_spans", None), ("Q2", "q2_common_spans", Some("q2_newest50")), ("Q3", "q3_phrase_spans", None)] {
                check(q, &tr, count_key, list_key);
            }
        }
        if let Some(tr) = read("truth-extra.json") {
            check("Q12", &tr, "q12_spans", Some("q12_newest50"));
        }
    }
    let mut stop: Vec<String> = Vec::new();
    if one_word_differs > 0 {
        stop.push(format!("{one_word_differs} needles of one word read another number of list entries than today (a span is in the list of its own text and in the list of the words field, or in none)"));
    }
    let new_kinds: serde_json::Map<String, Value> = STAY_KINDS.iter().map(|k| (k.to_string(), json!(kinds.get(*k).map_or(0, |x| x.needles)))).collect();
    let seam_kinds: serde_json::Map<String, Value> = super::SEAM_KINDS.iter().map(|k| (k.to_string(), json!(kinds.get(*k).map_or(0, |x| x.needles)))).collect();
    let by_kind: serde_json::Map<String, Value> = kinds
        .into_iter()
        .map(|(kind, mut k)| {
            k.ratios.sort_by(|a, b| a.total_cmp(b));
            k.e_ratios.sort_by(|a, b| a.total_cmp(b));
            let v = json!({
                "needles": k.needles, "spans_in_the_answers": k.spans,
                "matches_by_where_they_are": CASES.iter().zip(k.cases).map(|(c, n)| (c.to_string(), json!(n))).collect::<serde_json::Map<String, Value>>(),
                "spans_with_no_match_in_their_own_text": k.only_pointers,
                "spans_by_where_the_match_is": {"in_a_text_that_is_not_cut": k.places[0], "in_the_span_s_own_pieces": k.places[1], "with_a_word_in_a_pointer_piece": k.places[2]},
                "needles_for_which_no_step_of_part_2_ran": k.no_part2,
                "today": k.today.json(false),
                "1d": {"steps": k.stay.steps(), "steps_ratio": ratio(k.stay.steps(), k.today.steps()), "median_steps_ratio_of_a_needle": k.ratios.get(k.ratios.len() / 2).map(|r| (r * 1000.0).round() / 1000.0),
                    "word_list_lookups": k.stay.lookups, "word_list_lookups_ratio": ratio(k.stay.lookups, k.today.lookups), "work": k.stay.json(true), "of_which_part_2_of_a_phrase": k.part2.json(true)},
                "1e": {"steps": k.e.steps(), "steps_ratio": ratio(k.e.steps(), k.today.steps()), "median_steps_ratio_of_a_needle": k.e_ratios.get(k.e_ratios.len() / 2).map(|r| (r * 1000.0).round() / 1000.0),
                    "word_list_lookups": k.e.lookups, "word_list_lookups_ratio": ratio(k.e.lookups, k.today.lookups), "work": k.e.json(true),
                    "phrases_of_9_positions_or_fewer": k.e_short, "phrases_of_more_positions": k.e_long, "phrases_for_which_only_the_plain_matches_were_read": k.e_plain_only,
                    "candidates_of_the_long_phrases": k.e.filter_spans, "candidates_tested": k.e.spans_tested},
            });
            (kind, v)
        })
        .collect();
    // What a reader keeps in memory for the searches, made once and not counted in the work of a query.
    let segments = all_p.len();
    let reader_state = json!({
        "what": "What a reader keeps in memory for the phrase searches, made once at open and not counted in the work of a query. Bytes as held by this program. Step 1d: `pieces_that_a_span_points_to` (one bit for each piece number of the index; from the word lists of `r_piece`) and `spans_that_step_1_reads` (one bit for each span of each segment: it has a pointer, or it brings a piece that is pointed to). Step 1e, for each segment: `pieces_that_its_spans_point_to` (one bit for each piece number between the first and the last word of its `r_piece` word list: `Short` asks a list only for a piece with the bit), `spans_that_bring_a_pointed_piece` (one bit for each span: `Short` looks at the pieces of a match only in such a span), and a few numbers: the first and the last piece number that its spans bring, the first and the last piece number that its spans point to, if its piece numbers grow with the document number (`Phrase` finds the owner of a piece by a binary search in the column `p_first`; where they do not, it needs a sorted list of the owner spans of that segment), and if it has a word in each words field and each stitch field. Step 1e also keeps the columns of a segment open (step 1d opened them in each query).",
        "1d_pieces_that_a_span_points_to_bytes": ctx.pointed.pieces.bytes(),
        "1d_spans_that_step_1_reads_bytes": ctx.pointed.spans.iter().map(Bits::bytes).sum::<usize>(),
        "1e_pieces_that_its_spans_point_to_bytes": ctx.points_to.iter().map(Bits::bytes).sum::<usize>(),
        "1e_spans_that_bring_a_pointed_piece_bytes": ctx.pointed_owner.iter().map(Bits::bytes).sum::<usize>(),
        "1e_numbers_for_each_segment_bytes": segments * (8 + 16 + 1 + 4),
        "segments": segments, "segments_whose_piece_numbers_grow_with_the_document_number": ctx.in_order.iter().filter(|x| **x).count(),
        "1e_sorted_owner_lists_bytes": ctx.owner_list.iter().flatten().map(|l| l.len() * 8).sum::<usize>(),
        "1f_words_that_only_the_words_field_of_a_segment_has": ctx.w_only.iter().flatten().map(Vec::len).sum::<usize>(),
        "1f_words_that_only_the_words_field_of_a_segment_has_bytes": ctx.w_only.iter().flatten().flatten().map(|x| x.len()).sum::<usize>(),
        "1f_words_of_the_words_fields_of_all_segments": pieces.searcher.segment_readers().iter().map(|r| [f.w_in.unwrap(), f.w_out.unwrap()].map(|w| r.inverted_index(w).unwrap().terms().num_terms()).iter().sum::<usize>()).sum::<usize>(),
        "what_a_commit_must_do": "Nothing of this changes in a segment that is not replaced, but one thing: the bit of a span (`spans_that_bring_a_pointed_piece`) must be set when a LATER segment brings a span that points to one of its pieces. So when a new segment is opened (after a commit or a merge): (1) its own numbers and its `pieces_that_its_spans_point_to` are read from its columns and from one walk of its `r_piece` word list; (2) for each word of that word list (a piece number), the owner span of the piece is found (the segment by the piece numbers that its spans bring, the span by the binary search in `p_first`) and its bit is set; (3) for a segment made by a merge, the bits of its spans are made again: a span has the bit when one of its piece numbers has a bit in some segment's `pieces_that_its_spans_point_to`. A bit that stays set after a delete of the pointing span is not wrong: it costs one look-up that finds no list. A missing bit loses answers. A segment whose piece numbers do not grow with the document number (a merge that does not keep the order, or an `upsert` that keeps the piece numbers of the old version) needs its sorted owner list.",
        "ponytail": "The bench makes all of this once, from the whole index, in `Ctx::new` (join.rs). The steps (2) and (3) of a commit are not built or tested here.",
    });
    json!({
        "what": "Each needle run on both indexes: on the control with the queries of today, on the index of step 1d with `Mode::STAY` (bench/magpie/src/pieces/join.rs, stay.rs): one word asks the lists of the span's own text and of the words fields; a phrase is the plain phrase query on the span's own text and, next to it, `PieceJoin` (part 2). The truth of each needle is a scan of every raw text with the store's analyzer. An answer is right when its set of spans is the set of the scan. `steps` = list entries + positions + words of word lists walked + column values of the piece tables + trace list entries + piece list entries + scan list entries + recipe values. A look-up of a word in a word list is not a step: it is counted apart (`word_list_lookups`). Two bit sets are made once for a reader and are not counted: the pieces that a span points to, and the spans that step 1 must read (a span with a pointer, or with a piece that is pointed to). No times.",
        "data": side.data, "mode": format!("{:?}", Mode::STAY),
        "segments": {"1d": all_p.len(), "today": all_t.len(), "1d_with_a_pointer": (0..all_p.len()).filter(|o| pieces.searcher.segment_reader(*o as u32).inverted_index(f.r_piece).unwrap().terms().num_terms() > 0).count()},
        "answers": {
            "needles": side.needles.len(), "needles_with_a_wrong_answer_1d": wrong_p, "needles_with_a_wrong_answer_1e": wrong_e, "needles_with_a_wrong_answer_today": wrong_t, "needles_with_a_wrong_count_1e": wrong_count, "needle_runs_with_a_wrong_answer": wrong_p + wrong_t + wrong_e + wrong_count,
            "needles_of_one_word": one_word, "needles_of_one_word_whose_list_entries_are_not_those_of_today": one_word_differs,
            "spans_in_all_answers": side.want.iter().map(|w| w.spans.len() as u64).sum::<u64>(),
            "needles_of_the_new_kinds": new_kinds, "needles_of_the_kinds_of_step_1f": seam_kinds,
            "differences": differences,
        },
        "benchmark": bench,
        "stop": stop,
        "step_1e": {"what": "The same needles with the search of step 1e (`Mode::E`, bench/magpie/src/pieces/one.rs) on the same index: a word as step 1d; a phrase of `stitch + 1` positions or fewer by `Short` (the plain matches in the own text and in the stitches, and the lists of the pieces that a match lies in); a longer phrase, and every phrase on an index with no stitches, by `Phrase` (the candidates). Its work is under `1e` in each kind: every step and look-up is counted inside the query.", "stitch_positions_on_each_side_of_a_seam": side.stitch,
            "step_1f": if side.seam_first { json!("This index has a stitch for the FIRST seam of two pieces in a trace and hour only, in slots (`first-seams`). The numbers under `1e` are then of the search of step 1f (one.rs, `Pass::seam_pass`): a phrase of 9 positions or fewer takes the plain matches in the own text, the lists of the pieces that a match lies in, and the matches in the stitches (for each place of the seam in the phrase, the words that a stitch holds; the words that it does not hold are tested in the text of the owners of the two pieces); a span that has the seam and not its stitch is found by the list of the second piece of the seam and its recipe. `candidates_of_the_long_phrases` then also counts the matches in the stitches, and `candidates_tested` the tests of the words outside a stitch. A phrase of 10 positions or more is searched as in step 1e.") } else { Value::Null }},
        "reader_state": reader_state,
        "work_by_kind": by_kind,
        "needles": {"columns": ["kind", "spans", "steps today", "steps 1d", "look-ups today", "look-ups 1d", "steps of part 2", "spans with no match in their own text", "answers of today and 1d right", "steps 1e", "look-ups 1e", "answer of 1e right"], "rows": rows},
    })
}

/// A short table on stdout.
pub fn table(r: &Value) {
    let raw = r["raw_bytes"].as_f64().unwrap();
    let pct = |v: &Value| format!("{:6.2}%", v.as_f64().unwrap_or(0.0) / raw * 100.0);
    let (p, t) = (&r["index"], &r["today_index"]);
    println!("\n{} (step 1d; zstd {}, blocks of {} bytes)", r["data"].as_str().unwrap(), r["settings"]["zstd_level"], r["settings"]["block_bytes"]);
    println!("  raw {:.0} MB, {} spans, {} new pieces, {} pointers named", raw / 1e6, r["counts"]["spans"], r["counts"]["new_pieces"], r["counts"]["pointers_named_by_recipes"]);
    for (name, v) in [("1d", p), ("today", t)].into_iter().filter(|x| x.1.is_object()) {
        let other: Vec<String> = v["bytes_with_other_doc_store_settings"].as_array().unwrap().iter().map(|x| format!("zstd {} / {} bytes: {}", x["zstd_level"], x["block_bytes"], pct(&x["bytes"]).trim())).collect();
        println!("  span index, {name:6} {}   ({})", pct(&v["bytes"]), other.join(", "));
    }
    let parts = &p["parts"];
    for key in ["stored_documents", "own_text_index", "words_fields", "recipe_columns", "piece_tables", "pointer_terms", "stitches", "rest"] {
        println!("    {key:20} {}", pct(if parts[key].is_object() { &parts[key]["sum"] } else { &parts[key] }));
    }
    let back = &r["index_check"]["texts_read_back"];
    println!("  read back: {} spans, {} texts differ; other documents a span needs: {}", back["spans_read"], back["texts_that_differ"], back["other_span_documents_a_span_needs"]);
    if let Some(q) = r["queries"].as_object() {
        println!("  answers: {} needles, wrong 1d: {}, wrong 1e: {}, wrong today: {}", q["answers"]["needles"], q["answers"]["needles_with_a_wrong_answer_1d"], q["answers"]["needles_with_a_wrong_answer_1e"], q["answers"]["needles_with_a_wrong_answer_today"]);
        for (kind, v) in q["work_by_kind"].as_object().unwrap() {
            println!("    {:86} {:>4}  steps 1d x{:<7} 1e x{:<7} look-ups today {} 1d {} 1e {}", kind, v["needles"], v["1d"]["steps_ratio"], v["1e"]["steps_ratio"], v["today"]["word_list_lookups"], v["1d"]["word_list_lookups"], v["1e"]["word_list_lookups"]);
        }
    }
    for s in r["stop"].as_array().unwrap() {
        println!("  STOP: {}", s.as_str().unwrap_or(&s.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::query::{PhraseQuery, Query};
    use tantivy::schema::{TextFieldIndexing, TextOptions};
    use tantivy::{Index, IndexWriter};

    /// The values of a text field as step 1d writes them (a value for each piece, an empty value for a gap), put
    /// into a Tantivy index with the tokenizer of step 1d: every word is at the position that the table of the
    /// pieces says, also after a piece that ends with a word too long to index, after a piece of such words only,
    /// and after a gap. `PIECES_PLANT=stay-plen-one|stay-no-end-mark|stay-no-gap cargo test -p magpie-bench
    /// the_positions_of_pieces` must fail.
    #[test]
    fn the_positions_of_pieces() {
        let long = "x".repeat(300);
        // (the piece, its positions)
        let pieces = [(format!("a b c {long}"), 4), ("d e".to_string(), 2), (String::new(), 0), (format!("f {long} g"), 3), (format!("{long} {long}"), 2), ("h".to_string(), 1), (String::new(), 0), ("i a".to_string(), 2)];
        let mut b = Schema::builder();
        let text = b.add_text_field("text", TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("t").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions)));
        let index = Index::create_in_ram(b.build());
        index.tokenizers().register("t", super::super::stay_analyzer());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
        let mut d = TantivyDocument::default();
        // The table as `Kept::new` makes it, and where each word must be.
        let (mut base, mut ends, mut want): (u32, Vec<u64>, BTreeMap<String, Vec<u32>>) = (0, Vec::new(), BTreeMap::new());
        for (piece, n) in &pieces {
            d.add_text(text, piece);
            if piece.is_empty() {
                *ends.last_mut().unwrap() |= 1;
                base += GAP;
                continue;
            }
            for (pos, word) in piece.split(' ').enumerate().filter(|x| x.1.len() < 256) {
                want.entry(word.to_string()).or_default().push(base + pos as u32);
            }
            base += n;
            ends.push((base as u64) << 1);
        }
        w.add_document(d).unwrap();
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        let inv = s.segment_reader(0).inverted_index(text).unwrap();
        for (word, places) in &want {
            let mut p = inv.read_postings(&Term::from_field_text(text, word), IndexRecordOption::WithFreqsAndPositions).unwrap().unwrap();
            let mut at = Vec::new();
            p.positions(&mut at);
            assert_eq!(&at, places, "the places of {word:?}");
        }
        let table = Table { first: 7, ends };
        assert_eq!((0..6).map(|j| (table.start(j), table.end(j))).collect::<Vec<_>>(), [(0, 4), (4, 6), (6 + GAP, 9 + GAP), (9 + GAP, 11 + GAP), (11 + GAP, 12 + GAP), (12 + 2 * GAP, 14 + 2 * GAP)]);
        assert_eq!((table.at(3), table.at(5), table.at(6), table.at(8 + GAP), table.at(12 + GAP), table.at(13 + 2 * GAP), table.at(14 + 2 * GAP)), (Some(0), Some(1), None, Some(2), None, Some(5), None));
        assert_eq!((table.starting_at(4), table.starting_at(5), table.starting_at(-1), table.ending_at(6), table.ending_at(5), table.num(5)), (Some(1), None, None, Some(1), None, 12));
        // A phrase inside a run is a plain phrase query, also over a word that is not in the index; a phrase from
        // one run into the next is not found.
        let found = |words: &[(usize, &str)]| s.search(&PhraseQuery::new_with_offset(words.iter().map(|(o, x)| (*o, Term::from_field_text(text, x))).collect()), &tantivy::collector::Count).unwrap();
        assert_eq!((found(&[(0, "c"), (2, "d")]), found(&[(0, "g"), (3, "h")]), found(&[(0, "f"), (2, "g")])), (1, 1, 1));
        assert_eq!((found(&[(0, "e"), (1, "f")]), found(&[(0, "e"), (2, "f")]), found(&[(0, "h"), (1, "i")]), found(&[(0, "c"), (1, "d")])), (0, 0, 0, 0));
        let _: &dyn Query = &tantivy::query::EmptyQuery;
    }

    /// A stitch (step 1e) whose first word is right after a JSON escape (`\nfirst`): the tokenizer counts the
    /// backslashes before a word, so the stitch starts at the backslash, and its words alone are the words of the
    /// text at that place. `PIECES_PLANT=1e-stitch-from-its-first-word cargo test -p magpie-bench
    /// a_stitch_after_a_backslash` must fail.
    #[test]
    fn a_stitch_after_a_backslash() {
        // Piece 0 (a pointer): positions 0 ..= 8. Piece 1 (new): from position 9. The stitch starts at position 1.
        let left = "zz \\nfirst w2 w3 w4 w5 w6 w7 w8 ";
        let text = format!("{left}p1 p2 p3 p4 p5 p6 p7 p8 p9 p10");
        let mut an = super::super::tapped();
        let (mut arena, mut arena_toks) = (String::new(), Vec::new());
        {
            let mut ts = an.token_stream(&text);
            while ts.advance() {
                arena_toks.push((ts.token().position as u32, arena.len() as u32, (arena.len() + ts.token().text.len()) as u32));
                arena.push_str(&ts.token().text);
            }
        }
        let raw: Vec<Tok> = super::super::RAW.with(|r| r.borrow().clone());
        let seam_pos = raw.iter().find(|t| t.from as usize == left.len()).expect("a word starts the second piece").pos;
        assert_eq!(seam_pos, 9, "the words of the test text: {raw:?}");
        let cut = CutText {
            ords: vec![5, 9], first_pos: vec![0, seam_pos], end: text.len(), new: vec![(9, left.len()..text.len(), raw.last().unwrap().pos + 1 - seam_pos)],
            ranges: vec![0..left.len(), left.len()..text.len()], own: vec![false, true], seam: vec![true], ..Default::default()
        };
        let mut cutter = Cutter::new(1024, true);
        let k = Kept::new(&text, &cut, &arena, &arena_toks, &raw, 8, false, &mut cutter);
        assert_eq!((k.seams, k.stitches.len(), k.stitch_bad), (1, 1, 0), "the stitch: {:?}", k.stitches);
        assert!(k.stitches[0].starts_with("\\nfirst w2") && k.stitches[0].ends_with("p7 p8"), "the stitch: {:?}", k.stitches);
    }

    /// Step 1f: the stitches of a text as one value with a slot of positions for each (`Kept::slots`). Only a first
    /// seam has a stitch; the seam before piece `i` of `n` is in slot `n - 1 - i`, and the first word after the
    /// seam is at the middle of the slot. In a Tantivy index a phrase over a seam is found at that place, and no
    /// phrase of 9 positions or fewer is found across two slots.
    /// `PIECES_PLANT=1f-stitch-of-one-less cargo test -p magpie-bench the_slots_of_stitches` must fail.
    #[test]
    fn the_slots_of_stitches() {
        // Four pieces of 10 words: w0 .. w39. Pieces 0 and 2 are pointers.
        let text: String = (0..40).map(|i| format!("w{i} ")).collect();
        let mut an = super::super::tapped();
        let (mut arena, mut arena_toks) = (String::new(), Vec::new());
        {
            let mut ts = an.token_stream(&text);
            while ts.advance() {
                arena_toks.push((ts.token().position as u32, arena.len() as u32, (arena.len() + ts.token().text.len()) as u32));
                arena.push_str(&ts.token().text);
            }
        }
        let raw: Vec<Tok> = super::super::RAW.with(|r| r.borrow().clone());
        let at = |word: usize| raw.get(word).map_or(text.len(), |t| t.from as usize);
        let ranges: Vec<std::ops::Range<usize>> = (0..4).map(|j| at(10 * j)..at(10 * j + 10)).collect();
        let cut = |seam_first: Vec<bool>| CutText {
            ords: vec![5, 9, 6, 10], first_pos: vec![0, 10, 20, 30], end: text.len(), new: vec![(9, ranges[1].clone(), 10), (10, ranges[3].clone(), 10)],
            ranges: ranges.clone(), own: vec![false, true, false, true], seam: vec![true; 3], seam_first, ..Default::default()
        };
        let mut cutter = Cutter::new(1024, true);
        // A stitch of 4 positions; the seam before piece 2 is not the first of its two pieces.
        let k = Kept::new(&text, &cut(vec![true, false, true]), &arena, &arena_toks, &raw, 4, true, &mut cutter);
        let want: Vec<(u32, String)> = (26..34).map(|i| (SLOT / 2 + i - 30, format!("w{i}"))).chain((6..14).map(|i| (2 * SLOT + SLOT / 2 + i - 10, format!("w{i}")))).collect();
        assert_eq!((k.seams, k.slot_stitches, &k.slots), (3, 2, &want));
        // A stitch of 8 positions for each of the three seams, in an index.
        let k = Kept::new(&text, &cut(vec![true; 3]), &arena, &arena_toks, &raw, 8, true, &mut cutter);
        let mut b = Schema::builder();
        let field = b.add_text_field("text", TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("t").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions)));
        let index = Index::create_in_ram(b.build());
        index.tokenizers().register("t", super::super::stitch_analyzer());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
        let mut d = TantivyDocument::default();
        let tokens = k.slots.iter().map(|(pos, word)| tantivy::tokenizer::Token { offset_from: 0, offset_to: 0, position: *pos as usize, text: word.clone(), position_length: 1 }).collect();
        d.add_pre_tokenized_text(field, tantivy::tokenizer::PreTokenizedString { text: String::new(), tokens });
        w.add_document(d).unwrap();
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        let places = |word: &str| {
            let mut at = Vec::new();
            s.segment_reader(0).inverted_index(field).unwrap().read_postings(&Term::from_field_text(field, word), IndexRecordOption::WithFreqsAndPositions).unwrap().unwrap().positions(&mut at);
            at
        };
        // The first word after each seam: the middle of slot 2, 1, 0. A word in two stitches is in two slots.
        assert_eq!((places("w10"), places("w20"), places("w30"), places("w25")), (vec![2 * SLOT + SLOT / 2], vec![SLOT + SLOT / 2], vec![SLOT / 2], vec![SLOT / 2 - 5, SLOT + SLOT / 2 + 5]));
        let found = |words: &[(usize, &str)]| s.search(&PhraseQuery::new_with_offset(words.iter().map(|(o, x)| (*o, Term::from_field_text(field, x))).collect()), &tantivy::collector::Count).unwrap();
        assert_eq!((found(&[(0, "w2"), (8, "w10")]), found(&[(0, "w9"), (1, "w10"), (8, "w17")]), found(&[(0, "w29"), (1, "w30")])), (1, 1, 1));
        for hole in 1..=9 {
            // The last word of slot 0 (w37) and the first word of slot 1 (w12); the same for slots 1 and 2.
            assert_eq!((found(&[(0, "w37"), (hole, "w12")]), found(&[(0, "w27"), (hole, "w2")])), (0, 0), "a phrase over {hole} positions, from one slot into the next");
        }
    }

    /// The stitches of a text (step 1e), put into a Tantivy index with the tokenizer of `x_in` / `x_out`: a phrase
    /// inside a stitch is found; no phrase of 9 positions or fewer is found across two stitches, also when the
    /// phrase has a place with no word (a word too long to index) and when the first stitch ends with such a word.
    /// `PIECES_PLANT=1e-stitches-with-no-gap cargo test -p magpie-bench the_gap_between_two_stitches` must fail.
    #[test]
    fn the_gap_between_two_stitches() {
        let long = "x".repeat(300);
        let mut b = Schema::builder();
        let text = b.add_text_field("text", TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("t").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions)));
        let index = Index::create_in_ram(b.build());
        index.tokenizers().register("t", super::super::stitch_analyzer());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
        let mut d = TantivyDocument::default();
        for stitch in ["a b c", "d e f", &format!("g h {long}"), "i j"] {
            d.add_text(text, stitch);
        }
        w.add_document(d).unwrap();
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        let found = |words: &[(usize, &str)]| s.search(&PhraseQuery::new_with_offset(words.iter().map(|(o, x)| (*o, Term::from_field_text(text, x))).collect()), &tantivy::collector::Count).unwrap();
        assert_eq!((found(&[(0, "a"), (1, "b"), (2, "c")]), found(&[(0, "d"), (2, "f")]), found(&[(0, "i"), (1, "j")])), (1, 1, 1));
        for hole in 1..=8 {
            assert_eq!((found(&[(0, "c"), (hole, "d")]), found(&[(0, "f"), (hole, "g")]), found(&[(0, "h"), (hole, "i")])), (0, 0, 0), "a phrase over {hole} positions, from one stitch into the next");
        }
    }
}
