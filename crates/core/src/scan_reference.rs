//! The reference of the streaming scan, for TESTS ONLY (gate 6): the scan of whole texts in a small index that
//! answered a text with a pointer from change 3b-1 until gate 6 (docs/DESIGN-PIECES.md 6.6 and 6.7). Only in a build
//! with the test feature `test-pieces-by-hand` (the tests of this crate turn it on) and in the unit tests, never in a
//! release (`.github/release-check.sh` refuses a library built with the feature, D340). The product has ONE scan:
//! scan_stream.rs.
//!
//! It is exact, and it has NO byte bound (which is why it is not in the product): the whole text of each candidate
//! is put together as a `String` from its stored document and the owners of its pieces (owners.rs), put into a
//! small index in memory with the store's schema and the analyzer of the text fields, and TODAY'S QUERY runs on it.
//! So its rule of a match is today's code for every mode: the same `PhraseQuery`, `RegexQuery` and
//! `RegexPhraseQuery` that `Store::build` makes, with the patterns of `contains.rs`, each word at its own offset,
//! and Tantivy's own count of the words that the patterns match. It shares no code with the matcher of the streaming
//! scan, and no code with its reader of texts: that is its worth as a reference.
//!
//! A `Reference` is made from a `scan::Scan` of a query of the store (`scan_stream::testing::reference`). A span that
//! is no candidate is answered by today's query, a candidate by the small index alone. Nothing is in front of it: no
//! count of the word limit (gate 5), no fast search (gate 4). The candidates are those of the streaming scan (a live
//! span with a pointer in the field; with the test switch `testing::SCAN_SEARCH`, with a cut text in the field).
//!
//! The texts go into small indexes of at most `BATCH_BYTES` of text each (`testing::scan_batch_bytes` sets another
//! number for one store; a text that would pass the limit closes the batch before it; a text over it is a batch
//! alone), one batch at a time under the scan lock of the store. A test sets one byte when the count of the words
//! of a pattern must be of one text.

use std::borrow::Cow;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, OnceLock};

use tantivy::directory::RamDirectory;
use tantivy::query::{BitSetDocSet, ConstScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::Schema;
use tantivy::tokenizer::TokenizerManager;
use tantivy::{BitSet, DocId, DocSet, Index, Searcher, SeekDangerResult, SegmentReader, SingleSegmentIndexWriter, TantivyDocument, TERMINATED};

use crate::owners::{Counts, Texts, CALL_CACHE};
use crate::scan::Scan;
use crate::scan_stream::error;
use crate::span::{f, Fields};
use crate::store::{testing, ScanState};
use crate::tokenizer;

/// The most text bytes of one small index (a batch), but for a batch of one text that alone is larger.
const BATCH_BYTES: usize = 4 << 20;

/// See the module doc. `today`: today's query of one part of a text condition on the input (`which` 0) or the
/// output (1).
pub(crate) struct Reference {
    today: Box<dyn Query>,
    pub which: usize,
    fields: Fields,
    /// Of the store: the scan lock, and the counts of what the scan read.
    state: Arc<ScanState>,
    /// The test switch `testing::SCAN_SEARCH` when the query was built: every cut text is a candidate.
    every: bool,
    /// Of the store: the counts of the resolver of owners.
    counts: Counts,
}

impl Reference {
    /// The reference of the scan of this part and field of a query of the store.
    pub(crate) fn of(scan: &Scan, counts: Counts) -> Reference {
        Reference { today: scan.today.box_clone(), which: scan.which, fields: scan.fields, state: scan.state.clone(), every: scan.every, counts }
    }
}

impl Clone for Reference {
    fn clone(&self) -> Reference {
        Reference { today: self.today.box_clone(), which: self.which, fields: self.fields, state: self.state.clone(), every: self.every, counts: self.counts.clone() }
    }
}

impl std::fmt::Debug for Reference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Reference({}, {:?})", ["input", "output"][self.which], self.today)
    }
}

impl Query for Reference {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(ReferenceWeight {
            today: self.today.weight(scoring)?,
            query: self.today.box_clone(),
            small: OnceLock::new(),
            which: self.which,
            fields: self.fields,
            schema: scoring.schema().clone(),
            // The owners of a text are looked for in the segments of the searcher that the query runs on.
            searcher: scoring.searcher().cloned(),
            state: self.state.clone(),
            every: self.every,
            counts: self.counts.clone(),
        }))
    }
}

struct ReferenceWeight {
    today: Box<dyn Weight>,
    query: Box<dyn Query>,
    /// The same query for the small index (it has the schema of the store, so the same field): made once, when
    /// a segment first has a candidate.
    small: OnceLock<Box<dyn Weight>>,
    which: usize,
    fields: Fields,
    schema: Schema,
    searcher: Option<Searcher>,
    state: Arc<ScanState>,
    every: bool,
    counts: Counts,
}

/// The texts of some candidates of a segment, in a small index that is not finished yet.
struct Small {
    writer: SingleSegmentIndexWriter,
    /// The document of the segment, for each document of the small index.
    docs: Vec<DocId>,
    bytes: usize,
}

impl ReferenceWeight {
    fn small(&self) -> tantivy::Result<Small> {
        let tokenizers = TokenizerManager::default();
        tokenizers.register(tokenizer::NAME, tokenizer::field_analyzer());
        // One segment, made on this thread (Tantivy 0.27 `IndexBuilder::single_segment_index_writer`). The number
        // is the size of its first word table, not a limit.
        let writer = Index::builder().schema(self.schema.clone()).tokenizers(tokenizers).single_segment_index_writer(RamDirectory::create(), 4 << 20)?;
        Ok(Small { writer, docs: Vec::new(), bytes: 0 })
    }

    /// The live spans of the segment that the scan answers: with a pointer in the field. With the test switch: every
    /// cut text (a piece of its own or a recipe in the field). A list of its own, not `scan_stream::Cands`.
    fn candidates(&self, seg: &SegmentReader) -> tantivy::Result<Vec<DocId>> {
        let ff = seg.fast_fields();
        let r = ff.u64(f::PIECE_COLUMNS[4 + self.which])?;
        let p = if self.every || r.values.num_vals() > 0 { Some(ff.u64(f::PIECE_COLUMNS[self.which])?) } else { None };
        let Some(p) = p.filter(|p| r.values.num_vals() > 0 || (self.every && p.values.num_vals() > 0)) else { return Ok(Vec::new()) };
        let alive = seg.alive_bitset();
        let take = |doc: DocId| match self.every {
            true => r.values_for_doc(doc).next().is_some() || p.values_for_doc(doc).next().is_some(),
            false => r.values_for_doc(doc).next().is_some() && !r.values_for_doc(doc).eq(p.values_for_doc(doc)),
        };
        Ok((0..seg.max_doc()).filter(|doc| alive.is_none_or(|a| a.is_alive(*doc)) && take(*doc)).collect())
    }

    /// Runs today's query on a small index: the candidates that match go into `out`.
    fn matches(&self, small: Small, out: &mut BitSet) -> tantivy::Result<()> {
        let index = small.writer.finalize()?;
        let weight = match self.small.get() {
            Some(w) => w,
            None => {
                let w = self.query.weight(EnableScoring::disabled_from_schema(&self.schema))?;
                self.small.get_or_init(|| w)
            }
        };
        for segment in index.searchable_segments()? {
            let reader = SegmentReader::open(&segment)?;
            let mut hits = weight.scorer(&reader, 1.0)?;
            let mut doc = hits.doc();
            while doc != TERMINATED {
                out.insert(small.docs[doc as usize]);
                doc = hits.advance();
            }
        }
        Ok(())
    }

    /// The answer of a segment with candidates: today's answer for the others, a scan for the candidates.
    fn scan(&self, seg: &SegmentReader, candidates: Vec<DocId>, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        // Today's answer first, for the spans that are no candidates: what today's query refuses is refused before a
        // text is read.
        let mut today = self.today.scorer(seg, boost)?;
        let mut is_candidate = BitSet::with_max_value(seg.max_doc());
        for d in &candidates {
            is_candidate.insert(*d);
        }
        let mut docs = BitSet::with_max_value(seg.max_doc());
        let mut doc = today.doc();
        while doc != TERMINATED {
            // The scan answers alone for a candidate: today's answer for it is not taken.
            if !is_candidate.contains(doc) {
                docs.insert(doc);
            }
            doc = today.advance();
        }
        let Some(searcher) = &self.searcher else {
            return Err(tantivy::TantivyError::InternalError("the reference scan of a text with a pointer needs the searcher of its query".into()));
        };
        let store = seg.get_store_reader(1)?;
        let field = [self.fields.input, self.fields.output][self.which];
        let limit = match self.state.batch_bytes.load(Relaxed) {
            0 => BATCH_BYTES,
            n => n,
        };
        // A text that closed the batch before it: the first of the next one (built once).
        let mut waiting: Option<(DocId, String)> = None;
        let mut next = 0;
        while next < candidates.len() || waiting.is_some() {
            let _turn = self.state.turn(); // ONE batch in work in the store; let go at the end of this loop
            let mut texts = Texts::new(self.fields, Cow::Borrowed(searcher.segment_readers()), CALL_CACHE, self.counts.clone(), crate::packs::Set::none());
            let mut small = self.small()?;
            let add = |small: &mut Small, doc: DocId, text: String| -> tantivy::Result<()> {
                let mut d = TantivyDocument::default();
                small.bytes += text.len();
                d.add_text(field, text);
                small.writer.add_document(d)?;
                small.docs.push(doc);
                Ok(())
            };
            if let Some((doc, text)) = waiting.take() {
                add(&mut small, doc, text)?;
            }
            while next < candidates.len() {
                let doc = candidates[next];
                next += 1;
                let stored: TantivyDocument = store.get(doc)?;
                let text = texts.text(seg, doc, &stored, self.which).map_err(error)?.into_owned();
                for (count, n) in self.state.read.iter().zip([1, text.len() as u64, testing::text_sum(&text)]) {
                    count.fetch_add(n, Relaxed); // the sum wraps: `fetch_add` does
                }
                // The bytes are counted before the text goes into the small index. A text that would take the
                // batch over the limit closes the batch BEFORE it, and is the first text of the next one.
                if !small.docs.is_empty() && small.bytes + text.len() > limit {
                    waiting = Some((doc, text));
                    break;
                }
                add(&mut small, doc, text)?;
            }
            self.matches(small, &mut docs)?; // never empty: a batch starts with a text
        }
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }
}

impl ReferenceWeight {
    /// The answer of a segment. None: no candidate, today's query answers it.
    fn answer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Option<Box<dyn Scorer>>> {
        match self.candidates(seg)? {
            c if c.is_empty() => Ok(None),
            c => Ok(Some(self.scan(seg, c, boost)?)),
        }
    }
}

impl Weight for ReferenceWeight {
    // A segment with no candidate is today's in every way Tantivy asks it, as in the weight of the store (scan.rs):
    // what today's weight refuses there (`for_each_pruning` with scores off), the reference refuses too.

    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        match self.answer(seg, boost)? {
            None => self.today.scorer(seg, boost),
            Some(s) => Ok(s),
        }
    }

    fn scorer_danger(&self, seg: &SegmentReader, target: DocId, boost: tantivy::Score) -> tantivy::Result<(SeekDangerResult, Box<dyn Scorer>)> {
        let Some(mut scorer) = self.answer(seg, boost)? else { return self.today.scorer_danger(seg, target, boost) };
        let doc = scorer.doc();
        let found = match doc.cmp(&target) {
            std::cmp::Ordering::Less => scorer.seek_danger(target),
            std::cmp::Ordering::Equal => SeekDangerResult::Found,
            std::cmp::Ordering::Greater => SeekDangerResult::SeekLowerBound(doc),
        };
        Ok((found, scorer))
    }

    fn count(&self, seg: &SegmentReader) -> tantivy::Result<u32> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.today.count(seg) };
        Ok(match seg.alive_bitset() {
            Some(alive) => scorer.count(alive),
            None => scorer.count_including_deleted(),
        })
    }

    fn for_each(&self, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score)) -> tantivy::Result<()> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.today.for_each(seg, callback) };
        let mut doc = scorer.doc();
        while doc != TERMINATED {
            callback(doc, scorer.score());
            doc = scorer.advance();
        }
        Ok(())
    }

    fn for_each_no_score(&self, seg: &SegmentReader, callback: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.today.for_each_no_score(seg, callback) };
        let mut docs = Vec::new();
        let mut doc = scorer.doc();
        while doc != TERMINATED {
            docs.push(doc);
            doc = scorer.advance();
        }
        docs.chunks(tantivy::COLLECT_BLOCK_BUFFER_LEN).for_each(|chunk| callback(chunk));
        Ok(())
    }

    fn for_each_pruning(&self, threshold: tantivy::Score, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score) -> tantivy::Score) -> tantivy::Result<()> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.today.for_each_pruning(threshold, seg, callback) };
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

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.scorer(seg, 1.0)?.seek(doc) == doc {
            true => Ok(Explanation::new("the reference scan of a text with pieces", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}
