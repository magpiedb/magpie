//! The scan search of pieces, and the test-only list of what the index says about the pieces of each span
//! (ANU-72 build step 3, gates 1 and 2; docs/DESIGN-PIECES.md 6.6 and 12.1). Both read the index as it is.
//!
//! The scan search is exact and slow. It is the reference that the fast search of pointers (a later gate) must
//! agree with, on the same store. For one part of a text condition and one text field (`Store::build`):
//! - a span whose text is not a candidate is answered by today's query, as today;
//! - a candidate is answered by a scan alone: its whole text is put together from its stored document
//!   (`Fields::text`: all values, then the end bytes), put into a small index in memory with the store's schema and
//!   the analyzer of the text fields, and TODAY'S QUERY runs on it. No word list picks the candidates.
//!
//! So the rule of a match is today's code for every mode: the same `PhraseQuery`, `RegexQuery` and
//! `RegexPhraseQuery` that `build` makes, with the patterns of `contains.rs`, each word at its own offset (two
//! words at one position stay two requirements), and Tantivy's own count of the words that the patterns match.
//!
//! A candidate today (gate 2: every piece is the span's own): every span with a cut text in the field. From gate 3
//! on: every span with a pointer in the field.
//!
//! The word limit of `contains` and `prefix` (`contains::MAX_WORDS`) is counted for each segment. Today's query is
//! asked first for the segment, so a query that is refused today is refused here, by the same error. The small
//! index holds texts of the segment: its words are words of the segment (but for the end mark, which no pattern
//! of a query matches), so it never counts more of them.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use tantivy::directory::RamDirectory;
use tantivy::postings::Postings as _;
use tantivy::query::{BitSetDocSet, ConstScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::{IndexRecordOption, Schema, Value as _};
use tantivy::tokenizer::TokenizerManager;
use tantivy::{BitSet, DocId, DocSet, Index, SegmentReader, SingleSegmentIndexWriter, TantivyDocument, TERMINATED};

use crate::span::{f, Fields};
use crate::store::{testing, ScanState};
use crate::{cut, tokenizer, Result, Store};

/// The most text bytes of one small index (a batch), but for a batch of one text that alone is larger
/// (docs/DESIGN-PIECES.md version 7, 6.7 point 5). A segment with more text in its candidates is scanned in
/// several batches, one after the other.
const BATCH_BYTES: usize = 4 << 20;

/// See the module doc. `today`: today's query of one part of a text condition on the input (`which` 0) or the
/// output (1).
pub(crate) struct Scan {
    pub today: Box<dyn Query>,
    pub which: usize,
    pub fields: Fields,
    /// Of the store: the counts of what the scan read go there.
    pub state: Arc<ScanState>,
}

impl Clone for Scan {
    fn clone(&self) -> Scan {
        Scan { today: self.today.box_clone(), which: self.which, fields: self.fields, state: self.state.clone() }
    }
}

impl std::fmt::Debug for Scan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Scan({}, {:?})", ["input", "output"][self.which], self.today)
    }
}

impl Query for Scan {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let schema = scoring.schema().clone();
        // The same query for the small index: it has the schema of the store, so the same field.
        let small = self.today.weight(EnableScoring::disabled_from_schema(&schema))?;
        Ok(Box::new(ScanWeight { today: self.today.weight(scoring)?, small, which: self.which, fields: self.fields, schema, state: self.state.clone() }))
    }
}

struct ScanWeight {
    today: Box<dyn Weight>,
    small: Box<dyn Weight>,
    which: usize,
    fields: Fields,
    schema: Schema,
    state: Arc<ScanState>,
}

/// The texts of some candidates of a segment, in a small index that is not finished yet.
struct Small {
    writer: SingleSegmentIndexWriter,
    /// The document of the segment, for each document of the small index.
    docs: Vec<DocId>,
    bytes: usize,
}

impl ScanWeight {
    fn small(&self) -> tantivy::Result<Small> {
        let tokenizers = TokenizerManager::default();
        tokenizers.register(tokenizer::NAME, tokenizer::field_analyzer());
        // One segment, made on this thread (Tantivy 0.27 `IndexBuilder::single_segment_index_writer`). The number
        // is the size of its first word table, not a limit.
        let writer = Index::builder().schema(self.schema.clone()).tokenizers(tokenizers).single_segment_index_writer(RamDirectory::create(), 4 << 20)?;
        Ok(Small { writer, docs: Vec::new(), bytes: 0 })
    }

    /// Runs today's query on a small index: the candidates that match go into `out`.
    fn matches(&self, small: Small, out: &mut BitSet) -> tantivy::Result<()> {
        self.state.batches.lock().unwrap().push([small.bytes as u64, small.docs.len() as u64]);
        let index = small.writer.finalize()?;
        for segment in index.searchable_segments()? {
            let reader = SegmentReader::open(&segment)?;
            let mut hits = self.small.scorer(&reader, 1.0)?;
            let mut doc = hits.doc();
            while doc != TERMINATED {
                out.insert(small.docs[doc as usize]);
                doc = hits.advance();
            }
        }
        Ok(())
    }
}

impl Weight for ScanWeight {
    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        // Today's answer first: a query that today's search refuses for this segment is refused here too.
        let mut today = self.today.scorer(seg, boost)?;
        // A candidate: a span with a cut text in this field (a value in `o_in` / `o_out`: one for each own piece).
        let cut = seg.fast_fields().u64(f::PIECE_COLUMNS[2 + self.which])?;
        let alive = seg.alive_bitset();
        let candidates: Vec<DocId> = (0..seg.max_doc()).filter(|doc| cut.first(*doc).is_some() && alive.is_none_or(|a| a.is_alive(*doc))).collect();
        if candidates.is_empty() {
            return Ok(today);
        }
        let mut docs = BitSet::with_max_value(seg.max_doc());
        let mut doc = today.doc();
        while doc != TERMINATED {
            // The scan answers alone for a span with a cut text: today's answer for it is not taken.
            if cut.first(doc).is_none() {
                docs.insert(doc);
            }
            doc = today.advance();
        }
        let store = seg.get_store_reader(1)?;
        let field = [self.fields.input, self.fields.output][self.which];
        let mut small = self.small()?;
        for doc in candidates {
            let stored: TantivyDocument = store.get(doc)?;
            let text = self.fields.text(&stored, self.which);
            for (count, n) in self.state.read.iter().zip([1, text.len() as u64, testing::text_sum(&text)]) {
                count.fetch_add(n, Relaxed); // the sum wraps: `fetch_add` does
            }
            // The bytes are counted before the text goes into the small index. A text that would take the batch
            // over the limit closes the batch BEFORE it, and is the first text of the next one. So a batch has at
            // most `BATCH_BYTES` of text, or it is one text that alone is larger.
            if !small.docs.is_empty() && small.bytes + text.len() > BATCH_BYTES {
                self.matches(std::mem::replace(&mut small, self.small()?), &mut docs)?;
            }
            let mut d = TantivyDocument::default();
            small.bytes += text.len();
            d.add_text(field, text);
            small.writer.add_document(d)?;
            small.docs.push(doc);
        }
        self.matches(small, &mut docs)?; // never empty: a segment with no candidate has left above
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.scorer(seg, 1.0)?.seek(doc) == doc {
            true => Ok(Explanation::new("the scan search of a text", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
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
}

/// Every live span document of the last commit, in the order of the segments and their documents. Made by reading
/// the index (the document store, every column, every word list of every indexed field), never from the memory
/// of the writer. It reads everything: for tests only.
pub fn documents(store: &Store) -> Result<Vec<IndexedSpan>> {
    use tantivy::schema::FieldType;
    let (searcher, fs) = (store.searcher(), &store.fields);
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
    for seg in searcher.segment_readers() {
        let (at, ff) = (out.len(), seg.fast_fields());
        let mut place = vec![usize::MAX; seg.max_doc() as usize];
        let stored = seg.get_store_reader(1)?;
        for doc in (0..seg.max_doc()).filter(|doc| !seg.is_deleted(*doc)) {
            let d: TantivyDocument = stored.get(doc)?;
            let one = |field| d.get_first(field).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let mut span = IndexedSpan { trace_id: one(fs.trace_id), span_id: one(fs.span_id), started_at: d.get_first(fs.started_at).and_then(|v| v.as_i64()).unwrap_or_default(), ..Default::default() };
            span.stored = d.field_values().map(|(field, value)| (schema.get_field_name(field).to_string(), format!("{:?}", tantivy::schema::OwnedValue::from(value)))).collect();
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
    use tantivy::Term;

    use super::*;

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
        index.tokenizers().register(tokenizer::NAME, tokenizer::field_analyzer());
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
                        end: " .".into(),
                    },
                    TextPieces { has_recipe: true, recipe: vec![4], words: vec!["theta".into()], preview: Some("the first characters".into()), ..Default::default() },
                ],
            },
            SpanPieces { trace_id: "t".into(), span_id: "plain".into(), started_at: 9, pointers: vec![], texts: [TextPieces::default(), TextPieces { stitches: vec![1, 4], values: vec![22], ..Default::default() }] },
        ];
        assert_eq!(pieces_in(&s, &fs).unwrap(), want);
    }
}
