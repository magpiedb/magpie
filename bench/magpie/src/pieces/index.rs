// The two throw-away indexes of `magpie-bench pieces`: how they are built, checked after the merges, and measured.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use magpiedb::internals::{self, SpanDocs};
use serde_json::{json, Value};
use tantivy::columnar::{Column, StrColumn};
use tantivy::directory::{AntiCallToken, TerminatingWrite};
use tantivy::index::SegmentId;
use tantivy::merge_policy::NoMergePolicy;
use tantivy::postings::Postings;
use tantivy::schema::{Field, IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions, Value as _, FAST, STRING};
use tantivy::space_usage::PerFieldSpaceUsage;
use tantivy::store::{Compressor, StoreWriter, ZstdCompressor};
use tantivy::tokenizer::{PreTokenizedString, Token};
use tantivy::{DocAddress, DocSet, Index, IndexSettings, IndexWriter, Searcher, TantivyDocument, Term, TERMINATED};

use super::{hash64, Count, Counts, Opt, Rng, Spans, END, NONE, PIECE_TOKENIZER, START};
use crate::In;

pub const DOC_PIECE: u64 = 6;
/// The other doc store settings: every run also says what its stored documents take with them.
const SETTINGS: [(i32, usize); 2] = [(3, 16_384), (9, 1_048_576)];

#[derive(Clone, Copy)]
pub struct F {
    pub doc_type: Field,
    pub started_at: Field,
    pub trace_num: Field,
    pub input: Field,
    pub output: Field,
    /// The trace number as a term, on pieces only.
    pub p_trace: Field,
    /// The trace number as a term, on the spans that have a recipe (step 1 had one field for both).
    pub s_trace: Field,
    /// The number of the piece: one counter for the whole index (the design had a number inside the trace).
    pub p_num: Field,
    /// How many positions the piece has (the end mark is at this plus 1).
    pub p_len: Field,
    /// On a span: one term for each piece that its recipes name, the number of the piece.
    pub r_piece: Field,
    pub p_text: Field,
    pub r_in: Field,
    pub r_out: Field,
    pub r_in_end: Field,
    pub r_out_end: Field,
    /// W (step 1c): on a span, the words of its input and of its output when that text is kept as pieces. Span ids
    /// only: no positions, no counts. None: the index was built without them.
    pub w_in: Option<Field>,
    pub w_out: Option<Field>,
    /// How a recipe value is coded (`super::runs`).
    pub run_bits: u32,
    /// Step 1d (stay.rs). The id of the trace, a field of the store: the spans of a trace are found by it.
    pub trace_id: Field,
    /// On a span that brings new pieces: the number of its first new piece. Its new pieces have the numbers that
    /// follow, those of the input first.
    pub p_first: Field,
    /// For each new piece of the input / the output of a span: `end << 1 | gap`: the position after its last one
    /// in the index, and if a gap follows it (pointer pieces are between it and the next new piece).
    pub o_in: Field,
    pub o_out: Field,
    pub stay: bool,
    /// Step 1e: the stitches of the input / of the output of a span, with positions, not stored. `stitch`: the
    /// positions on each side of a seam that a stitch holds (0: the index has none).
    pub x_in: Option<Field>,
    pub x_out: Option<Field>,
    pub stitch: u32,
    /// Step 1f: the stitches are in slots, one for the first seam of two pieces only (`Opt::seam_first`). Not a
    /// part of the schema: the one who makes the schema sets it.
    pub seam_first: bool,
}

/// The schema of the store (`internals::store_schema`: with its fields of pieces, since schema 11), and after it the
/// fields that only the bench has. A field of pieces that the store has too is the store's field: `r_piece`,
/// `r_in`, `r_out`, `r_in_end`, `r_out_end`, `o_in`, `o_out`, with `stay` the words fields, and with `stitch` the
/// stitches (`x_in`, `x_out`, in the store since schema 11: the bench changes their options in their place, to its
/// own tokenizer, because step 1e gives a stitch as a text; the store gives it as tokens only). The store's `p_in`,
/// `p_out`, `pv_in` and `pv_out` stay empty here (the bench has `p_first`: one number for a span, and no stored
/// preview). `words`: the two fields of W.
/// `stay` (step 1d): the fields of pieces/stay.rs; the words fields then hold words that are given one by one
/// (the store's fields). Without `stay` (step 1c) the words fields get a whole text and the store's tokenizer: for
/// that the bench changes the options of these two fields, in their place.
pub fn schema(run_bits: u32, words: bool, stay: bool, stitch: u32) -> (Schema, F) {
    let core = internals::store_schema();
    let mut b = Schema::builder();
    let with_places = || TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer(super::STITCH_TOKENIZER).set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions));
    for (_, entry) in core.fields() {
        if words && !stay && (entry.name() == "w_in" || entry.name() == "w_out") {
            let ids_only = TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer(internals::TOKENIZER).set_fieldnorms(false).set_index_option(IndexRecordOption::Basic));
            b.add_text_field(entry.name(), ids_only);
        } else if stitch > 0 && (entry.name() == "x_in" || entry.name() == "x_out") {
            b.add_text_field(entry.name(), with_places());
        } else {
            b.add_field(entry.clone());
        }
    }
    let piece_text = TextOptions::default()
        .set_indexing_options(TextFieldIndexing::default().set_tokenizer(PIECE_TOKENIZER).set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions))
        .set_stored();
    let of = |name: &str| core.get_field(name).unwrap();
    let mut f = F {
        doc_type: of("doc_type"),
        started_at: of("started_at"),
        trace_num: of("trace_num"),
        input: of("input"),
        output: of("output"),
        p_trace: b.add_u64_field("p_trace", NumericOptions::default().set_indexed()),
        s_trace: b.add_u64_field("s_trace", NumericOptions::default().set_indexed()),
        p_num: b.add_u64_field("p_num", FAST),
        p_len: b.add_u64_field("p_len", FAST),
        r_piece: of("r_piece"),
        p_text: b.add_text_field("p_text", piece_text),
        r_in: of("r_in"),
        r_out: of("r_out"),
        r_in_end: of("r_in_end"),
        r_out_end: of("r_out_end"),
        w_in: words.then(|| of("w_in")),
        w_out: words.then(|| of("w_out")),
        run_bits,
        trace_id: of("trace_id"),
        p_first: b.add_u64_field("p_first", FAST),
        o_in: of("o_in"),
        o_out: of("o_out"),
        stay,
        x_in: None,
        x_out: None,
        stitch,
        seam_first: false,
    };
    if stitch > 0 {
        (f.x_in, f.x_out) = (Some(of("x_in")), Some(of("x_out")));
    }
    (b.build(), f)
}

impl F {
    pub fn piece(&self, trace: u64, started_at: i64, ord: u32, positions: u32, text: &str) -> TantivyDocument {
        let mut d = TantivyDocument::default();
        d.add_u64(self.doc_type, DOC_PIECE);
        d.add_i64(self.started_at, started_at);
        d.add_u64(self.trace_num, trace);
        d.add_u64(self.p_trace, trace);
        d.add_u64(self.p_num, ord as u64);
        d.add_u64(self.p_len, positions as u64);
        d.add_text(self.p_text, text);
        d
    }

    /// The document of a span as the store makes it. A text with a recipe is not set on the span; it has its runs
    /// in a column and its end bytes stored, and with W its words in `w_in` or `w_out` (the end bytes have no
    /// word). `word_texts`: only for a planted bug, another text for those words.
    pub fn span(&self, docs: &SpanDocs, span: In, trace: u64, recipes: &[(Vec<u64>, String); 2], word_texts: &[Option<String>; 2]) -> TantivyDocument {
        let cut = [!recipes[0].0.is_empty(), !recipes[1].0.is_empty()];
        let core = docs.doc(crate::to_span(span)).expect("a span of the data file is valid");
        let mut d = TantivyDocument::default();
        for (field, v) in core.field_values() {
            let which = if field == self.input && cut[0] { 0 } else if field == self.output && cut[1] { 1 } else { 2 };
            if which == 2 {
                d.add_field_value(field, v);
            } else if let Some(w) = [self.w_in, self.w_out][which] {
                d.add_text(w, word_texts[which].as_deref().unwrap_or_else(|| v.as_str().expect("a text")));
            }
        }
        d.add_u64(self.trace_num, trace);
        if cut[0] || cut[1] {
            d.add_u64(self.s_trace, trace);
        }
        // Each piece that the span uses, once.
        let mut ords: Vec<u32> = recipes.iter().flat_map(|r| r.0.iter()).flat_map(|v| { let (first, n) = super::run_of(*v, self.run_bits); first..first + n }).collect();
        ords.sort_unstable();
        ords.dedup();
        ords.iter().for_each(|o| d.add_u64(self.r_piece, *o as u64));
        for ((runs, end), (col, end_field)) in recipes.iter().zip([(self.r_in, self.r_in_end), (self.r_out, self.r_out_end)]) {
            runs.iter().for_each(|r| d.add_u64(col, *r));
            if !end.is_empty() {
                d.add_text(end_field, end);
            }
        }
        d
    }
}

impl F {
    /// Step 1d: the document of a span that keeps its new pieces. A text that is cut has, in `input` / `output`,
    /// one value for each new piece and an empty value for each gap between two runs; a text that is not cut has
    /// its one value as today, but no value when it is empty (an empty value is a gap).
    pub fn span_stay(&self, docs: &SpanDocs, span: In, trace: u64, recipes: &[(Vec<u64>, String); 2], kept: &[Option<super::stay::Kept>; 2]) -> TantivyDocument {
        let core = docs.doc(crate::to_span(span)).expect("a span of the data file is valid");
        let mut d = TantivyDocument::default();
        for (field, v) in core.field_values() {
            let which = if field == self.input { 0 } else if field == self.output { 1 } else { 2 };
            match kept.get(which).and_then(Option::as_ref) {
                Some(k) => k.values.iter().for_each(|x| d.add_text(field, x)),
                None if which < 2 && v.as_str() == Some("") => {}
                None => d.add_field_value(field, v),
            }
        }
        d.add_u64(self.trace_num, trace);
        let new: Vec<u32> = kept.iter().flatten().flat_map(|k| k.new.iter().copied()).collect();
        assert!(new.windows(2).all(|w| w[1] == w[0] + 1), "the new pieces of a span have numbers that follow each other");
        new.first().into_iter().for_each(|n| d.add_u64(self.p_first, *n as u64));
        let mut pointers: Vec<u32> = kept.iter().flatten().flat_map(|k| k.pointers.iter().copied()).collect();
        pointers.sort_unstable();
        pointers.dedup();
        pointers.iter().for_each(|o| d.add_u64(self.r_piece, *o as u64));
        let fields = [(self.r_in, self.r_in_end, self.o_in, self.w_in, self.x_in), (self.r_out, self.r_out_end, self.o_out, self.w_out, self.x_out)];
        for (which, (r, end_field, o, w, x)) in fields.into_iter().enumerate() {
            recipes[which].0.iter().for_each(|v| d.add_u64(r, *v));
            if !recipes[which].1.is_empty() {
                d.add_text(end_field, &recipes[which].1);
            }
            if let Some(k) = &kept[which] {
                k.table.iter().for_each(|v| d.add_u64(o, *v));
                if !k.words.is_empty() {
                    d.add_text(w.expect("an index of step 1d has the words fields"), &k.words);
                }
                k.stitches.iter().for_each(|s| d.add_text(x.expect("an index with stitches has their fields"), s));
                if !k.slots.is_empty() {
                    // Step 1f: one value, each word at its given position (Tantivy takes the tokens as they are).
                    let tokens = k.slots.iter().map(|(pos, word)| Token { offset_from: 0, offset_to: 0, position: *pos as usize, text: word.clone(), position_length: 1 }).collect();
                    d.add_pre_tokenized_text(x.expect("an index with stitches has their fields"), PreTokenizedString { text: String::new(), tokens });
                }
            }
        }
        d
    }
}

pub struct Build {
    pub(super) dir: PathBuf,
    pub(super) index: Index,
    writer: IndexWriter,
    seen: HashSet<SegmentId>,
    open: Vec<SegmentId>,
    groups: Vec<Vec<SegmentId>>,
}

impl Build {
    pub fn new(dir: &Path, schema: &Schema, zstd: i32, block: usize, stay: bool) -> Build {
        fs::create_dir_all(dir).unwrap();
        let settings = IndexSettings { docstore_compression: Compressor::Zstd(ZstdCompressor { compression_level: Some(zstd) }), docstore_blocksize: block, ..IndexSettings::default() };
        let index = Index::builder().schema(schema.clone()).settings(settings).create_in_dir(dir).unwrap();
        register(&index, stay);
        // One thread and 256 MB, as the store's default: the documents stay in the order they came.
        let writer: IndexWriter = index.writer_with_num_threads(1, 256 << 20).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        Build { dir: dir.to_path_buf(), index, writer, seen: HashSet::new(), open: Vec::new(), groups: Vec::new() }
    }

    pub fn add(&mut self, d: TantivyDocument) {
        self.writer.add_document(d).unwrap();
    }

    /// A commit. `end_group`: the segments since the last end are merged into one at the end.
    pub fn commit(&mut self, end_group: bool) {
        self.writer.commit().unwrap();
        for id in self.index.searchable_segment_ids().unwrap() {
            if self.seen.insert(id) {
                self.open.push(id);
            }
        }
        if end_group && !self.open.is_empty() {
            self.groups.push(std::mem::take(&mut self.open));
        }
    }

    /// Merges each group into one segment. Returns the index and (segments before, groups of 2 or more).
    pub(super) fn merge(mut self) -> (Idx, u64, u64) {
        let before = self.seen.len() as u64;
        let mut merged = 0;
        for g in &self.groups {
            if g.len() > 1 {
                self.writer.merge(g).wait().unwrap();
                merged += 1;
            }
        }
        self.writer.garbage_collect_files().wait().unwrap();
        self.writer.wait_merging_threads().unwrap();
        (Idx { dir: self.dir, searcher: self.index.reader().unwrap().searcher() }, before, merged)
    }
}

/// `stay`: the text fields of a span get the tokenizer of step 1d (`super::stay_analyzer`).
fn register(index: &Index, stay: bool) {
    index.tokenizers().register(internals::TOKENIZER, if stay { super::stay_analyzer() } else { internals::analyzer() });
    index.tokenizers().register(PIECE_TOKENIZER, super::piece_analyzer());
    index.tokenizers().register(super::STITCH_TOKENIZER, super::stitch_analyzer());
}

pub struct Idx {
    pub dir: PathBuf,
    pub searcher: Searcher,
}

/// The columns of one segment, and which span each document is.
pub struct Seg {
    /// document -> the number of the span in the file; `NONE` for a piece
    pub seq: Vec<u32>,
    pub trace_num: Column<u64>,
    pub p_num: Column<u64>,
    pub p_len: Column<u64>,
    pub r_in: Column<u64>,
    pub r_out: Column<u64>,
}

fn strings(col: &StrColumn) -> Vec<String> {
    let mut out = Vec::with_capacity(col.num_terms());
    let mut st = col.dictionary().stream().unwrap();
    while st.advance() {
        out.push(String::from_utf8(st.key().to_vec()).unwrap());
    }
    out
}

impl Idx {
    /// An index that a run of `pieces` left in its work folder.
    pub fn open(dir: &Path, schema: &Schema, stay: bool) -> Idx {
        let index = Index::open_in_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        assert!(&index.schema() == schema, "{}: the index was built with another schema (build it again)", dir.display());
        register(&index, stay);
        Idx { dir: dir.to_path_buf(), searcher: index.reader().unwrap().searcher() }
    }

    /// `by_id`: hash of (trace id, span id) -> the number of the span in the file.
    pub fn segs(&self, by_id: &HashMap<u64, u32>) -> Vec<Seg> {
        self.searcher
            .segment_readers()
            .iter()
            .map(|seg| {
                let ff = seg.fast_fields();
                let mut seq = vec![NONE; seg.max_doc() as usize];
                if let (Some(trace), Some(span)) = (ff.str("trace_id").unwrap(), ff.str("span_id").unwrap()) {
                    let (traces, ids) = (strings(&trace), strings(&span));
                    for (doc, slot) in seq.iter_mut().enumerate() {
                        if let (Some(t), Some(s)) = (trace.term_ords(doc as u32).next(), span.term_ords(doc as u32).next()) {
                            *slot = *by_id.get(&hash64((&traces[t as usize], &ids[s as usize]))).expect("a span of the index is a span of the file");
                        }
                    }
                }
                Seg { seq, trace_num: ff.u64("trace_num").unwrap(), p_num: ff.u64("p_num").unwrap(), p_len: ff.u64("p_len").unwrap(), r_in: ff.u64("r_in").unwrap(), r_out: ff.u64("r_out").unwrap() }
            })
            .collect()
    }
}

/// Reads every recipe back from the columns and compares it with what was written, value by value, in order.
pub(super) fn check_recipes(segs: &[Seg], spans: &Spans) -> Value {
    let (mut checked, mut differ, mut many) = (0u64, 0u64, 0u64);
    for seg in segs {
        for (doc, seq) in seg.seq.iter().enumerate().filter(|x| *x.1 != NONE) {
            let a: Vec<u64> = seg.r_in.values_for_doc(doc as u32).collect();
            let b: Vec<u64> = seg.r_out.values_for_doc(doc as u32).collect();
            (checked, many) = (checked + 1, many + (a.len() > 1 || b.len() > 1) as u64);
            differ += (hash64((&a, &b)) != spans.recipe[*seq as usize]) as u64;
        }
    }
    json!({"spans_checked": checked, "spans_with_a_recipe_of_2_runs_or_more": many, "spans_whose_recipe_differs": differ})
}

/// Builds the texts of spans taken at random again from the index (design 1.4), and compares them with the file.
fn read_back(idx: &Idx, f: &F, segs: &[Seg], spans: &Spans) -> Value {
    let s = &idx.searcher;
    let mut rng = Rng(0xBAC0_0072);
    let (mut tried, mut differ, mut pieces_read, mut missing) = (0u64, 0u64, 0u64, 0u64);
    let stored = |addr: DocAddress, field: Field| -> String {
        let d: TantivyDocument = s.doc(addr).unwrap();
        d.get_first(field).and_then(|v| v.as_str()).unwrap_or("").to_string()
    };
    let total: usize = segs.iter().map(|x| x.seq.len()).sum();
    let mut picked = 0;
    while picked < 400 && tried < 100_000 {
        tried += 1;
        let mut at = rng.below(total);
        let si = segs.iter().position(|x| if at < x.seq.len() { true } else { at -= x.seq.len(); false }).unwrap();
        let (seg, doc) = (&segs[si], at as u32);
        let seq = seg.seq[at];
        let recipes: [Vec<u64>; 2] = [seg.r_in.values_for_doc(doc).collect(), seg.r_out.values_for_doc(doc).collect()];
        if seq == NONE || recipes.iter().all(Vec::is_empty) {
            continue;
        }
        picked += 1;
        // The pieces of the trace: the term `p_trace`, then the column `p_num`.
        let trace = seg.trace_num.first(doc).unwrap();
        let mut by_ord: HashMap<u64, DocAddress> = HashMap::new();
        for (so, reader) in s.segment_readers().iter().enumerate() {
            let inv = reader.inverted_index(f.p_trace).unwrap();
            if let Some(mut p) = inv.read_postings(&Term::from_field_u64(f.p_trace, trace), IndexRecordOption::Basic).unwrap() {
                while p.doc() != TERMINATED {
                    if let Some(ord) = segs[so].p_num.first(p.doc()) {
                        by_ord.insert(ord, DocAddress::new(so as u32, p.doc()));
                    }
                    p.advance();
                }
            }
        }
        let addr = DocAddress::new(si as u32, doc);
        let want = spans.text[seq as usize];
        for (which, (runs, (inline, end))) in recipes.iter().zip([(f.input, f.r_in_end), (f.output, f.r_out_end)]).enumerate() {
            let mut text = String::new();
            for run in runs {
                let (first, count) = super::run_of(*run, f.run_bits);
                for ord in first..first + count {
                    match by_ord.get(&(ord as u64)) {
                        Some(a) => text.push_str(&stored(*a, f.p_text)),
                        None => missing += 1,
                    }
                    pieces_read += 1;
                }
            }
            text.push_str(&stored(addr, if runs.is_empty() { inline } else { end }));
            differ += (hash64(&text) != [want.0, want.1][which]) as u64;
        }
    }
    json!({"spans_with_a_recipe_read": picked, "pieces_read": pieces_read, "pieces_not_found": missing, "texts_that_differ": differ})
}

/// The column `p_len` of every piece against the place of its end mark in the index (the mark is at length + 1).
fn check_lengths(idx: &Idx, f: &F, segs: &[Seg]) -> Value {
    let (mut checked, mut differ) = (0u64, 0u64);
    let mut at = Vec::new();
    for (reader, seg) in idx.searcher.segment_readers().iter().zip(segs) {
        let inv = reader.inverted_index(f.p_text).unwrap();
        let Some(mut p) = inv.read_postings(&Term::from_field_text(f.p_text, END), IndexRecordOption::WithFreqsAndPositions).unwrap() else { continue };
        while p.doc() != TERMINATED {
            p.positions(&mut at);
            (checked, differ) = (checked + 1, differ + (at.len() != 1 || seg.p_len.first(p.doc()) != Some(at[0] as u64 - 1)) as u64);
            p.advance();
        }
    }
    json!({"pieces_checked": checked, "pieces_whose_length_differs": differ})
}

/// A small index with one document for each trace (its number, its start, its id), for the lists of traces of
/// `pieces-time`. A store has this in its traces index; pieces do not change it.
pub fn write_traces(dir: &Path, spans: &Spans) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let (schema, [num, start, id]) = traces_schema();
    let index = Index::create_in_dir(dir, schema).unwrap();
    let mut w: IndexWriter = index.writer_with_num_threads(1, 64 << 20).unwrap();
    w.set_merge_policy(Box::new(NoMergePolicy));
    let per_commit = spans.trace_id.len() / 5 + 1;
    for (n, (trace_id, at)) in spans.trace_id.iter().zip(&spans.trace_start).enumerate() {
        let mut d = TantivyDocument::default();
        d.add_u64(num, n as u64);
        d.add_i64(start, *at);
        d.add_text(id, trace_id);
        w.add_document(d).unwrap();
        if (n + 1) % per_commit == 0 {
            w.commit().unwrap();
        }
    }
    w.commit().unwrap();
    w.wait_merging_threads().unwrap();
}

pub fn traces_schema() -> (Schema, [Field; 3]) {
    let mut b = Schema::builder();
    let fields = [b.add_u64_field("trace_num", FAST), b.add_i64_field("started_at", FAST), b.add_text_field("trace_id", STRING | FAST)];
    (b.build(), fields)
}

// ---------- bytes ----------

/// Bytes of the files in a folder by the end of the file name (as `disk.rs` of the core).
pub(super) fn files(dir: &Path) -> BTreeMap<String, u64> {
    let mut by = BTreeMap::new();
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().to_string_lossy().to_string();
        let (stem, ext) = name.split_once('.').unwrap_or((&name, ""));
        let segment_file = stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit());
        let kind = if segment_file { ext.rsplit('.').next().unwrap_or(ext).to_string() } else { "other".to_string() };
        *by.entry(kind).or_insert(0) += e.metadata().unwrap().len();
    }
    by
}

fn per_field(u: &PerFieldSpaceUsage, into: &mut BTreeMap<String, u64>) {
    for fu in u.fields() {
        *into.entry(fu.field_name().to_string()).or_insert(0) += fu.total().get_bytes();
    }
}

/// What Tantivy says of an index: bytes per kind of data and per field, summed over the segments (as `disk.rs`).
pub(super) fn usage(s: &Searcher) -> Value {
    let u = s.space_usage().unwrap();
    let mut kinds: [BTreeMap<String, u64>; 5] = Default::default();
    let (mut data, mut offsets) = (0, 0);
    for seg in u.segments() {
        for (k, part) in [seg.termdict(), seg.postings(), seg.positions(), seg.fast_fields(), seg.fieldnorms()].into_iter().enumerate() {
            per_field(part, &mut kinds[k]);
        }
        data += seg.store().data_usage().get_bytes();
        offsets += seg.store().offsets_usage().get_bytes();
    }
    let [word_lists, span_lists, positions, columns, fieldnorms] = kinds;
    kinds_small(json!({
        "segments": s.segment_readers().len(),
        "docs": s.segment_readers().iter().map(|r| r.num_docs() as u64).sum::<u64>(),
        "stored_docs": {"blocks": data, "places_of_blocks": offsets},
        "span_lists": span_lists, "positions": positions, "word_lists": word_lists, "columns": columns, "fieldnorms": fieldnorms,
    }))
}

/// Takes the fields with almost nothing out of the lists (the schema has 100 fields; most are of the traces
/// index): a field under 64 bytes per segment goes into `other_fields`.
fn kinds_small(mut v: Value) -> Value {
    let floor = 64 * v["segments"].as_u64().unwrap();
    for kind in ["span_lists", "positions", "word_lists", "columns", "fieldnorms"] {
        let m = v[kind].as_object_mut().unwrap();
        let total: u64 = m.values().map(|x| x.as_u64().unwrap()).sum();
        let small: Vec<String> = m.iter().filter(|x| x.1.as_u64().unwrap() <= floor).map(|x| x.0.clone()).collect();
        let other: u64 = small.iter().map(|k| m.remove(k).unwrap().as_u64().unwrap()).sum();
        m.insert("other_fields".into(), json!(other));
        v[format!("{kind}_total")] = json!(total);
    }
    v
}

pub(super) fn bytes_of(u: &Value, kind: &str, field: &str) -> u64 {
    u[kind][field].as_u64().unwrap_or(0)
}

/// The words of a text field: different words (summed over the segments), list entries, positions.
pub(super) fn text_counts(s: &Searcher, fields: &[(&str, Field)]) -> Value {
    let mut by = serde_json::Map::new();
    for (name, field) in fields {
        let (mut words, mut entries, mut positions) = (0u64, 0u64, 0u64);
        for seg in s.segment_readers() {
            let inv = seg.inverted_index(*field).unwrap();
            positions += inv.total_num_tokens();
            let mut stream = inv.terms().stream().unwrap();
            while stream.advance() {
                (words, entries) = (words + 1, entries + stream.value().doc_freq as u64);
            }
        }
        by.insert(name.to_string(), json!({"words_of_all_segments": words, "span_list_entries": entries, "positions": positions}));
    }
    Value::Object(by)
}

impl TerminatingWrite for Count {
    fn terminate_ref(&mut self, _: AntiCallToken) -> io::Result<()> {
        Ok(())
    }
}

/// The stored documents of an index written again through Tantivy's own `StoreWriter`, segment by segment, into
/// counters: the pieces alone, the spans alone, and all in the order of the index, with each doc store setting.
/// Also their bytes before compression.
pub(super) fn stored(idx: &Idx, segs: &[Seg]) -> Value {
    // [pieces, spans, all] for each setting
    let counts: Vec<[Arc<AtomicU64>; 3]> = SETTINGS.iter().map(|_| Default::default()).collect();
    let (mut docs, mut before) = ([0u64; 2], [0u64; 2]);
    for (reader, seg) in idx.searcher.segment_readers().iter().zip(segs) {
        let mut writers: Vec<[StoreWriter; 3]> = SETTINGS
            .iter()
            .zip(&counts)
            .map(|((level, block), count)| {
                std::array::from_fn(|k| {
                    let to: Box<dyn TerminatingWrite + Send + Sync> = Box::new(Count(count[k].clone()));
                    StoreWriter::new(io::BufWriter::new(to), Compressor::Zstd(ZstdCompressor { compression_level: Some(*level) }), *block, true).unwrap()
                })
            })
            .collect();
        let store = reader.get_store_reader(2).unwrap();
        for doc in 0..reader.max_doc() {
            let bytes = store.get_document_bytes(doc).unwrap();
            let kind = (seg.seq[doc as usize] != NONE) as usize;
            (docs[kind], before[kind]) = (docs[kind] + 1, before[kind] + bytes.len() as u64);
            for w in &mut writers {
                w[kind].store_bytes(&bytes).unwrap();
                w[2].store_bytes(&bytes).unwrap();
            }
        }
        writers.into_iter().flatten().for_each(|w| w.close().unwrap());
    }
    let rows: Vec<Value> = SETTINGS
        .iter()
        .zip(&counts)
        .map(|((level, block), c)| {
            let [p, s, all] = [0, 1, 2].map(|k| c[k].load(Ordering::Relaxed));
            json!({"zstd_level": level, "block_bytes": block, "piece_documents_alone": p, "span_documents_alone": s, "all_in_the_order_of_the_index": all})
        })
        .collect();
    json!({"piece_documents": docs[0], "span_documents": docs[1], "piece_documents_bytes_before_compression": before[0], "span_documents_bytes_before_compression": before[1], "written_again": rows})
}

/// The bytes of the two marks in the lists and in the positions of `p_text`.
fn marks(idx: &Idx, f: &F) -> Value {
    let (mut lists, mut places, mut entries) = (0u64, 0u64, 0u64);
    for seg in idx.searcher.segment_readers() {
        let inv = seg.inverted_index(f.p_text).unwrap();
        for mark in [START, END] {
            if let Some(info) = inv.get_term_info(&Term::from_field_text(f.p_text, mark)).unwrap() {
                (lists, places, entries) = (lists + info.postings_range.len() as u64, places + info.positions_range.len() as u64, entries + info.doc_freq as u64);
            }
        }
    }
    json!({"list_entries": entries, "list_bytes": lists, "position_bytes": places})
}

pub(super) fn sum(m: &BTreeMap<String, u64>) -> u64 {
    m.values().sum()
}

/// The bytes of an index with each doc store setting, not built: its bytes, minus its .store files, plus its
/// stored documents written again with that setting (`stored`). On the seven data sets of step 1b this was within
/// 0.03% of an index built with zstd 9 and 1 MB blocks (results/pieces-1c-TABLES.md, section 7).
pub(super) fn other_settings(total: u64, files: &BTreeMap<String, u64>, stored: &Value) -> Value {
    let store = files.get("store").copied().unwrap_or(0);
    stored["written_again"].as_array().unwrap().iter().map(|r| json!({"zstd_level": r["zstd_level"], "block_bytes": r["block_bytes"], "bytes": total - store + r["all_in_the_order_of_the_index"].as_u64().unwrap()})).collect()
}

pub fn finish(opt: &Opt, schema: &Schema, f: &F, mut pieces: Build, mut today: Option<Build>, spans: &Spans, mut c: Counts, bad: Vec<Value>) -> Value {
    pieces.commit(true);
    today.iter_mut().for_each(|t| t.commit(true));
    let mut stop: Vec<String> = Vec::new();
    if c.c1_bad_texts > 0 {
        stop.push(format!("{} texts whose words or positions change with the cut (C1)", c.c1_bad_texts));
    }
    if c.c2_bad_pieces > 0 {
        stop.push(format!("{} pieces that are not the last of their text and have under 8 positions (C2)", c.c2_bad_pieces));
    }

    // The recipes before the merges and after them.
    eprintln!("check: the recipes, before the merges");
    let unmerged = Idx { dir: pieces.dir.clone(), searcher: pieces.index.reader().unwrap().searcher() };
    let recipes_before = check_recipes(&unmerged.segs(&spans.by_id), spans);
    drop(unmerged);
    eprintln!("merge");
    let (pieces, segments_before, groups_merged) = pieces.merge();
    let today = match &opt.today_from {
        // The control of another run on the same data file: a link to it, so that the query runs find it.
        Some(dir) => {
            let dir = fs::canonicalize(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            std::os::unix::fs::symlink(&dir, opt.work.join("today")).unwrap();
            let t = Idx::open(&dir, schema, false);
            assert!(t.searcher.num_docs() == c.spans, "{}: {} spans, the data file has {}", dir.display(), t.searcher.num_docs(), c.spans);
            Some(t)
        }
        None => today.map(|t| t.merge().0),
    };
    let segs = pieces.segs(&spans.by_id);
    eprintln!("check: the recipes after the merges, the length of each piece, and texts read back");
    let lengths = check_lengths(&pieces, f, &segs);
    if lengths["pieces_whose_length_differs"].as_u64() != Some(0) {
        stop.push(format!("pieces_whose_length_differs: {}", lengths["pieces_whose_length_differs"]));
    }
    let recipes_after = check_recipes(&segs, spans);
    let back = read_back(&pieces, f, &segs, spans);
    for (v, key) in [(&recipes_before, "spans_whose_recipe_differs"), (&recipes_after, "spans_whose_recipe_differs"), (&back, "texts_that_differ"), (&back, "pieces_not_found")] {
        if v[key].as_u64() != Some(0) {
            stop.push(format!("{key}: {}", v[key]));
        }
    }
    if recipes_after["spans_checked"].as_u64() != Some(c.spans) {
        stop.push(format!("{} spans in the pieces index, {} in the file", recipes_after["spans_checked"], c.spans));
    }

    eprintln!("measure: bytes");
    let files_p = files(&pieces.dir);
    let use_p = usage(&pieces.searcher);
    let stored_p = stored(&pieces, &segs);
    let marks = marks(&pieces, f);
    let mut text_fields = vec![("input", f.input), ("output", f.output), ("p_text", f.p_text)];
    text_fields.extend(f.w_in.map(|w| ("w_in", w)));
    text_fields.extend(f.w_out.map(|w| ("w_out", w)));
    let texts_p = text_counts(&pieces.searcher, &text_fields);
    c.piece_positions = texts_p["p_text"]["positions"].as_u64().unwrap() - marks["list_entries"].as_u64().unwrap();
    let today_segs = today.as_ref().map(|t| t.segs(&spans.by_id));
    let today_v = today.as_ref().map(|t| {
        let u = usage(&t.searcher);
        // Its stored documents written again: only by the run that built it.
        let stored_t = opt.today_from.is_none().then(|| stored(t, today_segs.as_ref().unwrap()));
        json!({
            "what": "The control: the same spans with their whole texts, as the store writes them today, built by this program with the same commits and merges as the pieces index. It is the span index only.",
            "built_by_another_run_on_the_same_data_file": opt.today_from.is_some(),
            "files": files(&t.dir), "bytes": sum(&files(&t.dir)), "bytes_with_other_doc_store_settings": stored_t.as_ref().map(|st| other_settings(sum(&files(&t.dir)), &files(&t.dir), st)), "tantivy": u,
            "stored": stored_t,
            "text_fields": text_counts(&t.searcher, &[("input", f.input), ("output", f.output)]),
        })
    });

    // The parts.
    let b = |kind: &str, field: &str| bytes_of(&use_p, kind, field);
    let index_of = |field: &str| json!({"span_lists": b("span_lists", field), "positions": b("positions", field), "word_lists": b("word_lists", field)});
    let total_p = sum(&files_p);
    let store_file = files_p.get("store").copied().unwrap_or(0);
    let at_build = stored_p["written_again"].as_array().unwrap().iter().find(|r| r["zstd_level"] == opt.zstd && r["block_bytes"] == opt.block as u64).cloned();
    let pieces_index = b("span_lists", "p_text") + b("positions", "p_text") + b("word_lists", "p_text");
    let inline_index: u64 = ["input", "output"].iter().map(|x| b("span_lists", x) + b("positions", x) + b("word_lists", x)).sum();
    let recipe_cols = b("columns", "r_in") + b("columns", "r_out");
    let join_fields = [("columns", "p_num"), ("columns", "p_len"), ("span_lists", "p_trace"), ("word_lists", "p_trace"), ("span_lists", "s_trace"), ("word_lists", "s_trace"), ("span_lists", "r_piece"), ("word_lists", "r_piece")];
    let join: u64 = join_fields.iter().map(|(kind, field)| b(kind, field)).sum();
    // What step 1b proposes to keep: p_num, p_len, r_piece, and p_trace on pieces. Not s_trace (step 2 by trace
    // is not used).
    let not_kept = b("span_lists", "s_trace") + b("word_lists", "s_trace");
    // W: the two words fields have span lists and word lists only (no positions, no fieldnorms, nothing stored).
    let words_fields: u64 = ["w_in", "w_out"].iter().map(|x| b("span_lists", x) + b("word_lists", x) + b("positions", x)).sum();
    let parts = json!({
        "what": "Real bytes of the pieces index (the span index of the design), by part. `stored_documents` is its .store files. The doc store compresses pieces and spans in one stream, so its split is measured apart: each kind written alone through Tantivy's StoreWriter with the same settings (`stored_alone`); the two do not add up to the file exactly. `rest` is everything else: the other fields of a span, the fieldnorms, the file ends.",
        "total": total_p,
        "stored_documents": store_file,
        "stored_alone": at_build,
        "pieces_index": index_of("p_text"),
        "inline_text_index": {"input": index_of("input"), "output": index_of("output")},
        "recipe_columns": {"r_in": b("columns", "r_in"), "r_out": b("columns", "r_out")},
        "join_fields": {
            "what": "The fields that the search and the reads of a text need. This index has all of them, so that each way of the search can be counted on one index. `total_without_the_fields_not_kept` is the index of the proposal: without s_trace (the trace term on spans).",
            "p_num_column": b("columns", "p_num"), "p_len_column": b("columns", "p_len"),
            "p_trace_lists": b("span_lists", "p_trace"), "p_trace_word_lists": b("word_lists", "p_trace"),
            "s_trace_lists": b("span_lists", "s_trace"), "s_trace_word_lists": b("word_lists", "s_trace"),
            "r_piece_lists": b("span_lists", "r_piece"), "r_piece_word_lists": b("word_lists", "r_piece"),
            "sum": join, "not_kept": not_kept,
        },
        "total_without_the_fields_not_kept": total_p - not_kept,
        "words_fields": {
            "what": "W: the words of the texts kept as pieces, on the span, with span ids only (w_in, w_out). `total_without_them` is this index without them and without the fields not kept: the index of step 1b.",
            "in_the_index": opt.words,
            "w_in": index_of("w_in"), "w_out": index_of("w_out"), "sum": words_fields,
            "total_without_them": total_p - not_kept - words_fields,
        },
        "fieldnorms": use_p["fieldnorms_total"],
        "rest": total_p - store_file - pieces_index - inline_index - recipe_cols - join - words_fields,
    });

    // What a piece document and a run cost, measured: against the control, which has the same spans.
    let per = today_v.as_ref().map(|t| {
        let tu = &t["tantivy"];
        let total = |u: &Value, kind: &str| u[format!("{kind}_total")].as_i64().unwrap();
        let named = |u: &Value, kind: &str, fields: &[&str]| fields.iter().map(|x| bytes_of(u, kind, x) as i64).sum::<i64>();
        let grow = |kind: &str, without: &[&str]| (total(&use_p, kind) - named(&use_p, kind, without)) - (total(tu, kind) - named(tu, kind, without));
        // Columns: all but the recipes. A column that every span has also grows: with pieces in the segment it
        // must say which documents have a value.
        let cols = grow("columns", &["r_in", "r_out"]);
        let text = ["input", "output", "p_text", "r_piece", "s_trace", "w_in", "w_out"];
        let lists = grow("span_lists", &text) + grow("word_lists", &text) + grow("positions", &text);
        let norms = total(&use_p, "fieldnorms") - total(tu, "fieldnorms");
        let mark_bytes = marks["list_bytes"].as_i64().unwrap() + marks["position_bytes"].as_i64().unwrap();
        let before = stored_p["piece_documents_bytes_before_compression"].as_i64().unwrap() - c.piece_bytes as i64;
        let all = cols + lists + norms + mark_bytes;
        let n = c.pieces.max(1) as f64;
        let per = |x: i64| (x as f64 / n * 100.0).round() / 100.0;
        json!({
            "what": "What it costs that a piece is a document, apart from its stored text and its words: this index minus the control, which has the same spans and no pieces. Columns: every column but the recipes (p_num and p_len; the time, the trace number and the type of each piece; and each column of a span field, which now also says which documents have a value). Lists: the lists and word lists of every field that is not a text and not on spans only (p_trace, the time, the type; not r_piece and s_trace, which are in `join_fields`). The stored document of a piece has bytes that are not its text (field numbers, the time, the lengths): counted before compression; they are inside `stored_documents`.",
            "pieces": c.pieces,
            "columns_growth": cols, "columns_growth_by_field": use_p["columns"].as_object().unwrap().iter().filter(|x| !["r_in", "r_out"].contains(&x.0.as_str())).map(|(k, v)| (k.clone(), json!(v.as_i64().unwrap() - bytes_of(tu, "columns", k) as i64))).collect::<serde_json::Map<String, Value>>(),
            "lists_and_word_lists_growth_of_fields_that_are_not_text": lists,
            "fieldnorms_growth": norms,
            "the_two_marks_in_lists_and_positions": mark_bytes,
            "sum": all,
            "bytes_per_piece": per(all),
            "bytes_per_piece_by_part": {"columns": per(cols), "lists_and_word_lists": per(lists), "fieldnorms": per(norms), "marks": per(mark_bytes)},
            "bytes_per_piece_without_fieldnorms": per(all - norms),
            "stored_bytes_per_piece_that_are_not_text_before_compression": per(before),
            "recipe_runs": c.runs,
            "recipe_column_bytes_per_run": (recipe_cols as f64 / c.runs.max(1) as f64 * 100.0).round() / 100.0,
        })
    });

    // Raw: the file. `full-history`: the file with the text replaced (as the estimate did).
    let raw = c.file_bytes - c.file_text_bytes + c.text_bytes;
    json!({
        "what": "magpie-bench pieces (bench/magpie/src/pieces.rs): the design of docs/DESIGN-PIECES.md built as a throw-away Tantivy index, with the store's tokenizer and schema. Real bytes and counted work. No times. The traces index of a store is not built here: it does not change with pieces.",
        "data": opt.name, "file": opt.file, "full_history": opt.full,
        "settings": {"zstd_level": opt.zstd, "block_bytes": opt.block, "piece_target_bytes": opt.target, "inline_under_bytes": super::INLINE_UNDER, "min_positions_of_a_middle_piece": super::MIN_WORDS, "known_end_piece_rule": opt.known_end, "recipe_value": format!("first * 2^{} + count - 1", opt.run_bits), "piece_time": if opt.hour_time { "the start of the hour" } else { "the start of the span that made it" },
            "words_fields": opt.words, "repeat_share": opt.repeat,
            "commit_every_text_bytes": super::COMMIT_BYTES, "one_segment_per_text_bytes": super::GROUP_BYTES, "indexing_threads": 1},
        "raw_bytes": raw,
        "stop": stop,
        "counts": {
            "spans": c.spans, "traces": c.traces, "file_bytes": c.file_bytes, "text_bytes": c.text_bytes, "texts": c.texts, "positions_of_all_text": c.positions,
            "inline_texts": c.inline_texts, "inline_bytes": c.inline_bytes, "texts_with_a_recipe": c.cut_texts, "bytes_of_texts_with_a_recipe": c.cut_bytes,
            "long_texts_that_stay_inline": c.long_inline_texts, "bytes_of_long_texts_that_stay_inline": c.long_inline_bytes, "their_bytes_in_pieces_seen_before": c.long_inline_seen_before,
            "piece_bytes_first_seen_in_an_inline_text": c.piece_bytes_seen_inline,
            "share_of_text_bytes_inline": (c.inline_bytes + c.long_inline_bytes) as f64 / c.text_bytes.max(1) as f64,
            "share_of_text_bytes_kept_as_pieces": c.cut_bytes as f64 / c.text_bytes.max(1) as f64,
            "end_bytes_kept_in_recipes": c.end_bytes, "recipes_with_end_bytes": c.recipes_with_end_bytes,
            "pieces": c.pieces, "piece_bytes": c.piece_bytes, "biggest_piece": c.biggest_piece,
            "share_of_text_in_pieces_that_is_a_repeat": (1.0 - (c.piece_bytes + c.end_bytes) as f64 / c.cut_bytes.max(1) as f64),
            "pieces_named_by_recipes": c.named, "runs": c.runs, "pieces_found_by_their_start": c.taken_by_start,
            "positions_of_the_pieces": c.piece_positions,
        },
        "cut_check": {
            "what": "C1: for every text with a recipe, each piece was tokenized alone with the store's tokenizer and compared, word by word (position, start byte, end byte), with the words of the whole text at that place. C2: a piece that is not the last of its text has 8 positions or more.",
            "texts_checked": c.cut_texts, "texts_whose_words_or_positions_differ": c.c1_bad_texts, "middle_pieces_under_8_positions": c.c2_bad_pieces, "examples": bad,
        },
        "merge_check": {
            "what": "Every recipe (the values of r_in and r_out of each span, in order) read from the columns and compared with what was written: before the merges (many small segments) and after each group of segments was merged into one. Then texts of spans taken at random were built again from the index: pieces by the term p_trace and the column p_num, their stored text, the end bytes.",
            "segments_before_the_merges": segments_before, "merges_of_2_segments_or_more": groups_merged, "segments_after": pieces.searcher.segment_readers().len(),
            "before": recipes_before, "after": recipes_after, "piece_lengths": lengths, "texts_read_back": back,
        },
        "pieces_index": {
            "bytes": total_p, "bytes_per_raw": total_p as f64 / raw as f64,
            "bytes_with_other_doc_store_settings": other_settings(total_p, &files_p, &stored_p),
            "bytes_without_the_words_fields_and_the_fields_not_kept": total_p - not_kept - words_fields,
            "bytes_without_the_fields_not_kept": total_p - not_kept, "bytes_without_the_fields_not_kept_per_raw": (total_p - not_kept) as f64 / raw as f64,
            "files": files_p, "parts": parts, "tantivy": use_p, "stored": stored_p, "marks": marks, "text_fields": texts_p, "per_piece_and_per_run": per,
        },
        "today_index": today_v,
        "queries": Value::Null,
    })
}

/// A short table on stdout.
pub fn table(r: &Value) {
    let raw = r["raw_bytes"].as_f64().unwrap();
    let pct = |v: &Value| format!("{:7.2}%", v.as_f64().unwrap_or(0.0) / raw * 100.0);
    let p = &r["pieces_index"];
    println!("\n{} (zstd {}, blocks of {} bytes, pieces of about {} bytes)", r["data"].as_str().unwrap(), r["settings"]["zstd_level"], r["settings"]["block_bytes"], r["settings"]["piece_target_bytes"]);
    println!("  raw {:.0} MB, {} spans, {} pieces, {} runs", raw / 1e6, r["counts"]["spans"], r["counts"]["pieces"], r["counts"]["runs"]);
    println!("  span index with pieces   {}   ({:.1} MB; {} without the fields that the proposal does not keep)", pct(&p["bytes"]), p["bytes"].as_f64().unwrap() / 1e6, pct(&p["bytes_without_the_fields_not_kept"]).trim());
    if let Some(t) = r["today_index"].as_object() {
        println!("  span index as today      {}   ({:.1} MB; the control of this program)", pct(&t["bytes"]), t["bytes"].as_f64().unwrap() / 1e6);
    }
    let parts = &p["parts"];
    let three = |v: &Value| json!(v["span_lists"].as_u64().unwrap() + v["positions"].as_u64().unwrap() + v["word_lists"].as_u64().unwrap());
    println!("    stored documents       {}   (pieces alone {}, spans alone {})", pct(&parts["stored_documents"]), pct(&parts["stored_alone"]["piece_documents_alone"]), pct(&parts["stored_alone"]["span_documents_alone"]));
    println!("    pieces: lists          {}", pct(&parts["pieces_index"]["span_lists"]));
    println!("    pieces: positions      {}", pct(&parts["pieces_index"]["positions"]));
    println!("    pieces: word lists     {}", pct(&parts["pieces_index"]["word_lists"]));
    println!("    recipe columns         {}", pct(&json!(parts["recipe_columns"]["r_in"].as_u64().unwrap() + parts["recipe_columns"]["r_out"].as_u64().unwrap())));
    println!("    fields of the search   {}   (not kept in the proposal: {})", pct(&parts["join_fields"]["sum"]), pct(&parts["join_fields"]["not_kept"]));
    println!("    inline text index      {}", pct(&json!(three(&parts["inline_text_index"]["input"]).as_u64().unwrap() + three(&parts["inline_text_index"]["output"]).as_u64().unwrap())));
    println!("    the rest               {}", pct(&parts["rest"]));
    println!("  cut check: {} texts, {} differ; recipes after merges: {} differ; texts read back: {} differ", r["cut_check"]["texts_checked"], r["cut_check"]["texts_whose_words_or_positions_differ"], r["merge_check"]["after"]["spans_whose_recipe_differs"], r["merge_check"]["texts_read_back"]["texts_that_differ"]);
    if r["queries"].is_object() {
        super::query::table(&r["queries"]);
    }
    for s in r["stop"].as_array().unwrap() {
        println!("  STOP: {}", s.as_str().unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A merge keeps the order of the values of one document in a number column (design 1.3, open question 2).
    /// Read in tantivy-columnar 0.27 (`column_values/merge.rs`, `MergedColumnValues`): with no deletes the columns
    /// of the segments are put one after the other; with deletes each live row gives its values in their order.
    /// The runs of `magpie-bench pieces` have no deletes, so the second way is tested here.
    #[test]
    fn a_merge_keeps_the_order_of_values() {
        let mut b = Schema::builder();
        let id = b.add_u64_field("id", NumericOptions::default().set_indexed().set_fast());
        let r = b.add_u64_field("r", FAST);
        let index = Index::create_in_ram(b.build());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 50 << 20).unwrap();
        w.set_merge_policy(Box::new(NoMergePolicy));
        let mut rng = Rng(3);
        let mut want: HashMap<u64, Vec<u64>> = HashMap::new();
        for doc in 0..6000u64 {
            // values that are not sorted, with repeats; many documents with none
            let vals: Vec<u64> = (0..rng.below(6)).map(|_| (rng.next() % 50) << 20 | rng.next() % 4).collect();
            let mut d = TantivyDocument::default();
            d.add_u64(id, doc);
            vals.iter().for_each(|v| d.add_u64(r, *v));
            w.add_document(d).unwrap();
            want.insert(doc, vals);
            if doc % 1000 == 999 {
                w.commit().unwrap();
            }
        }
        let check = |want: &HashMap<u64, Vec<u64>>, segments: usize| {
            let s = index.reader().unwrap().searcher();
            assert_eq!(s.segment_readers().len(), segments);
            let mut seen = 0;
            for seg in s.segment_readers() {
                let (ids, col) = (seg.fast_fields().u64("id").unwrap(), seg.fast_fields().u64("r").unwrap());
                for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                    assert_eq!(col.values_for_doc(doc).collect::<Vec<u64>>(), want[&ids.first(doc).unwrap()]);
                    seen += 1;
                }
            }
            assert_eq!(seen, want.len());
        };
        check(&want, 6);
        let ids = index.searchable_segment_ids().unwrap();
        w.merge(&ids[..3]).wait().unwrap();
        check(&want, 4);
        for doc in (0..6000u64).step_by(7) {
            w.delete_term(Term::from_field_u64(id, doc));
            want.remove(&doc);
        }
        w.commit().unwrap();
        w.merge(&index.searchable_segment_ids().unwrap()).wait().unwrap();
        check(&want, 1);
        w.wait_merging_threads().unwrap();
    }
}
