// `magpie-bench pieces`: the design of docs/DESIGN-PIECES.md with real bytes and counted work (ANU-72, steps 1
// 1b and 1c).
// It does not change the store. It builds two throw-away Tantivy indexes in a work folder, from one data file:
//   pieces:  the documents of the design (piece documents, span documents with recipe columns and inline texts)
//   today:   the same spans with their whole texts, as the store writes them now (the control)
// Both have the store's schema and tokenizer (`magpiedb::internals`), the same commits and the same merges.
// Counts and bytes only. No clock.
//
//   magpie-bench pieces <spans.ndjson> <work dir> <out.json> [zstd=3] [block=16384] [full-history] [target=1024]
//                       [no-known-end] [sizes-only] [name=<data set>] [run-bits=8] [span-time] [keep] [no-count]
//                       [words] [repeat=<share>] [today=<today index of another run>]          (step 1c)
//                       [stay]                                                                 (step 1d)
//                       [stitch=K]                                                             (step 1e)
//                       [first-seams] [own-under=N] [no-today]                                 (step 1f)
//                       [retime=<ms>] [commit-kb=N] [group-kb=N] [commit-anywhere]     (the last four: for tests)
//   magpie-bench pieces-count <work dir> <out.json>     the counted queries again, on the indexes of a run with `keep`
//                             (when <out.json> is a result file of `pieces`, only its `queries` are replaced)
//   magpie-bench pieces-time  <work dir> <out.json>     the same queries with a clock (pieces/time.rs)
//
// `pieces` leaves three files next to its indexes (`needles.json`, `answers.bin`, `ids.bin`): the needles and
// the answers of the scan. They hold text of the data: they stay in the work folder. In a result file the needles
// of a real data set (`real-*`) are written as a hash.
//
// What it checks, and stops on:
//   - the words and positions of the pieces of a text, put together, are the words and positions of the text (C1)
//   - a piece that is not the last of its text has 8 positions or more (C2)
//   - the recipe columns read back equal after the merges of segments, value by value, in order
//   - every answer of the two-step search is the set of spans that a scan of the raw texts finds
// `sizes-only`: only the pieces index and its bytes (for other piece sizes and rules).
// `full-history`: as `magpie-bench repeats`: the input of each model call is the whole context before it.
// `run-bits=N`: another coding of the recipe values (see `runs`). `span-time`: a piece holds the start time of the
// span that made it, not the start of its hour. `keep`: the work folder is not deleted at the end. `no-count`: the
// counted queries are not run (with `keep`: only the indexes, for `pieces-time`).
// Step 1c, two ideas, each with a switch:
// `words` (W): each span document also gets the words of its texts that are kept as pieces, in a field for each
// text field with span ids only (`w_in`, `w_out`: no positions, no counts). A search for one word then reads span
// lists only (join.rs, `Mode::words`). An index with these fields runs the configs of step 1c (query.rs).
// `repeat=<share>` (R): a text of 256 bytes or more is kept as pieces only when this share of its bytes or more is
// in pieces that its trace has seen before in this hour (in a piece, in an inline text, or earlier in this text).
// Else it stays on the span as today. The writer remembers the hash of each piece of an inline text, nothing more.
// `today=<dir>`: the control index is not built: the one of another run on the same data file is used (a link).
// Step 1d (`stay`): a new piece stays in the span that brings it. There are no piece documents. The span has its
// new pieces as the values of `input` / `output` (indexed with positions; the pieces that are next to each other
// in the text follow each other in the positions, and a gap of `stay::GAP` positions is between two runs), and for
// the pieces that an earlier span of the trace holds (pointers): their numbers as terms (`r_piece`) and their words
// that are not in the span's own text, with span ids only (`w_in`, `w_out`). The code is in pieces/stay.rs.
// Step 1e (`stitch=K`, with `stay`): for each seam of a text, the words of the K positions before it and after it,
// with positions, not stored (`x_in`, `x_out`).
// Step 1f, on top of `stay stitch=K`:
// `first-seams`: a stitch only for the FIRST seam of two pieces in a trace and hour; the stitches of a text are
// one value with a slot of positions for each (stay.rs, `Kept::slots`). The phrase search for such an index is in
// one.rs (`Pass::seam_pass`): a phrase of 9 positions or fewer needs no candidate, with a stitch of any size.
// `own-under=N`: a run of pointer pieces of under N bytes, in a text that has other pieces too, stays own text.
// `no-today`: the control index is not built (only the bytes of the pieces index; with `no-count`).
// `kinds-1f`: the needles of step 1f (`SEAM_KINDS`) also for an index with a stitch for every seam (step 1e).
// `retime=<ms>`: span number n starts at n * ms (the file's times are in no order: this puts the segments in time
// order, as live traffic does). `commit-anywhere`: a commit can come between two spans of one trace.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use magpiedb::internals::{self, SpanDocs, WordTokenizer};
use serde_json::{json, Value};
use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, TextAnalyzer, Token, TokenStream, Tokenizer};

use super::In;

mod classes;
mod index;
mod join;
mod one;
mod query;
mod stay;
mod time;

// The cut rules are the store's (`crates/core/src/cut.rs`, one copy, from ANU-72 build step 2 on): a text under
// `INLINE_UNDER` bytes stays on the span; a piece that is not the last of its text has `MIN_WORDS` positions or
// more (C2); the end of a text with no word in it stays in the recipe, up to 256 bytes (`internals::words_end`).
pub(crate) use magpiedb::internals::CUT_FROM as INLINE_UNDER;
pub use magpiedb::internals::MIN_POSITIONS as MIN_WORDS;
pub use magpiedb::internals::Tok;
const HOUR_MS: i64 = 3_600_000;
/// Both indexes commit after this much text, and the commits of this much text are merged into one segment.
/// The stores of today have 3 to 8 segments on these data sets (`results/disk-parts-*.json`).
const COMMIT_BYTES: u64 = 64 << 20;
const GROUP_BYTES: u64 = 600 << 20;
pub const NONE: u32 = u32::MAX;

pub struct Opt {
    pub file: String,
    pub work: PathBuf,
    pub out: String,
    pub name: String,
    pub zstd: i32,
    pub block: usize,
    pub full: bool,
    pub target: usize,
    pub known_end: bool,
    pub sizes_only: bool,
    /// The low bits of a recipe value that hold the length of a run (design: 20). 0: one value per piece.
    pub run_bits: u32,
    /// A piece holds the start of its hour, not the start time of the span that made it.
    pub hour_time: bool,
    /// Span number n starts at n * this many ms.
    pub retime: Option<i64>,
    /// Both indexes commit after this much text, and the commits of this much text are merged into one segment.
    pub commit_bytes: u64,
    pub group_bytes: u64,
    /// A commit can come inside a trace.
    pub commit_anywhere: bool,
    /// Keep the work folder (for `pieces-count` and `pieces-time`).
    pub keep: bool,
    /// Do not run the counted queries (to build the indexes for `pieces-time` only).
    pub no_count: bool,
    /// W: the words of the texts kept as pieces also go on the span, with span ids only.
    pub words: bool,
    /// R: a long text is kept as pieces only when this share of its bytes was seen before in its trace and hour.
    pub repeat: Option<f64>,
    /// The control index of another run on the same data file: it is not built again.
    pub today_from: Option<PathBuf>,
    /// Step 1d: a new piece stays in the span that brings it.
    pub stay: bool,
    /// Step 1e: a span also has, for each seam of a text, the words of this many positions before it and after
    /// it, with positions (`x_in`, `x_out`; stay.rs). 0: none (the index of step 1d).
    pub stitch: u32,
    /// Step 1f: a stitch only for the FIRST seam of two pieces in a trace and hour (`CutText::seam_first`), in a
    /// slot of positions of its own (`stay::SLOT`). A later span with the same two pieces one after the other
    /// points to both: the search finds it by the list of the second piece (one.rs).
    pub seam_first: bool,
    /// Step 1f: a run of pointer pieces of under this many bytes, in a text that also has other pieces, stays in
    /// its span as own text (`Cutter::copy_under`). 0: every repeat is a pointer.
    pub own_under: usize,
    /// The control index is not built (a run for the bytes of the pieces index only; needs `no-count`).
    pub no_today: bool,
    /// The needles of step 1f (`SEAM_KINDS`) are made, also for an index of step 1e (with `first-seams`: always).
    pub kinds_1f: bool,
}

// ---------- small tools ----------

/// FNV-1a: the token cache is asked once per word of the text.
#[derive(Default)]
pub struct Fnv(u64);
impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, b: &[u8]) {
        let mut h = if self.0 == 0 { 0xcbf2_9ce4_8422_2325 } else { self.0 };
        for x in b {
            h = (h ^ *x as u64).wrapping_mul(0x0100_0000_01b3);
        }
        self.0 = h;
    }
}
type FnvMap<K, V> = HashMap<K, V, BuildHasherDefault<Fnv>>;

pub fn hash64(x: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new(); // SipHash with fixed keys: the same on every run
    x.hash(&mut h);
    h.finish()
}

/// 128 bits for "the same piece". The bench also compares the bytes; the design would use a cryptographic hash.
fn hash128(b: &[u8]) -> u128 {
    (hash64(b) as u128) << 64 | hash64((0x9e37_79b9u64, b)) as u128
}

/// `PIECES_PLANT=<name>` plants one bug, to see that a check catches it (AGENTS.md). Never set it for a result.
/// The names: end-mark-early, left-without-end-mark, right-without-start-mark, no-run-border, no-middle (the search);
/// recipe-order (the recipe column); anchor-border-early,
/// anchor-no-own-words, piece-join-no-test, lazy-input-only, window-without-the-hour (the search of step 1b);
/// words-input-only, words-not-inline, words-new-pieces-only (W); prefilter-input-only, prefilter-both-fields,
/// prefilter-candidates-sure (the first filter of a phrase); repeat-forget-inline, repeat-ignore-known,
/// repeat-seen-not-made (R). Step 1d: stay-no-gap, stay-plen-one, stay-no-end-mark (the positions of the index);
/// stay-w-all-words, stay-w-first-pointer-only (W); stay-no-part-2, stay-maybe-left-only,
/// stay-border-of-pointed-only, stay-table-without-gaps, stay-output-numbers-from-first,
/// stay-owner-segment-without-pointers, stay-no-pointer-at-the-ends, stay-own-run-rule-for-long-parts,
/// stay-read-owners-of-pointed-pieces-only (the search);
/// stay-drop-second-run (the writer).
/// The three bugs of the cutter (cut-inside-word, cut-after-backslash, seven-words) have no switch any more: the
/// cutter is in the core. `results/anu72-step2/plant.py` plants them in `crates/core/src/cut.rs` and runs the
/// core's tests and the test `cut_rules` of this file.
pub fn plant(name: &str) -> bool {
    static PLANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PLANT.get_or_init(|| std::env::var("PIECES_PLANT").unwrap_or_default()) == name
}

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

// ---------- the tokenizers ----------

thread_local! {
    /// The words that `Tap` saw in the last text of this thread.
    static RAW: RefCell<Vec<Tok>> = const { RefCell::new(Vec::new()) };
}

/// Notes every word of the tokenizer inside it, before a filter drops the long ones.
#[derive(Clone)]
struct Tap<T>(T);
struct TapStream<S>(S);

impl<T: Tokenizer> Tokenizer for Tap<T> {
    type TokenStream<'a> = TapStream<T::TokenStream<'a>>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        RAW.with(|r| r.borrow_mut().clear());
        TapStream(self.0.token_stream(text))
    }
}

impl<S: TokenStream> TokenStream for TapStream<S> {
    fn advance(&mut self) -> bool {
        if !self.0.advance() {
            return false;
        }
        let t = self.0.token();
        RAW.with(|r| r.borrow_mut().push(Tok { pos: t.position as u32, from: t.offset_from as u32, to: t.offset_to as u32 }));
        true
    }
    fn token(&self) -> &Token {
        self.0.token()
    }
    fn token_mut(&mut self) -> &mut Token {
        self.0.token_mut()
    }
}

/// The store's analyzer (`internals::analyzer`: the word tokenizer, no long words, lower case), with a tap on the
/// tokenizer. `same_as_the_store` checks that the two give the same words.
fn tapped() -> TextAnalyzer {
    TextAnalyzer::builder(Tap(WordTokenizer::default())).filter(RemoveLongFilter::limit(internals::MAX_WORD_BYTES)).filter(LowerCaser).build()
}

pub const START: &str = "\u{1}";
pub const END: &str = "\u{2}";

/// The tokenizer of a piece (design 1.2): the start mark at position 0, each word at its position plus 1, the end
/// mark at "number of positions plus 1". It sees the words before the long ones are dropped.
#[derive(Clone)]
struct Marked<T> {
    inner: T,
    out: Token,
}
struct MarkedStream<'a, S> {
    inner: S,
    out: &'a mut Token,
    state: u8,
    end_pos: usize,
    len: usize,
}

impl<T: Tokenizer> Tokenizer for Marked<T> {
    type TokenStream<'a> = MarkedStream<'a, T::TokenStream<'a>>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        MarkedStream { inner: self.inner.token_stream(text), out: &mut self.out, state: 0, end_pos: 1, len: text.len() }
    }
}

impl<S: TokenStream> TokenStream for MarkedStream<'_, S> {
    fn advance(&mut self) -> bool {
        let mark = |out: &mut Token, text: &str, pos: usize, at: usize| {
            out.text.clear();
            out.text.push_str(text);
            (out.position, out.offset_from, out.offset_to, out.position_length) = (pos, at, at, 1);
        };
        match self.state {
            0 => {
                mark(self.out, START, 0, 0);
                self.state = 1;
            }
            1 if self.inner.advance() => {
                // A copy: the tokenizer inside counts its positions in its own token.
                let t = self.inner.token();
                self.out.text.clear();
                self.out.text.push_str(&t.text);
                (self.out.position, self.out.offset_from, self.out.offset_to) = (t.position + 1, t.offset_from, t.offset_to);
                self.end_pos = t.position + 2;
            }
            1 => {
                mark(self.out, END, self.end_pos - (plant("end-mark-early") && self.end_pos > 1) as usize, self.len);
                self.state = 2;
            }
            _ => return false,
        }
        true
    }
    fn token(&self) -> &Token {
        self.out
    }
    fn token_mut(&mut self) -> &mut Token {
        self.out
    }
}

pub const PIECE_TOKENIZER: &str = "magpie_piece";

pub fn piece_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(Marked { inner: WordTokenizer::default(), out: Token::default() })
        .filter(RemoveLongFilter::limit(internals::MAX_WORD_BYTES))
        .filter(LowerCaser)
        .build()
}

/// Step 1d: the mark of a gap between two runs of pieces of one text field of a span.
pub const GAP_MARK: &str = "\u{3}";

/// Step 1d: the tokenizer of `input` and `output` in an index where a span keeps its new pieces. Each new piece is
/// one value of the field. Tantivy puts the words of a value after the last position of the value before it
/// (postings_writer.rs, `index_text`: the next value starts at the largest `position + position_length`, plus 1).
/// So that the pieces of a run follow each other with no hole:
///   - every word has `position_length` 0;
///   - a piece that ends with words that are too long to index (they have a position and no entry) gets the end
///     mark at its last position.
/// An empty value is a gap between two runs: one mark that is `stay::gap()` positions long. A text field of a
/// span has no other empty value in such an index (`F::span_stay`).
#[derive(Clone)]
struct Glue<T> {
    inner: T,
    out: Token,
}
struct GlueStream<'a, S> {
    inner: S,
    out: &'a mut Token,
    /// 0: words. 1: a gap. 2: done.
    state: u8,
    last: usize,
    last_long: bool,
}

impl<T: Tokenizer> Tokenizer for Glue<T> {
    type TokenStream<'a> = GlueStream<'a, T::TokenStream<'a>>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        GlueStream { inner: self.inner.token_stream(text), out: &mut self.out, state: text.is_empty() as u8, last: 0, last_long: false }
    }
}

impl<S: TokenStream> TokenStream for GlueStream<'_, S> {
    fn advance(&mut self) -> bool {
        let mark = |out: &mut Token, text: &str, pos: usize, length: usize| {
            out.text.clear();
            out.text.push_str(text);
            (out.position, out.offset_from, out.offset_to, out.position_length) = (pos, 0, 0, length);
        };
        match self.state {
            0 if self.inner.advance() => {
                let t = self.inner.token();
                self.out.text.clear();
                self.out.text.push_str(&t.text);
                (self.out.position, self.out.offset_from, self.out.offset_to, self.out.position_length) = (t.position, t.offset_from, t.offset_to, plant("stay-plen-one") as usize);
                (self.last, self.last_long) = (t.position, t.text.len() >= internals::MAX_WORD_BYTES);
            }
            0 if self.last_long && !plant("stay-no-end-mark") => {
                mark(self.out, END, self.last, 0);
                self.state = 2;
            }
            1 if stay::gap() > 0 => {
                mark(self.out, GAP_MARK, 0, stay::gap() as usize - 1);
                self.state = 2;
            }
            _ => return false,
        }
        true
    }
    fn token(&self) -> &Token {
        self.out
    }
    fn token_mut(&mut self) -> &mut Token {
        self.out
    }
}

/// Step 1e: the tokenizer of `x_in` and `x_out`. Each value is a stitch (stay.rs). Every word is `STITCH_GAP`
/// positions after its place in the value, so two stitches of a span are that far apart: no phrase of 9 positions
/// or fewer matches across two of them, also when a stitch ends with a word that is too long to index.
pub const STITCH_TOKENIZER: &str = "magpie_stitch";
pub const STITCH_GAP: usize = 32;

#[derive(Clone)]
struct Shift<T> {
    inner: T,
    out: Token,
}
struct ShiftStream<'a, S> {
    inner: S,
    out: &'a mut Token,
}

impl<T: Tokenizer> Tokenizer for Shift<T> {
    type TokenStream<'a> = ShiftStream<'a, T::TokenStream<'a>>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        ShiftStream { inner: self.inner.token_stream(text), out: &mut self.out }
    }
}

impl<S: TokenStream> TokenStream for ShiftStream<'_, S> {
    fn advance(&mut self) -> bool {
        if !self.inner.advance() {
            return false;
        }
        // The tokenizer counts its positions in its own token: this one is a copy.
        let t = self.inner.token();
        self.out.text.clear();
        self.out.text.push_str(&t.text);
        (self.out.position, self.out.offset_from, self.out.offset_to, self.out.position_length) = (t.position + if plant("1e-stitches-with-no-gap") { 0 } else { STITCH_GAP }, t.offset_from, t.offset_to, t.position_length);
        true
    }
    fn token(&self) -> &Token {
        self.out
    }
    fn token_mut(&mut self) -> &mut Token {
        self.out
    }
}

pub fn stitch_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(Shift { inner: WordTokenizer::default(), out: Token::default() }).filter(RemoveLongFilter::limit(internals::MAX_WORD_BYTES)).filter(LowerCaser).build()
}

pub fn stay_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(Glue { inner: WordTokenizer::default(), out: Token::default() }).filter(RemoveLongFilter::limit(internals::MAX_WORD_BYTES)).filter(LowerCaser).build()
}

/// (position, word) of a text, as the store indexes it.
pub fn words(an: &mut TextAnalyzer, text: &str) -> Vec<(u32, String)> {
    let mut ts = an.token_stream(text);
    let mut out = Vec::new();
    while ts.advance() {
        out.push((ts.token().position as u32, ts.token().text.clone()));
    }
    out
}

// ---------- the data file ----------

pub struct Row {
    pub seq: u32,
    pub new_trace: bool,
    pub span: In,
    pub line_bytes: u64,
    /// Text bytes of the line as it is in the file (input + output), before `full-history` changed the input.
    pub file_text_bytes: u64,
}

/// Every span of the file, in file order. `full`: the input of a model call is its whole context (repeats.rs).
pub fn read(file: &str, full: bool, mut f: impl FnMut(Row)) {
    let mut r = BufReader::with_capacity(8 << 20, File::open(file).unwrap_or_else(|e| panic!("{file}: {e}")));
    let (mut line, mut trace, mut context, mut seq) = (String::new(), String::new(), String::new(), 0u32);
    let mut done: HashSet<u64> = HashSet::new();
    while r.read_line(&mut line).unwrap() > 0 {
        if line.trim().is_empty() {
            line.clear();
            continue;
        }
        let mut span: In = serde_json::from_str(&line).expect("bad span line");
        let new_trace = seq == 0 || span.trace_id != trace;
        if new_trace {
            assert!(done.insert(hash64(&span.trace_id)), "the spans of trace {} are not together in the file", span.trace_id);
            trace.clone_from(&span.trace_id);
            context.clear();
        }
        let file_text_bytes = (span.input.len() + span.output.len()) as u64;
        if full && span.span_type == "model_generation" {
            context.push_str(&span.input);
            span.input.clone_from(&context);
            context.push('\n');
            context.push_str(&span.output);
            context.push('\n');
        }
        f(Row { seq, new_trace, span, line_bytes: line.len() as u64, file_text_bytes });
        seq += 1;
        line.clear();
    }
}

// ---------- the cutter (design 2.1) ----------

/// The words of a text and the places where a cut changes no word.
struct Places<'a> {
    text: &'a str,
    toks: &'a [Tok],
    /// The positions of the text: the position of its last word, plus 1.
    positions: u32,
}

impl<'a> Places<'a> {
    /// `toks`: the words of `text` (`Cutter::words`).
    fn new(text: &'a str, toks: &'a [Tok]) -> Places<'a> {
        Places { text, toks, positions: toks.last().map_or(0, |t| t.pos + 1) }
    }
    /// The position of the first word that starts at or after byte `p`.
    fn pos_at(&self, p: usize) -> u32 {
        self.toks.get(self.first_from(p)).map_or(self.positions, |t| t.pos)
    }
    /// The first word that starts at or after byte `p`: its place in `toks`.
    fn first_from(&self, p: usize) -> usize {
        self.toks.partition_point(|t| (t.from as usize) < p)
    }
    /// `p` is strictly inside a word: the end of that word. The words are in the order of their starts, and their
    /// ends never go back (the pairs of Thai or Korean overlap; an escape variant ends where its word ends).
    fn inside(&self, p: usize) -> Option<usize> {
        self.toks.get(self.toks.partition_point(|t| t.to as usize <= p)).filter(|t| (t.from as usize) < p).map(|t| t.to as usize)
    }
    /// A cut at `p` changes no word and no position: between two characters, inside no word, and not right after a
    /// backslash (the tokenizer counts the backslashes before a word, for JSON escapes).
    fn safe(&self, p: usize) -> bool {
        p == 0 || p == self.text.len() || (self.text.is_char_boundary(p) && self.inside(p).is_none() && self.text.as_bytes()[p - 1] != b'\\')
    }
}

/// The store's cutter (`internals::Cutter`: rules 1, 3 and 4), and what the store does not have yet: rule 2 (a
/// piece that ended an earlier text of the trace starts here), the table of the trace, R, and the seams.
pub struct Cutter {
    rules: internals::Cutter,
    known_end: bool,
    raw: WordTokenizer,
    scratch: Vec<Tok>,
    /// Step 1f, "which repeat becomes a pointer": the pieces of a text that the trace has already and that follow
    /// each other (a run) stay own text when the run has under this many bytes and is not the whole text. Such a
    /// piece gets a new number; the table keeps the first one, so a later repeat points to the first owner.
    pub copy_under: usize,
}

/// The pieces of one text.
#[derive(Default)]
pub struct CutText {
    /// The number of each piece, in the order of the text.
    pub ords: Vec<u32>,
    /// The first position (a position of the text) of each piece.
    pub first_pos: Vec<u32>,
    /// Where the end bytes start.
    pub end: usize,
    /// (number, bytes of the text, positions) of the pieces that are new in their trace and hour.
    pub new: Vec<(u32, std::ops::Range<usize>, u32)>,
    /// The words of a piece alone are not the words of the text there (C1), or a middle piece is too short (C2).
    pub c1_bad: u32,
    pub c2_bad: u32,
    pub taken_by_start: u32,
    pub biggest: usize,
    /// The bytes of each piece in the text, in order (also when the text stays inline).
    pub ranges: Vec<std::ops::Range<usize>>,
    /// For each piece of the text, in order: this text brings it (it is new in its trace and hour).
    pub own: Vec<bool>,
    /// R: the text stays on the span. Then only `ranges` and `seen_before` are set.
    pub inline: bool,
    /// R: the bytes of the text in pieces that the trace has seen before in this hour.
    pub seen_before: usize,
    /// R: the bytes of the new pieces that were first seen in an inline text (that text is stored twice).
    pub new_seen_inline: usize,
    /// Step 1e. For each piece but the last: a SEAM is between it and the next piece of the text. No seam: the
    /// next piece has the next number and was made right after this one, in one text (the two are then next to
    /// each other in the text of their owner, and a phrase over them is in the owner's own text).
    pub seam: Vec<bool>,
    /// Step 1f. For each seam: no earlier text of the trace and hour has these two pieces one after the other
    /// (false where `seam` is false). The two pieces of a seam say what its stitch is, so one stitch is enough
    /// for a trace and hour.
    pub seam_first: Vec<bool>,
    /// Step 1f (`Cutter::copy_under`): the pieces of this text that are a repeat and stay own text, and their bytes.
    pub copies: u32,
    pub copy_bytes: usize,
}

struct Known {
    ord: u32,
    /// (positions, words, hash of the words) of the piece when it is tokenized alone.
    sig: (u32, u32, u64),
    bytes: Box<[u8]>,
}

struct Tail {
    len: usize,
    hash: u128,
    positions: u32,
}

/// What the writer would keep for a trace it has in memory (design 4.2): its pieces by hash, per hour.
#[derive(Default)]
pub struct TraceTable {
    next_ord: u32,
    known: HashMap<(i64, u128), Known>,
    /// The pieces that ended a text, by hour and their first 16 bytes.
    tails: HashMap<(i64, [u8; 16]), Vec<Tail>>,
    /// R: the pieces of the texts that stayed inline, by hour and hash. Nothing of them is stored.
    seen: HashSet<(i64, u128)>,
    /// Step 1e: the numbers of the pieces whose next number is the next piece of the text that made both.
    glued: HashSet<u32>,
    /// Step 1f: the seams that a text of the trace has had: (the piece before, the piece after).
    stitched: HashSet<(u32, u32)>,
}

impl TraceTable {
    /// Remembers a piece that ended a text, once.
    fn tail(&mut self, hour: i64, piece: &[u8], hash: u128, positions: u32) {
        let list = self.tails.entry((hour, piece[..16].try_into().unwrap())).or_default();
        if list.len() < 8 && !list.iter().any(|t| t.hash == hash) {
            list.push(Tail { len: piece.len(), hash, positions });
        }
    }
}

/// The words of `[s, e)` as they are in the whole text, relative to the piece: (positions, words, hash).
fn sig(pl: &Places, s: usize, e: usize) -> (u32, u32, u64) {
    let (a, z) = (pl.first_from(s), pl.first_from(e));
    let base = pl.pos_at(s);
    (pl.pos_at(e) - base, (z - a) as u32, sig_hash(pl.toks[a..z].iter().map(|t| (t.pos - base, t.from - s as u32, t.to - s as u32))))
}

fn sig_hash(toks: impl Iterator<Item = (u32, u32, u32)>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    toks.for_each(|t| t.hash(&mut h));
    h.finish()
}

impl Cutter {
    pub fn new(target: usize, known_end: bool) -> Cutter {
        Cutter { rules: internals::Cutter::new(target), known_end, raw: WordTokenizer::default(), scratch: Vec::new(), copy_under: 0 }
    }

    /// The words of a piece tokenized alone: (positions, words, hash).
    fn alone(&mut self, piece: &str) -> (u32, u32, u64) {
        self.scratch.clear();
        let mut ts = self.raw.token_stream(piece);
        while ts.advance() {
            let t = ts.token();
            self.scratch.push(Tok { pos: t.position as u32, from: t.offset_from as u32, to: t.offset_to as u32 });
        }
        (self.scratch.last().map_or(0, |t| t.pos + 1), self.scratch.len() as u32, sig_hash(self.scratch.iter().map(|t| (t.pos, t.from, t.to))))
    }

    /// Cuts one text of 256 bytes or more. `toks`: its words from the store's tokenizer, before the filters.
    /// `repeat` (R): the text is kept as pieces only when this share of its bytes or more is in pieces that the
    /// trace has seen before in this hour; else nothing is made, and the hashes of its pieces are remembered.
    pub fn cut(&mut self, table: &mut TraceTable, hour: i64, text: &str, toks: &[Tok], repeat: Option<f64>) -> CutText {
        let b = text.as_bytes();
        let pl = Places::new(text, toks);
        self.rules.read(text);
        // 1. The end with no word in it.
        let mut out = CutText { end: internals::words_end(b.len(), toks), ..Default::default() };
        let end = out.end;
        // The pieces of the text: (start, end, hash, found by its start). The table is only read here: a piece of
        // this text cannot change where a later piece of this text is cut.
        let mut plan: Vec<(usize, usize, u128, bool)> = Vec::new();
        let mut s = 0;
        while s < end {
            // 2. A piece that ended an earlier text of this trace and hour, found again by its first 16 bytes.
            let mut taken = None;
            if self.known_end && end - s >= 16 {
                if let Some(list) = table.tails.get(&(hour, b[s..s + 16].try_into().unwrap())) {
                    for t in list {
                        let e = s + t.len;
                        if e > end || taken.is_some_and(|(len, _)| t.len <= len) {
                            continue;
                        }
                        if e < end && (t.positions < MIN_WORDS || !pl.safe(e)) {
                            continue;
                        }
                        if hash128(&b[s..e]) == t.hash {
                            taken = Some((t.len, t.hash));
                        }
                    }
                }
            }
            let (e, hash) = match taken {
                Some((len, hash)) => (s + len, hash),
                // 3. and 4. Cut by content, at a safe place.
                None => {
                    let e = self.rules.piece_end(text, s, end);
                    (e, hash128(&b[s..e]))
                }
            };
            plan.push((s, e, hash, taken.is_some()));
            s = e;
        }
        out.ranges = plan.iter().map(|p| p.0..p.1).collect();
        // R: inline or pieces.
        if let Some(share) = repeat {
            let mut here: HashSet<u128> = HashSet::new();
            let before = |table: &TraceTable, hash: u128| (table.known.contains_key(&(hour, hash)) && !plant("repeat-ignore-known")) || table.seen.contains(&(hour, hash));
            out.seen_before = plan.iter().filter(|p| before(table, p.2) || !here.insert(p.2)).map(|p| p.1 - p.0).sum();
            if (out.seen_before as f64) < share * b.len() as f64 {
                out.inline = true;
                for &(s, e, hash, _) in &plan {
                    let new = !table.known.contains_key(&(hour, hash)) && !plant("repeat-forget-inline") && table.seen.insert((hour, hash));
                    if new && self.known_end && e == end && e - s >= 16 {
                        table.tail(hour, &b[s..e], hash, sig(&pl, s, e).0);
                    }
                }
                return out;
            }
        }
        // Step 1f: the runs of repeats that stay own text.
        let mut copy = vec![false; plan.len()];
        if self.copy_under > 0 {
            let repeat: Vec<bool> = (0..plan.len()).map(|i| table.known.contains_key(&(hour, plan[i].2)) || plan[..i].iter().any(|p| p.2 == plan[i].2)).collect();
            let mut i = 0;
            while i < plan.len() {
                let a = i;
                while i < plan.len() && repeat[i] == repeat[a] {
                    i += 1;
                }
                let bytes: usize = plan[a..i].iter().map(|p| p.1 - p.0).sum();
                if repeat[a] && i - a < plan.len() && bytes < self.copy_under {
                    copy[a..i].iter_mut().for_each(|c| *c = true);
                }
            }
        }
        for (pi, (s, e, hash, by_start)) in plan.into_iter().enumerate() {
            out.taken_by_start += by_start as u32;
            let in_text = sig(&pl, s, e);
            if e < end && in_text.0 < MIN_WORDS {
                out.c2_bad += 1;
            }
            out.biggest = out.biggest.max(e - s);
            out.first_pos.push(pl.pos_at(s));
            out.own.push(copy[pi] || !table.known.contains_key(&(hour, hash)));
            let ord = match table.known.get(&(hour, hash)) {
                Some(k) if copy[pi] => {
                    assert!(*k.bytes == b[s..e], "two different pieces with one hash");
                    if k.sig != in_text {
                        out.c1_bad += 1;
                    }
                    let ord = table.next_ord;
                    table.next_ord += 1;
                    out.new.push((ord, s..e, k.sig.0));
                    (out.copies, out.copy_bytes) = (out.copies + 1, out.copy_bytes + e - s);
                    ord
                }
                Some(k) => {
                    assert!(*k.bytes == b[s..e], "two different pieces with one hash");
                    if k.sig != in_text {
                        out.c1_bad += 1;
                    }
                    k.ord
                }
                None => {
                    let sig = self.alone(&text[s..e]);
                    if sig != in_text {
                        out.c1_bad += 1;
                    }
                    let ord = table.next_ord;
                    table.next_ord += 1;
                    table.known.insert((hour, hash), Known { ord, sig, bytes: b[s..e].into() });
                    if self.known_end && e == end && e - s >= 16 {
                        table.tail(hour, &b[s..e], hash, sig.0);
                    }
                    let seen_inline = table.seen.contains(&(hour, hash));
                    out.new_seen_inline += if seen_inline { e - s } else { 0 };
                    // The piece of an inline text was never stored: its document is made now.
                    if !(seen_inline && plant("repeat-seen-not-made")) {
                        out.new.push((ord, s..e, sig.0));
                    }
                    ord
                }
            };
            out.ords.push(ord);
        }
        for i in 1..out.ords.len() {
            if out.own[i - 1] && out.own[i] {
                table.glued.insert(out.ords[i - 1]);
            }
            let by_numbers = out.ords[i] == out.ords[i - 1] + 1;
            let seam = !(by_numbers && (table.glued.contains(&out.ords[i - 1]) || plant("1e-seam-by-the-numbers-only")));
            out.seam.push(seam);
            out.seam_first.push(seam && table.stitched.insert((out.ords[i - 1], out.ords[i])));
        }
        out
    }
}

/// A recipe as the column holds it: one value per run of numbers that follow each other,
/// `first number * 2^bits + (count - 1)`. The design has `first * 2^20 + count`: the same bits. A run holds at
/// most 2^bits pieces; with 0 bits each piece has a value of its own.
pub fn runs(ords: &[u32], bits: u32) -> Vec<u64> {
    let full = (1u64 << bits) - 1;
    let mut out: Vec<u64> = Vec::new();
    let mut last = None;
    for &o in ords {
        match (last, out.last_mut()) {
            (Some(l), Some(run)) if o == l + 1 && (*run & full) < full => *run += 1,
            _ => out.push((o as u64) << bits),
        }
        last = Some(o);
    }
    out
}

/// (first number, count) of a recipe value.
pub fn run_of(v: u64, bits: u32) -> (u32, u32) {
    ((v >> bits) as u32, (v & ((1 << bits) - 1)) as u32 + 1)
}

// ---------- needles, and the truth: a scan of the raw texts with the store's words ----------

#[derive(Clone, Debug)]
pub struct Part {
    /// (offset from the first word, word). A dropped long word leaves a hole in the offsets.
    pub words: Vec<(u32, String)>,
    /// Positions from the first word to the last.
    pub len: u32,
    /// The word may be anywhere inside a longer word (`Text::contains` with one word).
    pub contains: bool,
}

#[derive(Clone)]
pub struct Needle {
    /// word | words | phrase | contains
    pub kind: &'static str,
    /// Why it was taken.
    pub why: String,
    pub text: String,
    /// `words`: one part for each run of letters between spaces (D39). Else one part.
    pub parts: Vec<Part>,
}

impl Needle {
    pub fn new(an: &mut TextAnalyzer, kind: &'static str, why: &str, text: &str) -> Option<Needle> {
        let pieces: Vec<&str> = if kind == "words" || kind == "word" { text.split_whitespace().collect() } else { vec![text] };
        let mut parts = Vec::new();
        for p in pieces {
            let w = words(an, p);
            let first = w.first()?.0;
            let part = Part { len: w.last().unwrap().0 - first + 1, words: w.into_iter().map(|(pos, word)| (pos - first, word)).collect(), contains: kind == "contains" };
            if part.contains && (part.words.len() != 1 || !part.words[0].1.is_ascii()) {
                return None;
            }
            parts.push(part);
        }
        (!parts.is_empty()).then(|| Needle { kind, why: why.to_string(), text: text.to_string(), parts })
    }
    /// One phrase of two words or more.
    pub fn one_phrase(&self) -> bool {
        self.parts.len() == 1 && self.parts[0].words.len() > 1
    }
}

struct TruthPart {
    needle: u32,
    words: Vec<(u32, u32)>,
    len: u32,
}

pub struct Truth {
    /// word -> (its number among the words of the needles, the `contains` needles it has inside)
    cache: FnvMap<Box<str>, (u32, u32)>,
    vocab: HashMap<String, u32>,
    /// (the letters, the part)
    contains: Vec<(String, u32)>,
    /// word number -> the parts that start with it
    starts: Vec<Vec<u32>>,
    parts: Vec<TruthPart>,
    needle_parts: Vec<std::ops::Range<usize>>,
    one_phrase: Vec<bool>,
    hits: Vec<(u32, u32)>,
    /// For the span that is read now: the fewest borders that a match of each part crosses (255: no match).
    best: Vec<u8>,
    touched: Vec<u32>,
    /// For each needle: the spans that match.
    pub spans: Vec<Vec<u32>>,
    /// For each needle that is one phrase: its spans by the fewest borders a match crosses (0, 1, 2 or more), and
    /// all its matches by the borders they cross.
    pub span_cross: Vec<[u64; 3]>,
    pub match_cross: Vec<[u64; 3]>,
    /// For each needle: its spans by where their matches are, as bits (`SHORT`, `LONG`, `PIECES`).
    pub place_spans: Vec<[u64; 8]>,
    /// The number of the text that is read now, and for each part the last text that had it.
    text_no: u32,
    in_text: Vec<u32>,
    /// The parts that the text read now has, and for each part the places of its matches in the span read now.
    now: Vec<u32>,
    place: Vec<u8>,
    /// Step 1d. The hits of the `contains` parts in the text read now: (position, part).
    chits: Vec<(u32, u32)>,
    /// Step 1d, for each needle that is one phrase: its matches by where they are (`CASES`), and its spans that
    /// have no match in their own text (every match of the span has a word in a pointer piece).
    pub case_matches: Vec<[u64; 6]>,
    pub only_pointers: Vec<u64>,
    /// For each part: the span read now has a match in its own text.
    own_match: Vec<bool>,
}

/// Step 1d: where a match of a phrase is. A piece of a text is the span's own (new in its trace and hour) or a
/// pointer (an earlier span of the trace holds it).
pub const CASES: [&str; 6] = [
    "in the span's own text (inline, or own pieces only)", "inside one pointer piece", "across two pointer pieces", "from an own piece into a pointer piece",
    "from a pointer piece into an own piece", "across three pieces or more, with a pointer piece",
];

/// Where a text is kept: on the span because it is short, on the span because too little of it is a repeat (R),
/// or as pieces.
pub const SHORT: u8 = 0;
pub const LONG: u8 = 1;
pub const PIECES: u8 = 2;

impl Truth {
    pub fn new(needles: &[Needle]) -> Truth {
        let mut t = Truth {
            cache: Default::default(),
            vocab: HashMap::new(),
            contains: Vec::new(),
            starts: Vec::new(),
            parts: Vec::new(),
            needle_parts: Vec::new(),
            one_phrase: needles.iter().map(Needle::one_phrase).collect(),
            hits: Vec::new(),
            best: Vec::new(),
            touched: Vec::new(),
            spans: vec![Vec::new(); needles.len()],
            span_cross: vec![[0; 3]; needles.len()],
            match_cross: vec![[0; 3]; needles.len()],
            place_spans: vec![[0; 8]; needles.len()],
            text_no: 1,
            in_text: Vec::new(),
            now: Vec::new(),
            place: Vec::new(),
            chits: Vec::new(),
            case_matches: vec![[0; 6]; needles.len()],
            only_pointers: vec![0; needles.len()],
            own_match: Vec::new(),
        };
        for (n, needle) in needles.iter().enumerate() {
            let from = t.parts.len();
            for p in &needle.parts {
                let id = t.parts.len() as u32;
                if p.contains {
                    assert!(t.contains.len() < 32, "at most 32 `contains` needles");
                    t.contains.push((p.words[0].1.clone(), id));
                    t.parts.push(TruthPart { needle: n as u32, words: Vec::new(), len: 1 });
                    continue;
                }
                let words: Vec<(u32, u32)> = p
                    .words
                    .iter()
                    .map(|(o, w)| {
                        let next = t.vocab.len() as u32;
                        (*o, *t.vocab.entry(w.clone()).or_insert(next))
                    })
                    .collect();
                t.starts.resize(t.vocab.len(), Vec::new());
                t.starts[words[0].1 as usize].push(id);
                t.parts.push(TruthPart { needle: n as u32, words, len: p.len });
            }
            t.needle_parts.push(from..t.parts.len());
        }
        t.best = vec![255; t.parts.len()];
        t.in_text = vec![0; t.parts.len()];
        t.place = vec![0; t.parts.len()];
        t.own_match = vec![false; t.parts.len()];
        t
    }

    /// One word of the text that is read now.
    #[inline]
    pub fn word(&mut self, pos: u32, word: &str) {
        let (id, inside) = match self.cache.get(word) {
            Some(x) => *x,
            None => {
                let id = self.vocab.get(word).copied().unwrap_or(NONE);
                let inside = self.contains.iter().enumerate().filter(|(_, c)| word.contains(c.0.as_str())).fold(0u32, |m, (i, _)| m | 1 << i);
                if self.cache.len() < 3_000_000 {
                    self.cache.insert(word.into(), (id, inside));
                }
                (id, inside)
            }
        };
        if id != NONE {
            self.hits.push((pos, id));
        }
        if inside != 0 {
            for i in (0..self.contains.len()).filter(|i| inside & 1 << i != 0) {
                let part = self.contains[i].1;
                self.chits.push((pos, part));
                self.mark(part, 0);
            }
        }
    }

    fn mark(&mut self, part: u32, crossed: u8) {
        if self.in_text[part as usize] != self.text_no {
            self.in_text[part as usize] = self.text_no;
            self.now.push(part);
        }
        let b = &mut self.best[part as usize];
        if *b == 255 {
            self.touched.push(part);
        }
        *b = (*b).min(crossed);
    }

    /// The end of one text (an input or an output). `first_pos`: the first position of each of its pieces; empty
    /// for an inline text. `place`: where the text is kept. `own` (step 1d; else empty): for each piece, the span
    /// brings it; then the place of a match is `LONG` (the span's own text) or `PIECES` (it has a word in a pointer).
    pub fn end_text(&mut self, first_pos: &[u32], place: u8, own: &[bool]) {
        let stay = !own.is_empty();
        let piece = |pos: u32| first_pos.partition_point(|p| *p <= pos).saturating_sub(1);
        if stay {
            for &(pos, part) in &self.chits {
                self.place[part as usize] |= 1 << if own[piece(pos)] { LONG } else { PIECES };
            }
        }
        self.chits.clear();
        let hits = std::mem::take(&mut self.hits);
        let has = |pos: u32, id: u32| hits[hits.partition_point(|h| h.0 < pos)..].iter().take_while(|h| h.0 == pos).any(|h| h.1 == id);
        for &(x, id) in &hits {
            for i in 0..self.starts[id as usize].len() {
                let pi = self.starts[id as usize][i];
                let part = &self.parts[pi as usize];
                if part.words.len() == 1 && stay {
                    let bit = 1u8 << if own[piece(x)] { LONG } else { PIECES };
                    if self.place[pi as usize] & bit == 0 || self.best[pi as usize] != 0 {
                        self.mark(pi, 0);
                        self.place[pi as usize] |= bit;
                    }
                    continue;
                }
                if part.words.len() == 1 {
                    if self.best[pi as usize] != 0 || self.in_text[pi as usize] != self.text_no {
                        self.mark(pi, 0);
                    }
                    continue;
                }
                if !part.words[1..].iter().all(|(o, w)| has(x + o, *w)) {
                    continue;
                }
                // The borders inside the match: pieces that start after its first position, up to its last.
                let (last, needle) = (x + part.len - 1, part.needle as usize);
                let crossed = (first_pos.partition_point(|p| *p <= last) - first_pos.partition_point(|p| *p <= x)).min(2);
                self.match_cross[needle][crossed] += 1;
                let case = if !stay {
                    0
                } else {
                    let (i0, i1) = (piece(x), piece(last));
                    match (i1 - i0, own[i0], own[i1]) {
                        _ if own[i0..=i1].iter().all(|o| *o) => 0,
                        (0, ..) => 1,
                        (1, false, false) => 2,
                        (1, true, false) => 3,
                        (1, false, true) => 4,
                        _ => 5,
                    }
                };
                self.case_matches[needle][case] += 1;
                if stay {
                    self.place[pi as usize] |= 1 << if case == 0 { LONG } else { PIECES };
                }
                self.own_match[pi as usize] |= case == 0;
                self.mark(pi, crossed as u8);
            }
        }
        self.hits = hits;
        self.hits.clear();
        for p in self.now.drain(..) {
            if !stay {
                self.place[p as usize] |= 1 << place;
            }
        }
        self.text_no += 1;
    }

    pub fn end_span(&mut self, seq: u32) {
        let mut needles: Vec<u32> = self.touched.iter().map(|p| self.parts[*p as usize].needle).collect();
        needles.sort_unstable();
        needles.dedup();
        for n in needles {
            let parts = self.needle_parts[n as usize].clone();
            if parts.clone().all(|p| self.best[p] != 255) {
                self.spans[n as usize].push(seq);
                self.place_spans[n as usize][parts.clone().fold(0, |m, p| m | self.place[p]) as usize] += 1;
                if self.one_phrase[n as usize] {
                    self.span_cross[n as usize][self.best[parts.start] as usize] += 1;
                    self.only_pointers[n as usize] += !self.own_match[parts.start] as u64;
                }
            }
        }
        for p in self.touched.drain(..) {
            self.best[p as usize] = 255;
            self.place[p as usize] = 0;
            self.own_match[p as usize] = false;
        }
    }
}

/// Texts of spans taken at random from the whole file, to take needles from.
fn sample(opt: &Opt, rng: &mut Rng) -> Vec<String> {
    const TEXTS: usize = 1500;
    const BYTES: usize = 200_000;
    let (mut texts, mut seen) = (Vec::with_capacity(TEXTS), 0usize);
    read(&opt.file, opt.full, |row| {
        for text in [&row.span.input, &row.span.output] {
            if text.is_empty() {
                continue;
            }
            seen += 1;
            let at = if texts.len() < TEXTS { texts.len() } else { rng.below(seen) };
            if at < TEXTS {
                let mut cut = text.len().min(BYTES);
                while !text.is_char_boundary(cut) {
                    cut -= 1;
                }
                if at == texts.len() {
                    texts.push(text[..cut].to_string());
                } else {
                    texts[at] = text[..cut].to_string();
                }
            }
        }
    });
    texts
}

/// The needles: the ones of the benchmark, and words and phrases from the data itself.
fn needles(opt: &Opt, texts: &[String], rng: &mut Rng) -> Vec<Needle> {
    let mut an = internals::analyzer();
    let mut out: Vec<Needle> = Vec::new();
    let add = |out: &mut Vec<Needle>, an: &mut TextAnalyzer, kind, why: &str, text: &str| {
        if text.len() <= 2000 && !out.iter().any(|n| n.text == text && n.kind == kind) {
            out.extend(Needle::new(an, kind, why, text));
        }
    };
    // The benchmark's (bench/SPEC.md): Q1, Q2, Q3 with its decoy, Q12.
    let dir = Path::new(&opt.file).parent().unwrap();
    if let Ok(t) = fs::read(dir.join("truth.json")) {
        let t: Value = serde_json::from_slice(&t).unwrap();
        for (key, kind, why) in [("RARE", "word", "Q1"), ("COMMON", "word", "Q2"), ("PHRASE", "phrase", "Q3"), ("DECOY", "phrase", "Q3 decoy")] {
            if let Some(n) = t["needles"][key].as_str() {
                add(&mut out, &mut an, kind, why, n);
            }
        }
    }
    if let Ok(t) = fs::read(dir.join("truth-extra.json")) {
        let t: Value = serde_json::from_slice(&t).unwrap();
        if let Some(n) = t["params"]["SUBSTRING"].as_str() {
            add(&mut out, &mut an, "contains", "Q12", n);
        }
    }
    // The words of each sample text: (position, word, bytes), and in how many texts each word is.
    let mut tapped = tapped();
    let mut toks: Vec<Vec<(u32, String, usize, usize)>> = Vec::new();
    let mut df: HashMap<String, u32> = HashMap::new();
    for text in texts {
        let mut ts = tapped.token_stream(text);
        let mut list = Vec::new();
        while ts.advance() {
            let t = ts.token();
            list.push((t.position as u32, t.text.clone(), t.offset_from, t.offset_to));
        }
        let different: HashSet<&str> = list.iter().map(|t| t.1.as_str()).collect();
        different.into_iter().for_each(|w| *df.entry(w.to_string()).or_insert(0) += 1);
        toks.push(list);
    }
    let mut by_df: Vec<(&String, u32)> = df.iter().map(|(w, n)| (w, *n)).collect();
    by_df.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    // Words: the three most common, four near each share of the sample texts, and rare ones.
    for (w, _) in by_df.iter().take(3) {
        add(&mut out, &mut an, "word", "one of the 3 most common words of the sample", w);
    }
    for share in [0.5, 0.2, 0.1, 0.05, 0.02, 0.01] {
        let want = (texts.len() as f64 * share) as u32;
        let at = by_df.partition_point(|x| x.1 > want);
        for (w, _) in by_df.iter().skip(at.saturating_sub(2)).take(4) {
            add(&mut out, &mut an, "word", &format!("in about {share} of the sample texts"), w);
        }
    }
    let rare: Vec<&String> = by_df.iter().filter(|x| x.1 <= 2 && x.0.len() >= 3).map(|x| x.0).collect();
    for _ in 0..35.min(rare.len()) {
        add(&mut out, &mut an, "word", "in 1 or 2 of the sample texts", rare[rng.below(rare.len())]);
    }
    let long: Vec<usize> = (0..texts.len()).filter(|i| toks[*i].len() >= 12).collect();
    if long.is_empty() {
        return out;
    }
    // A run of words of a text, as it is written there.
    let slice = |i: usize, a: usize, z: usize| &texts[i][toks[i][a].2..toks[i][z].3];
    // Two words of one text.
    for _ in 0..15 {
        let i = long[rng.below(long.len())];
        let (a, b) = (rng.below(toks[i].len()), rng.below(toks[i].len()));
        add(&mut out, &mut an, "words", "two words of one sample text", &format!("{} {}", toks[i][a].1, toks[i][b].1));
    }
    // Phrases of 2 to 6 words from random places.
    for _ in 0..90 {
        let i = long[rng.below(long.len())];
        let n = 2 + rng.below(5);
        let a = rng.below(toks[i].len() - n);
        add(&mut out, &mut an, "phrase", "2 to 6 words from a random place", slice(i, a, a + n - 1));
    }
    // Phrases over a cut, and phrases over a whole short piece. The cuts are those of the content alone.
    let mut cutter = Cutter::new(opt.target, false);
    let mut borders: Vec<(usize, usize)> = Vec::new(); // (text, index of the first word after a cut)
    let mut middles: Vec<(usize, usize, usize)> = Vec::new(); // (text, first word of a middle piece, first word after it)
    for &i in &long {
        if texts[i].len() < INLINE_UNDER {
            continue;
        }
        let raw: Vec<Tok> = toks[i].iter().map(|t| Tok { pos: t.0, from: t.2 as u32, to: t.3 as u32 }).collect();
        // The sample words are after the long-word filter: a text with a dropped word is not used here.
        if raw.windows(2).any(|w| w[1].pos > w[0].pos + 1) {
            continue;
        }
        let cut = cutter.cut(&mut TraceTable::default(), 0, &texts[i], &raw, None);
        let word_at = |pos: u32| toks[i].partition_point(|t| t.0 < pos);
        for (k, p) in cut.first_pos.iter().enumerate().skip(1) {
            borders.push((i, word_at(*p)));
            if let Some(next) = cut.first_pos.get(k + 1) {
                if next - p <= 60 {
                    middles.push((i, word_at(*p), word_at(*next)));
                }
            }
        }
    }
    for _ in 0..60.min(borders.len()) {
        let (i, w) = borders[rng.below(borders.len())];
        let (a, z) = (w.saturating_sub(1 + rng.below(4)), (w + rng.below(4)).min(toks[i].len() - 1));
        add(&mut out, &mut an, "phrase", "over a cut of the content", slice(i, a, z));
    }
    for _ in 0..25.min(middles.len()) {
        let (i, a, z) = middles[rng.below(middles.len())];
        let (a, z) = (a.saturating_sub(1 + rng.below(3)), (z + rng.below(3)).min(toks[i].len() - 1));
        add(&mut out, &mut an, "phrase", "over a whole piece (three pieces)", slice(i, a, z));
    }
    // Phrases that a search without the marks would find: words from inside a piece, then the first words of the
    // next piece; and the last words of a piece, then words from inside the next.
    for n in 0..30.min(borders.len()) {
        let (i, w) = borders[rng.below(borders.len())];
        if w < 12 || w + 12 > toks[i].len() {
            continue;
        }
        let word = |k: usize| toks[i][k].1.as_str();
        let (text, why) = if n % 2 == 0 {
            (format!("{} {} {} {}", word(w - 8), word(w - 7), word(w), word(w + 1)), "words from inside a piece, then the start of the next piece")
        } else {
            (format!("{} {} {} {}", word(w - 2), word(w - 1), word(w + 6), word(w + 7)), "the end of a piece, then words from inside the next piece")
        };
        add(&mut out, &mut an, "phrase", why, &text);
    }
    // Phrases that are not in the data (the scan says if one is): the words of a phrase in the other order.
    for _ in 0..15 {
        let i = long[rng.below(long.len())];
        let n = 3 + rng.below(3);
        let a = rng.below(toks[i].len() - n);
        let rev: Vec<&str> = toks[i][a..a + n].iter().rev().map(|t| t.1.as_str()).collect();
        add(&mut out, &mut an, "phrase", "the words of a phrase in the other order", &rev.join(" "));
    }
    for i in 0..5 {
        add(&mut out, &mut an, "word", "a word that is not in the data", &format!("zqnosuchword{i}"));
    }
    add(&mut out, &mut an, "phrase", "a phrase that is not in the data", "zqnosuchword0 zqnosuchword1 zqnosuchword2");
    // Letters inside a word.
    let ascii: Vec<&String> = by_df.iter().filter(|x| x.0.len() >= 6 && x.0.bytes().all(|b| b.is_ascii_lowercase())).map(|x| x.0).collect();
    for _ in 0..6.min(ascii.len()) {
        let w = ascii[rng.below(ascii.len())];
        let n = 3 + rng.below(2);
        let a = 1 + rng.below(w.len() - n - 1);
        add(&mut out, &mut an, "contains", "3 or 4 letters from inside a sample word", &w[a..a + n]);
    }
    // New in step 1b, after all the needles of step 1 (so those stay the same): a phrase over a cut with one of its
    // words changed. A search that finds the border from one word and does not look at the others finds it.
    for _ in 0..40.min(borders.len()) {
        let (i, w) = borders[rng.below(borders.len())];
        if w < 2 || w + 2 > toks[i].len() {
            continue;
        }
        let mut words: Vec<&str> = (w - 2..w + 2).map(|k| toks[i][k].1.as_str()).collect();
        let (slot, other) = (rng.below(4), toks[i][rng.below(toks[i].len())].1.as_str());
        if words[slot] != other {
            words[slot] = other;
            add(&mut out, &mut an, "phrase", CHANGED, &words.join(" "));
        }
    }
    // New in step 1c, after all the needles of step 1b (so those stay the same): a phrase of three words, each from
    // another sample text. The needles above that are not in the data have all their words from one text, so a
    // span has them all: the first filter of a phrase (join.rs, `candidates`) can find nothing only for these.
    for _ in 0..40 {
        let words: Vec<&str> = (0..3).map(|_| { let i = long[rng.below(long.len())]; toks[i][rng.below(toks[i].len())].1.as_str() }).collect();
        add(&mut out, &mut an, "phrase", APART, &words.join(" "));
    }
    out
}

/// Why a needle of the last kind was taken: these needles are a group of their own in the tables, so that the
/// other groups hold the needles of step 1 and no others.
const CHANGED: &str = "a phrase over a cut with one word changed";
const APART: &str = "three words, each from another sample text";

/// Why a needle of step 1d was taken (a group of its own for each). The places are those of the real cut: a pass
/// over a share of the traces of the file, with the cutter and the table of each trace.
/// The last four are made only for an index with stitches (step 1e). Two of them: the stitch must hold 8
/// positions on each side. The third: a match that lies in two pieces of its owner is an answer only for a span
/// that names BOTH pieces, one after the other. The last: a seam is also where the numbers of two pieces follow
/// each other and the two were not made together (a pointer to the newest piece, then a new piece).
pub const STAY_KINDS: [&str; 10] = [
    "1d: three words from inside a pointer piece",
    "1d: over the border of two pointer pieces",
    "1d: from an own piece into a pointer piece",
    "1d: from a pointer piece into an own piece",
    "1d: the end of one own run and the start of the next (pointer pieces are between them)",
    "1d: over a whole own piece, with an own piece on one side and a pointer piece on the other",
    "1e: eight words before a seam and one after",
    "1e: one word before a seam and eight after",
    "1e: over two pieces of an owner, where another span points to the first and goes on with other words",
    "1e: over a seam of two pieces whose numbers follow each other",
];

/// Why a needle of step 1f was taken. Made only for an index with a stitch for the first seam only
/// (`first-seams`) or with `kinds-1f`, after all the others and from a random series of their own, so the needles of step 1e stay
/// the same. The first five: a phrase of that many positions over a seam, with 1 word or more on each side (with
/// a stitch of under 8 positions, the stitch holds a part of the phrase only). The sixth: a seam that is not the
/// first of its two pieces (the span has no stitch for it). The last: a phrase of 9 positions over a seam with
/// its first or its last word changed for another word of the text (with a stitch of under 8 positions that word
/// is outside the stitch).
pub const SEAM_KINDS: [&str; 7] = [
    "1f: 5 positions over a seam",
    "1f: 6 positions over a seam",
    "1f: 7 positions over a seam",
    "1f: 8 positions over a seam",
    "1f: 9 positions over a seam",
    "1f: over a seam that an earlier span of the trace has",
    "1f: 9 positions over a seam, the first or the last word changed",
];

/// The needles of step 1d, after all the others (so those stay the same): phrases at the places that the new
/// search rules are for. Up to 30 of each kind, taken at random from the texts of 1 trace in `rate`.
fn stay_needles(opt: &Opt, out: &mut Vec<Needle>) {
    const KEEP: usize = 60;
    let size = fs::metadata(&opt.file).unwrap().len();
    let rate = (size / (400 << 20)).max(1) * if opt.full { 4 } else { 1 };
    let (mut an, mut cutter, mut table, mut rng) = (tapped(), Cutter::new(opt.target, opt.known_end), TraceTable::default(), Rng(0x1D00_0072));
    cutter.copy_under = opt.own_under;
    let mut rng_f = Rng(0x1F00_0072);
    let (mut toks, mut take): (Vec<Tok>, bool) = (Vec::new(), false);
    let mut found: [(Vec<String>, usize); 17] = Default::default();
    // Step 1e, for the last kind: a piece that its text made together with the next one -> (the phrase over the
    // two, the first two words of the next piece).
    let mut glued: HashMap<u32, (String, String)> = HashMap::new();
    read(&opt.file, opt.full, |row| {
        if row.new_trace {
            take = hash64(&row.span.trace_id) % rate == 0;
            table = TraceTable::default();
            glued.clear();
        }
        if !take {
            return;
        }
        let hour = row.span.started_at.div_euclid(HOUR_MS);
        for text in [&row.span.input, &row.span.output] {
            if text.len() < INLINE_UNDER {
                continue;
            }
            {
                let mut ts = an.token_stream(text);
                while ts.advance() {}
            }
            RAW.with(|r| std::mem::swap(&mut *r.borrow_mut(), &mut toks));
            let cut = cutter.cut(&mut table, hour, text, &toks, None);
            // The words `from .. to` (indexes into `toks`) as a phrase: plain words that follow each other.
            let phrase = |list: &[usize]| -> Option<String> {
                let plain = |k: usize| {
                    let t = toks[k];
                    let w = &text.as_bytes()[t.from as usize..t.to as usize];
                    w.len() <= 40 && w.iter().all(u8::is_ascii_alphanumeric) && (t.from == 0 || text.as_bytes()[t.from as usize - 1] != b'\\')
                };
                list.iter().all(|k| plain(*k)).then(|| list.iter().map(|k| &text[toks[*k].from as usize..toks[*k].to as usize]).collect::<Vec<_>>().join(" "))
            };
            // The words of piece i: `first(i) .. first(i + 1)`. A run of words is used only when its positions
            // follow each other (no word that is too long, no two words at one position).
            let first = |i: usize| toks.partition_point(|t| (t.from as usize) < cut.ranges.get(i).map_or(cut.end, |r| r.start));
            let dense = |a: usize, z: usize| toks[a..z].windows(2).all(|w| w[1].pos == w[0].pos + 1);
            let mut add = |kind: usize, text: Option<String>, rng: &mut Rng| {
                let Some(text) = text else { return };
                let (list, seen) = &mut found[kind];
                *seen += 1;
                if list.len() < KEEP {
                    list.push(text);
                } else if let Some(slot) = list.get_mut(rng.below(*seen)) {
                    *slot = text;
                }
            };
            let n = cut.ords.len();
            for i in 0..n {
                let (a, z) = (first(i), first(i + 1));
                if !cut.own[i] && z - a >= 7 && dense(a, z) {
                    let m = (a + z) / 2;
                    add(0, phrase(&[m - 1, m, m + 1]), &mut rng);
                }
                // Step 1e: the phrase over two pieces that this text makes; and a pointer to the first of two such
                // pieces, with other words after it.
                if opt.stitch > 0 && i + 1 < n && z - a >= 2 && first(i + 2) - z >= 2 && dense(z - 2, z + 2) {
                    let next2 = text[toks[z].from as usize..toks[z + 1].to as usize].to_lowercase();
                    if cut.own[i] && cut.own[i + 1] {
                        if let Some(p) = phrase(&[z - 2, z - 1, z, z + 1]) {
                            glued.insert(cut.ords[i], (p, next2));
                        }
                    } else if !cut.own[i] && cut.ords[i + 1] != cut.ords[i] + 1 {
                        if let Some((p, _)) = glued.get(&cut.ords[i]).filter(|g| g.1 != next2) {
                            add(8, Some(p.clone()), &mut rng);
                        }
                    }
                }
                if i + 1 < n && z - a >= 2 && first(i + 2) - z >= 2 && dense(z - 2, z + 2) {
                    let kind = match (cut.own[i], cut.own[i + 1]) {
                        (false, false) => 1,
                        (true, false) => 2,
                        (false, true) => 3,
                        (true, true) => continue,
                    };
                    add(kind, phrase(&[z - 2, z - 1, z, z + 1]), &mut rng);
                }
                // Step 1e: nine words over a seam, eight of them on one side; and a seam of two pieces whose
                // numbers follow each other.
                if opt.stitch > 0 && i + 1 < n && cut.seam[i] {
                    if cut.ords[i + 1] == cut.ords[i] + 1 && z - a >= 2 && first(i + 2) - z >= 2 && dense(z - 2, z + 2) {
                        add(9, phrase(&[z - 2, z - 1, z, z + 1]), &mut rng);
                    }
                    if z - a >= 8 && first(i + 2) > z && dense(z - 8, z + 1) {
                        add(6, phrase(&(z - 8..z + 1).collect::<Vec<_>>()), &mut rng);
                    }
                    if z > a && first(i + 2) - z >= 8 && dense(z - 1, z + 8) {
                        add(7, phrase(&(z - 1..z + 8).collect::<Vec<_>>()), &mut rng);
                    }
                }
                // Step 1f: `len` positions over a seam, `k` of them before it.
                if opt.kinds_1f && i + 1 < n && cut.seam[i] {
                    let over = |k: usize, len: usize| z - a >= k && first(i + 2) - z >= len - k && dense(z - k, z + len - k);
                    for len in 5..=9usize {
                        let k = 1 + rng_f.below(len - 1);
                        if over(k, len) {
                            add(10 + len - 5, phrase(&(z - k..z + len - k).collect::<Vec<_>>()), &mut rng_f);
                        }
                    }
                    if !cut.seam_first[i] && over(2, 4) {
                        add(15, phrase(&[z - 2, z - 1, z, z + 1]), &mut rng_f);
                    }
                    let k = 1 + rng_f.below(8);
                    if over(k, 9) {
                        let mut list: Vec<usize> = (z - k..z + 9 - k).collect();
                        list[if rng_f.below(2) == 0 { 0 } else { 8 }] = rng_f.below(toks.len());
                        add(16, phrase(&list), &mut rng_f);
                    }
                }
                // Three pieces, the one in the middle short: own, own, pointer; or pointer, own, own.
                let z2 = first(i + 2);
                if i + 2 < n && cut.own[i + 1] && cut.own[i] != cut.own[i + 2] && z - a >= 2 && z2 - z <= 60 && first(i + 3) - z2 >= 2 && dense(z - 2, z2 + 2) {
                    add(5, phrase(&(z - 2..z2 + 2).collect::<Vec<_>>()), &mut rng);
                }
            }
            // The end of an own run, and the start of the next own run of this text.
            let mut last_own: Option<usize> = None;
            for i in (0..n).filter(|i| cut.own[*i]) {
                if let Some(l) = last_own.filter(|l| l + 1 < i) {
                    let (z, a) = (first(l + 1), first(i));
                    if z - first(l) >= 2 && first(i + 1) - a >= 2 && dense(z - 2, z) && dense(a, a + 2) {
                        add(4, phrase(&[z - 2, z - 1, a, a + 1]), &mut rng);
                    }
                }
                last_own = Some(i);
            }
        }
    });
    let mut plain = internals::analyzer();
    for (kind, (list, _)) in found.iter().enumerate() {
        let mut made = 0;
        for text in list {
            if made < 30 && !out.iter().any(|n| n.text == *text && n.kind == "phrase") {
                let why = if kind < 10 { STAY_KINDS[kind] } else { SEAM_KINDS[kind - 10] };
                if let Some(n) = Needle::new(&mut plain, "phrase", why, text).filter(|n| n.one_phrase()) {
                    out.push(n);
                    made += 1;
                }
            }
        }
    }
}

/// The tapped analyzer must give the words of the store's analyzer: it is built here from the same parts.
fn same_as_the_store(texts: &[String]) {
    let (mut a, mut b) = (internals::analyzer(), tapped());
    for t in texts.iter().take(300) {
        assert_eq!(words(&mut a, t), words(&mut b, t), "the analyzer of the bench is not the store's");
    }
}

// ---------- the run ----------

/// What is kept in memory for each span, to check the indexes after they are built.
#[derive(Default)]
pub struct Spans {
    /// hash of (trace id, span id) -> the number of the span in the file
    pub by_id: HashMap<u64, u32>,
    pub span_id: Vec<String>,
    pub started_at: Vec<i64>,
    /// Hash of the two recipes of the span, as they were written.
    pub recipe: Vec<u64>,
    /// Hash of the input and of the output.
    pub text: Vec<(u64, u64)>,
    /// The number of the trace of each span, and of each trace its id and the start of its earliest span.
    pub trace: Vec<u32>,
    pub trace_id: Vec<String>,
    pub trace_start: Vec<i64>,
}

#[derive(Default, Clone)]
pub struct Counts {
    pub spans: u64,
    pub traces: u64,
    pub file_bytes: u64,
    pub file_text_bytes: u64,
    pub text_bytes: u64,
    pub texts: u64,
    pub inline_texts: u64,
    pub inline_bytes: u64,
    pub cut_texts: u64,
    pub cut_bytes: u64,
    pub end_bytes: u64,
    pub recipes_with_end_bytes: u64,
    pub pieces: u64,
    pub piece_bytes: u64,
    pub biggest_piece: usize,
    pub named: u64,
    pub runs: u64,
    pub taken_by_start: u64,
    pub positions: u64,
    pub piece_positions: u64,
    pub c1_bad_texts: u64,
    pub c2_bad_pieces: u64,
    /// R: the texts of 256 bytes or more that stayed inline, their bytes, and their bytes in pieces seen before.
    pub long_inline_texts: u64,
    pub long_inline_bytes: u64,
    pub long_inline_seen_before: u64,
    /// R: the bytes of the pieces that were first seen in an inline text.
    pub piece_bytes_seen_inline: u64,
    /// Step 1d: gaps between two runs of own pieces, texts with a pointer, and words in the words fields.
    pub stay_gaps: u64,
    pub stay_texts_with_a_pointer: u64,
    pub stay_words: u64,
    /// Step 1e: the seams of all texts, the stitches made for them, their bytes of text, and the stitches whose
    /// words alone are not the words of the text at that place.
    pub seams: u64,
    pub stitches: u64,
    pub stitch_bytes: u64,
    pub stitch_bad: u64,
    /// Step 1f: the words of the stitches in slots, and the pieces that are a repeat and stay own text.
    pub stitch_words: u64,
    pub copies: u64,
    pub copy_bytes: u64,
}

pub fn main(args: &[String]) {
    let usage = "pieces <spans.ndjson> <work dir> <out.json> [zstd=3] [block=16384] [target=1024] [name=<data set>] [full-history] [no-known-end] [sizes-only] [run-bits=8] [span-time] [keep] [no-count] [words] [repeat=<share>] [today=<dir>] [stay] [stitch=K] [first-seams] [own-under=N] [no-today] [kinds-1f] [retime=<ms>] [commit-kb=N] [group-kb=N] [commit-anywhere]";
    let [file, work, out] = [0, 1, 2].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: {usage}")).clone());
    let name = Path::new(&file).parent().and_then(|p| p.file_name()).map_or(String::new(), |n| n.to_string_lossy().to_string());
    let mut opt = Opt { file, work: work.into(), out, name, zstd: 3, block: 16_384, full: false, target: 1024, known_end: true, sizes_only: false, run_bits: 8, hour_time: true, retime: None, commit_bytes: COMMIT_BYTES, group_bytes: GROUP_BYTES, commit_anywhere: false, keep: false, no_count: false, words: false, repeat: None, today_from: None, stay: false, stitch: 0, seam_first: false, own_under: 0, no_today: false, kinds_1f: false };
    for a in &args[3..] {
        match a.split_once('=').unwrap_or((a, "")) {
            ("zstd", v) => opt.zstd = v.parse().unwrap(),
            ("block", v) => opt.block = v.parse().unwrap(),
            ("target", v) => opt.target = v.parse().unwrap(),
            ("name", v) => opt.name = v.to_string(),
            ("full-history", _) => opt.full = true,
            ("no-known-end", _) => opt.known_end = false,
            ("sizes-only", _) => opt.sizes_only = true,
            ("run-bits", v) => opt.run_bits = v.parse().unwrap(),
            ("hour-time", _) => opt.hour_time = true,
            ("span-time", _) => opt.hour_time = false,
            ("retime", v) => opt.retime = Some(v.parse().unwrap()),
            ("commit-kb", v) => opt.commit_bytes = v.parse::<u64>().unwrap() << 10,
            ("group-kb", v) => opt.group_bytes = v.parse::<u64>().unwrap() << 10,
            ("commit-anywhere", _) => opt.commit_anywhere = true,
            ("keep", _) => opt.keep = true,
            ("no-count", _) => opt.no_count = true,
            ("words", _) => opt.words = true,
            ("repeat", v) => opt.repeat = Some(v.parse().unwrap()),
            ("today", v) => opt.today_from = Some(v.into()),
            ("stay", _) => (opt.stay, opt.words) = (true, true),
            ("stitch", v) => opt.stitch = v.parse().unwrap(),
            ("first-seams", _) => opt.seam_first = true,
            ("own-under", v) => opt.own_under = v.parse().unwrap(),
            ("no-today", _) => opt.no_today = true,
            ("kinds-1f", _) => opt.kinds_1f = true,
            _ => panic!("unknown option {a}. usage: {usage}"),
        }
    }
    assert!(!(opt.stay && (opt.repeat.is_some() || opt.sizes_only)), "`stay` does not go with `repeat` or `sizes-only`");
    assert!(opt.stitch == 0 || (opt.stay && opt.stitch <= MIN_WORDS), "`stitch=K` needs `stay`, and K is 8 at most (a piece in the middle of a text has 8 positions or more)");
    assert!(!opt.seam_first || opt.stitch > 0, "`first-seams` needs `stitch=K`");
    opt.kinds_1f |= opt.seam_first;
    assert!(!opt.kinds_1f || opt.stitch > 0, "`kinds-1f` needs `stitch=K`");
    assert!(opt.own_under == 0 || opt.stay, "`own-under=N` needs `stay`");
    assert!(!opt.no_today || (opt.stay && opt.no_count && !opt.keep), "`no-today` needs `stay` and `no-count`, and does not go with `keep`");
    run(opt);
}

fn run(opt: Opt) {
    let free = free_bytes(&opt.work);
    let need = fs::metadata(&opt.file).unwrap().len() * if opt.full { 6 } else { 2 };
    assert!(free > need + (20 << 30), "not enough free disk in {}: {} GB free", opt.work.display(), free >> 30);
    let _ = fs::remove_dir_all(&opt.work);
    fs::create_dir_all(&opt.work).unwrap();

    let mut rng = Rng(0x5EED_0072);
    let (needles, texts) = if opt.sizes_only {
        (Vec::new(), Vec::new())
    } else {
        eprintln!("pass 1: a sample of the texts, for the needles");
        let texts = sample(&opt, &mut rng);
        same_as_the_store(&texts);
        let mut list = needles(&opt, &texts, &mut rng);
        if opt.stay {
            eprintln!("pass 1b: the cut of a share of the traces, for the needles of step 1d");
            stay_needles(&opt, &mut list);
        }
        (list, texts)
    };
    drop(texts);
    eprintln!("{} needles", needles.len());

    let (schema, mut f) = index::schema(opt.run_bits, opt.words, opt.stay, opt.stitch);
    f.seam_first = opt.seam_first;
    let docs = SpanDocs::new(&schema).unwrap();
    let mut pieces = index::Build::new(&opt.work.join("pieces"), &schema, opt.zstd, opt.block, opt.stay);
    let mut today = (!opt.sizes_only && opt.today_from.is_none() && !opt.no_today).then(|| index::Build::new(&opt.work.join("today"), &schema, opt.zstd, opt.block, false));
    // Step 1d: the words of the text read now, after the filters: (position, bytes in `arena`).
    let (mut arena, mut arena_toks): (String, Vec<(u32, u32, u32)>) = Default::default();
    let mut cutter = Cutter::new(opt.target, opt.known_end);
    cutter.copy_under = opt.own_under;
    let mut truth = Truth::new(&needles);
    let mut an = tapped();
    let (mut c, mut spans) = (Counts::default(), Spans::default());
    let mut table = TraceTable::default();
    let (mut since_commit, mut since_group, mut trace_num) = (0u64, 0u64, 0u64);
    let mut toks: Vec<Tok> = Vec::new();
    let mut bad: Vec<Value> = Vec::new();

    eprintln!("pass 2: cut, check, index");
    read(&opt.file, opt.full, |row| {
        let Row { seq, new_trace, mut span, line_bytes, file_text_bytes } = row;
        if let Some(ms) = opt.retime {
            let length = span.ended_at - span.started_at;
            span.started_at = seq as i64 * ms;
            span.ended_at = span.started_at + length;
        }
        if new_trace || opt.commit_anywhere {
            if since_group >= opt.group_bytes {
                pieces.commit(true);
                today.iter_mut().for_each(|t| t.commit(true));
                (since_commit, since_group) = (0, 0);
            } else if since_commit >= opt.commit_bytes {
                pieces.commit(false);
                today.iter_mut().for_each(|t| t.commit(false));
                since_commit = 0;
            }
        }
        if new_trace {
            // The numbers of the pieces go on: one counter for the whole index.
            table = TraceTable { next_ord: table.next_ord, ..Default::default() };
            trace_num = c.traces;
            c.traces += 1;
            spans.trace_id.push(span.trace_id.clone());
            spans.trace_start.push(span.started_at);
        }
        spans.trace.push(trace_num as u32);
        let start = &mut spans.trace_start[trace_num as usize];
        *start = (*start).min(span.started_at);
        (c.spans, c.file_bytes, c.file_text_bytes) = (c.spans + 1, c.file_bytes + line_bytes, c.file_text_bytes + file_text_bytes);
        let text_bytes = (span.input.len() + span.output.len()) as u64;
        (since_commit, since_group) = (since_commit + text_bytes, since_group + text_bytes);
        let hour = span.started_at.div_euclid(HOUR_MS);
        // In the pieces index a long text is taken out of the span and becomes a recipe (`F::span`).
        let mut recipes: [(Vec<u64>, String); 2] = Default::default();
        // Only with a planted bug: other words for the words field than the words of the text.
        let mut word_texts: [Option<String>; 2] = Default::default();
        let mut kept: [Option<stay::Kept>; 2] = Default::default();
        for (which, text) in [&span.input, &span.output].into_iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            (c.texts, c.text_bytes) = (c.texts + 1, c.text_bytes + text.len() as u64);
            {
                let keep_words = opt.stay && text.len() >= INLINE_UNDER;
                arena.clear();
                arena_toks.clear();
                let mut ts = an.token_stream(text);
                while ts.advance() {
                    truth.word(ts.token().position as u32, &ts.token().text);
                    if keep_words {
                        arena_toks.push((ts.token().position as u32, arena.len() as u32, (arena.len() + ts.token().text.len()) as u32));
                        arena.push_str(&ts.token().text);
                    }
                }
            }
            RAW.with(|r| std::mem::swap(&mut *r.borrow_mut(), &mut toks));
            c.positions += toks.last().map_or(0, |t| t.pos as u64 + 1);
            if text.len() < INLINE_UNDER {
                (c.inline_texts, c.inline_bytes) = (c.inline_texts + 1, c.inline_bytes + text.len() as u64);
                truth.end_text(&[], SHORT, &[]);
                continue;
            }
            let cut = cutter.cut(&mut table, hour, text, &toks, opt.repeat);
            if cut.inline {
                (c.long_inline_texts, c.long_inline_bytes, c.long_inline_seen_before) = (c.long_inline_texts + 1, c.long_inline_bytes + text.len() as u64, c.long_inline_seen_before + cut.seen_before as u64);
                truth.end_text(&[], LONG, &[]);
                continue;
            }
            truth.end_text(&cut.first_pos, PIECES, if opt.stay { &cut.own } else { &[] });
            c.piece_bytes_seen_inline += cut.new_seen_inline as u64;
            if plant("words-new-pieces-only") {
                word_texts[which] = Some(cut.new.iter().map(|n| &text[n.1.clone()]).collect::<Vec<_>>().join(" "));
            }
            for (ord, range, positions) in &cut.new {
                (c.pieces, c.piece_bytes) = (c.pieces + 1, c.piece_bytes + range.len() as u64);
                let at = if opt.hour_time { hour * HOUR_MS } else { span.started_at };
                if !opt.stay {
                    pieces.add(f.piece(trace_num, at, *ord, *positions, &text[range.clone()]));
                }
            }
            if opt.stay {
                let k = stay::Kept::new(text, &cut, &arena, &arena_toks, &toks, opt.stitch, opt.seam_first, &mut cutter);
                (c.stitch_words, c.copies, c.copy_bytes) = (c.stitch_words + k.slots.len() as u64, c.copies + cut.copies as u64, c.copy_bytes + cut.copy_bytes as u64);
                (c.stay_gaps, c.stay_texts_with_a_pointer, c.stay_words) = (c.stay_gaps + k.gaps as u64, c.stay_texts_with_a_pointer + !k.pointers.is_empty() as u64, c.stay_words + k.words_count as u64);
                (c.seams, c.stitches, c.stitch_bytes, c.stitch_bad) = (c.seams + k.seams as u64, c.stitches + (k.stitches.len() + k.slot_stitches as usize) as u64, c.stitch_bytes + k.stitches.iter().map(|x| x.len() as u64).sum::<u64>(), c.stitch_bad + k.stitch_bad as u64);
                kept[which] = Some(k);
            }
            if cut.c1_bad > 0 {
                c.c1_bad_texts += 1;
                if bad.len() < 20 {
                    bad.push(json!({"trace": span.trace_id, "span": span.span_id, "text": if which == 0 { "input" } else { "output" }, "pieces_that_differ": cut.c1_bad}));
                }
            }
            let runs = runs(&cut.ords, opt.run_bits);
            (c.cut_texts, c.cut_bytes, c.end_bytes) = (c.cut_texts + 1, c.cut_bytes + text.len() as u64, c.end_bytes + (text.len() - cut.end) as u64);
            (c.named, c.runs, c.taken_by_start) = (c.named + cut.ords.len() as u64, c.runs + runs.len() as u64, c.taken_by_start + cut.taken_by_start as u64);
            (c.c2_bad_pieces, c.biggest_piece) = (c.c2_bad_pieces + cut.c2_bad as u64, c.biggest_piece.max(cut.biggest));
            c.recipes_with_end_bytes += (cut.end < text.len()) as u64;
            let mut runs = runs;
            if plant("recipe-order") {
                runs.reverse();
            }
            recipes[which] = (runs, text[cut.end..].to_string());
        }
        truth.end_span(seq);
        assert!(spans.by_id.insert(hash64((&span.trace_id, &span.span_id)), seq).is_none(), "two spans with one id, or a hash that is not unique");
        spans.span_id.push(span.span_id.clone());
        spans.started_at.push(span.started_at);
        let written = |i: usize| -> Vec<u64> { if plant("recipe-order") { recipes[i].0.iter().rev().copied().collect() } else { recipes[i].0.clone() } };
        spans.recipe.push(hash64((&written(0), &written(1))));
        spans.text.push((hash64(&span.input), hash64(&span.output)));
        if opt.stay {
            pieces.add(f.span_stay(&docs, span.clone(), trace_num, &recipes, &kept));
        } else {
            pieces.add(f.span(&docs, span.clone(), trace_num, &recipes, &word_texts));
        }
        if let Some(t) = &mut today {
            t.add(f.span(&docs, span, trace_num, &Default::default(), &Default::default()));
        }
        if c.spans % 50_000 == 0 {
            eprintln!("  {} spans, {:.2} GB of text, {} pieces", c.spans, c.text_bytes as f64 / 1e9, c.pieces);
        }
    });
    c.piece_positions = 0; // filled from the index
    let mut report = if opt.stay { stay::finish(&opt, &schema, &f, pieces, today, &spans, c, bad) } else { index::finish(&opt, &schema, &f, pieces, today, &spans, c, bad) };
    if !opt.sizes_only {
        eprintln!("the traces index, and the needles with the answers of the scan");
        index::write_traces(&opt.work.join("traces"), &spans);
        Side::write(&opt, &needles, &truth, &spans);
    }
    if !opt.sizes_only && !opt.no_count {
        eprintln!("queries: {} needles", needles.len());
        let q = if opt.stay { stay::queries(&opt.work) } else { query::run(&opt.work) };
        let mut stop: Vec<Value> = Vec::new();
        if let Some(more) = q["stop"].as_array() {
            stop.extend(more.iter().cloned());
        }
        let wrong = q["answers"]["needle_runs_with_a_wrong_answer"].as_u64().unwrap();
        if wrong > 0 {
            stop.push(json!(format!("{wrong} needle runs with a wrong answer")));
        }
        if q["benchmark"].as_object().unwrap().values().any(|x| x["ok"] == false) {
            stop.push(json!("a benchmark check (Q1, Q2, Q3, Q12) failed"));
        }
        report["stop"].as_array_mut().unwrap().extend(stop);
        report["queries"] = q;
    }
    if !opt.keep {
        let _ = fs::remove_dir_all(&opt.work);
    }
    let text = serde_json::to_string_pretty(&report).unwrap();
    fs::write(&opt.out, text + "\n").unwrap();
    if opt.stay {
        stay::table(&report);
    } else {
        index::table(&report);
    }
    let _ = io::stdout().flush();
    if report["stop"].as_array().is_some_and(|s| !s.is_empty()) {
        std::process::exit(1);
    }
}

// ---------- what a run leaves for the query runs ----------

/// A needle as a result file shows it. The needles of a real data set are real text (chats, agent runs): they
/// are written as a hash, the same one as bench/magpie/pieces-scrub.mjs made for the files of step 1. The made-up
/// words of the benchmark (`zq...`, planted by bench/real/convert.mjs) stay.
pub fn shown(hide: bool, why: &str, text: &str) -> String {
    if !hide || (why.starts_with('Q') && text.starts_with("zq")) {
        return text.to_string();
    }
    let d = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    format!("sha256:{}", d.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The answer of the scan for one needle.
pub struct Want {
    /// The kind of needle by its answer (the groups of the tables).
    pub group: String,
    /// The numbers of the spans that match, sorted.
    pub spans: Vec<u32>,
    pub span_cross: [u64; 3],
    pub match_cross: [u64; 3],
    /// Its spans by where their matches are: the bits `SHORT`, `LONG`, `PIECES`.
    pub place_spans: [u64; 8],
    /// Step 1d: its matches by where they are (`CASES`), and its spans with no match in their own text.
    pub case_matches: [u64; 6],
    pub only_pointers: u64,
    /// The ids of the 50 newest spans (start, then span id, then trace id).
    pub newest_spans: Vec<String>,
    /// The traces that have a span that matches, and the ids of the 50 newest (start, then id).
    pub traces: u64,
    pub newest_traces: Vec<String>,
}

/// The needles and the answers of the scan, as a run of `pieces` left them in its work folder.
pub struct Side {
    pub data: String,
    pub file: String,
    pub full: bool,
    /// The spans have other times than in the file (`retime`): the lists of truth.json do not hold.
    pub retimed: bool,
    pub run_bits: u32,
    /// The indexes have the words fields (W), and the share of R (None: every long text is kept as pieces).
    pub words: bool,
    pub repeat: Option<f64>,
    /// Step 1d: the index where a span keeps its new pieces.
    pub stay: bool,
    /// Step 1e: the positions on each side of a seam that a stitch holds. 0: the index has no stitches.
    pub stitch: u32,
    /// Step 1f: the index has a stitch for the first seam of two pieces only, in slots (`Opt::seam_first`).
    pub seam_first: bool,
    /// The needles are real text: a result file shows a hash.
    pub hide: bool,
    pub spans: u64,
    pub needles: Vec<Needle>,
    pub want: Vec<Want>,
    /// hash of (trace id, span id) -> the number of the span in the file
    pub by_id: HashMap<u64, u32>,
}

impl Side {
    fn write(opt: &Opt, needles: &[Needle], truth: &Truth, spans: &Spans) {
        let n_spans = spans.span_id.len() as f64;
        let mut answers: Vec<u8> = Vec::new();
        let mut rows = Vec::new();
        for (i, needle) in needles.iter().enumerate() {
            let want = &truth.spans[i];
            let (cross, matches) = (truth.span_cross[i], truth.match_cross[i]);
            let share = want.len() as f64 / n_spans;
            let group = match needle.kind {
                _ if needle.why == CHANGED => "phrase: over a cut, one word changed (new in step 1b)",
                _ if needle.why == APART => "phrase: three words from three texts (new in step 1c)",
                _ if STAY_KINDS.contains(&needle.why.as_str()) || SEAM_KINDS.contains(&needle.why.as_str()) => needle.why.as_str(),
                "word" if want.is_empty() => "word: not in the data",
                "word" if share < 0.001 => "word: rare (under 0.1% of spans)",
                "word" if share < 0.5 => "word: common (0.1% to 50%)",
                "word" => "word: in most spans (50% or more)",
                "words" => "two words",
                "contains" => "letters inside a word",
                _ if want.is_empty() => "phrase: not in the data",
                _ if cross[1] + cross[2] > 0 => "phrase: found only over a border in some span",
                _ if matches[1] + matches[2] > 0 => "phrase: some matches over a border",
                _ => "phrase: every match inside a piece or inline",
            };
            let mut newest: Vec<u32> = want.clone();
            let key = |s: u32| (std::cmp::Reverse(spans.started_at[s as usize]), &spans.span_id[s as usize], &spans.trace_id[spans.trace[s as usize] as usize]);
            newest.sort_by(|a, b| key(*a).cmp(&key(*b)));
            let mut traces: Vec<u32> = want.iter().map(|s| spans.trace[*s as usize]).collect();
            traces.sort_unstable();
            traces.dedup();
            let n_traces = traces.len();
            traces.sort_by(|a, b| (std::cmp::Reverse(spans.trace_start[*a as usize]), &spans.trace_id[*a as usize]).cmp(&(std::cmp::Reverse(spans.trace_start[*b as usize]), &spans.trace_id[*b as usize])));
            rows.push(json!({
                "kind": needle.kind, "why": needle.why, "text": needle.text, "group": group,
                "parts": needle.parts.iter().map(|p| json!({"words": p.words, "len": p.len, "contains": p.contains})).collect::<Vec<_>>(),
                "span_cross": cross, "match_cross": matches, "place_spans": truth.place_spans[i],
                "case_matches": truth.case_matches[i], "only_pointers": truth.only_pointers[i],
                "newest_spans": newest.iter().take(50).map(|s| &spans.span_id[*s as usize]).collect::<Vec<_>>(),
                "traces": n_traces, "newest_traces": traces.iter().take(50).map(|t| &spans.trace_id[*t as usize]).collect::<Vec<_>>(),
            }));
            answers.extend((want.len() as u32).to_le_bytes());
            want.iter().for_each(|s| answers.extend(s.to_le_bytes()));
        }
        // The whole path: `pieces-count` reads truth.json next to the data file, from any folder.
        let file = fs::canonicalize(&opt.file).map_or(opt.file.clone(), |p| p.to_string_lossy().to_string());
        let head = json!({"data": opt.name, "file": file, "full_history": opt.full, "retimed": opt.retime.is_some(), "run_bits": opt.run_bits, "words": opt.words, "repeat": opt.repeat, "stay": opt.stay, "stitch": opt.stitch, "seam_first": opt.seam_first, "spans": spans.span_id.len(), "needles": rows});
        fs::write(opt.work.join("needles.json"), serde_json::to_vec(&head).unwrap()).unwrap();
        fs::write(opt.work.join("answers.bin"), answers).unwrap();
        // The span of each number: the hash of its two ids.
        let mut ids = vec![0u64; spans.span_id.len()];
        spans.by_id.iter().for_each(|(h, seq)| ids[*seq as usize] = *h);
        fs::write(opt.work.join("ids.bin"), ids.iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    }

    pub fn load(work: &Path) -> Side {
        let read = |name: &str| fs::read(work.join(name)).unwrap_or_else(|e| panic!("{}/{name}: {e} (a run of `pieces` with `keep` leaves it)", work.display()));
        let head: Value = serde_json::from_slice(&read("needles.json")).unwrap();
        let answers = read("answers.bin");
        let mut at = 0;
        let u32_at = |at: &mut usize| {
            *at += 4;
            u32::from_le_bytes(answers[*at - 4..*at].try_into().unwrap())
        };
        let strs = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect() };
        let three = |v: &Value| -> [u64; 3] { [0, 1, 2].map(|i| v[i].as_u64().unwrap()) };
        let (mut needles, mut want) = (Vec::new(), Vec::new());
        for row in head["needles"].as_array().unwrap() {
            let kind = ["word", "words", "phrase", "contains"].into_iter().find(|k| row["kind"] == *k).expect("a kind of needle");
            let parts = row["parts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| Part { words: serde_json::from_value(p["words"].clone()).unwrap(), len: p["len"].as_u64().unwrap() as u32, contains: p["contains"].as_bool().unwrap() })
                .collect();
            needles.push(Needle { kind, why: row["why"].as_str().unwrap().to_string(), text: row["text"].as_str().unwrap().to_string(), parts });
            let n = u32_at(&mut at);
            want.push(Want {
                group: row["group"].as_str().unwrap().to_string(),
                spans: (0..n).map(|_| u32_at(&mut at)).collect(),
                span_cross: three(&row["span_cross"]),
                match_cross: three(&row["match_cross"]),
                place_spans: std::array::from_fn(|i| row["place_spans"][i].as_u64().unwrap_or(0)),
                case_matches: std::array::from_fn(|i| row["case_matches"][i].as_u64().unwrap_or(0)),
                only_pointers: row["only_pointers"].as_u64().unwrap_or(0),
                newest_spans: strs(&row["newest_spans"]),
                traces: row["traces"].as_u64().unwrap(),
                newest_traces: strs(&row["newest_traces"]),
            });
        }
        let by_id = read("ids.bin").chunks_exact(8).enumerate().map(|(seq, h)| (u64::from_le_bytes(h.try_into().unwrap()), seq as u32)).collect();
        let data = head["data"].as_str().unwrap().to_string();
        Side { hide: data.starts_with("real-"), data, file: head["file"].as_str().unwrap().to_string(), full: head["full_history"].as_bool().unwrap(), retimed: head["retimed"].as_bool().unwrap(), run_bits: head["run_bits"].as_u64().unwrap() as u32, words: head["words"].as_bool().unwrap_or(false), repeat: head["repeat"].as_f64(), stay: head["stay"].as_bool().unwrap_or(false), stitch: head["stitch"].as_u64().unwrap_or(0) as u32, seam_first: head["seam_first"].as_bool().unwrap_or(false), spans: head["spans"].as_u64().unwrap(), needles, want, by_id }
    }
}

/// `pieces-count <work dir> <out.json>`: the counted queries again, on the indexes that a run with `keep` left.
pub fn count_main(args: &[String]) {
    let [work, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: pieces-count <work dir> <out.json>")).clone());
    let stay = Side::load(Path::new(&work)).stay;
    let q = if stay { stay::queries(Path::new(&work)) } else { query::run(Path::new(&work)) };
    if !stay {
        query::table(&q);
    }
    let wrong = q["answers"]["needle_runs_with_a_wrong_answer"].as_u64().unwrap();
    // A result file of `pieces` keeps its bytes and checks: only the queries are new.
    let mut report = match fs::read(&out).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        Some(old) if old["pieces_index"].is_object() || old["index"].is_object() => old,
        _ => json!({"what": "magpie-bench pieces-count: the counted queries of `magpie-bench pieces`, run again on its indexes. No times."}),
    };
    report["queries_run_again_by"] = json!("magpie-bench pieces-count, on the indexes of the run");
    report["queries"] = q.clone();
    fs::write(&out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
    if wrong > 0 {
        eprintln!("STOP: {wrong} needle runs with a wrong answer");
        std::process::exit(1);
    }
}

/// `pieces-forks <spans.ndjson> <out.ndjson> [every=2]`: a data file for the tests of step 1e. The spans of the
/// file, and more spans of the same trace after some of them:
///   - after every `every`-th span whose input or output has two new pieces next to each other (span id +
///     `-fork`): its input is that text up to the end of the first of the two pieces, then the words of the rest
///     of the text in the opposite order. In the index it points to the first piece and goes on with other words:
///     a phrase over the two pieces is in the first span and not in the fork;
///   - after every `every`-th span whose output is new pieces only, two spans. `-next`: its output is a space and
///     the words of that output in the opposite order (new pieces, with the numbers that follow). `-join`: its
///     input is the two outputs one after the other. In the index its recipe has ONE run of piece numbers over
///     the pieces of two owners;
///   - after the other spans whose output is new pieces only (span id + `-tail`): its text is that output, then
///     the words of that output in the opposite order. In the index it points to the newest piece and goes on
///     with a new piece, which gets the next number: a seam of two pieces whose numbers follow each other. Every
///     word of its pointer pieces is in its own text too.
/// The text of a `-fork` and of a `-tail` is the input of the new span, and for every second one its output.
pub fn forks_main(args: &[String]) {
    let [file, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: pieces-forks <spans.ndjson> <out.ndjson> [every=2]")).clone());
    let every: usize = args.get(2).and_then(|a| a.strip_prefix("every=")).map_or(2, |v| v.parse().unwrap());
    let (mut an, mut cutter, mut table) = (tapped(), Cutter::new(1024, true), TraceTable::default());
    let mut toks: Vec<Tok> = Vec::new();
    let mut w = io::BufWriter::new(File::create(&out).unwrap());
    let (mut trace, mut seen, mut joins, mut made) = (String::new(), 0usize, 0usize, 0u64);
    for line in BufReader::new(File::open(&file).unwrap()).lines().map(Result::unwrap).filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(&line).unwrap();
        writeln!(w, "{line}").unwrap();
        if v["traceId"].as_str().unwrap() != trace {
            trace = v["traceId"].as_str().unwrap().to_string();
            table = TraceTable { next_ord: table.next_ord, ..Default::default() };
        }
        let hour = v["startedAt"].as_i64().unwrap().div_euclid(HOUR_MS);
        let mut fork: Option<String> = None;
        let mut all_new = false;
        for (which, text) in [v["input"].as_str().unwrap_or(""), v["output"].as_str().unwrap_or("")].into_iter().enumerate() {
            if text.len() < INLINE_UNDER {
                continue;
            }
            {
                let mut ts = an.token_stream(text);
                while ts.advance() {}
            }
            RAW.with(|r| std::mem::swap(&mut *r.borrow_mut(), &mut toks));
            let cut = cutter.cut(&mut table, hour, text, &toks, None);
            all_new = which == 1 && cut.own.len() >= 2 && cut.own.iter().all(|o| *o) && cut.end == text.len();
            if let Some(i) = (1..cut.ords.len()).find(|i| cut.own[i - 1] && cut.own[*i]).filter(|_| fork.is_none()) {
                let at = cut.ranges[i - 1].end;
                let mut rest: Vec<&str> = text[at..].split_whitespace().collect();
                rest.reverse();
                fork = Some(format!("{} {}", &text[..at], rest.join(" ")));
            }
        }
        // The text of a new span: its input, and for every second one its output.
        let with_text = |v: &Value, name: &str, text: String, k: u64| -> Value {
            let mut f = v.clone();
            f["spanId"] = json!(format!("{}-{name}", v["spanId"].as_str().unwrap()));
            (f["input"], f["output"]) = if k % 2 == 0 { (json!(text), json!("")) } else { (json!(""), json!(text)) };
            f
        };
        if all_new {
            joins += 1;
            let out = v["output"].as_str().unwrap();
            let mut words: Vec<&str> = out.split_whitespace().collect();
            words.reverse();
            let next = format!(" {}", words.join(" "));
            if joins % every != 0 {
                writeln!(w, "{}", with_text(&v, "tail", format!("{out}{next}"), made)).unwrap();
                made += 1;
            } else {
                let (mut a, mut b) = (v.clone(), v.clone());
                a["spanId"] = json!(format!("{}-next", v["spanId"].as_str().unwrap()));
                (a["input"], a["output"]) = (json!(""), json!(next));
                b["spanId"] = json!(format!("{}-join", v["spanId"].as_str().unwrap()));
                (b["input"], b["output"]) = (json!(format!("{out}{next}")), json!(""));
                writeln!(w, "{a}\n{b}").unwrap();
                made += 2;
            }
        }
        if let Some(text) = fork {
            seen += 1;
            if seen % every == 0 {
                writeln!(w, "{}", with_text(&v, "fork", text, made)).unwrap();
                made += 1;
            }
        }
    }
    w.flush().unwrap();
    eprintln!("{made} more spans");
}

pub fn time_main(args: &[String]) {
    time::main(args);
}

pub fn classes_main(args: &[String]) {
    classes::main(args);
}

pub fn words_main(args: &[String]) {
    time::words_main(args);
}

fn free_bytes(dir: &Path) -> u64 {
    let mut p = dir.to_path_buf();
    while !p.exists() {
        p.pop();
    }
    let c = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    assert!(unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0);
    s.f_bavail as u64 * s.f_frsize as u64
}

/// Counts what is written to it.
pub(crate) struct Count(pub Arc<AtomicU64>);
impl Write for Count {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.fetch_add(b.len() as u64, Ordering::Relaxed);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texts in every kind of script of the tokenizer, with JSON escapes, a word that is too long and a zero width
    /// space, cut into small pieces: the pieces and the end bytes are the text, the words of the pieces are the
    /// words of the text at the same positions (C1), a middle piece has 8 positions (C2), and a piece has its two
    /// marks. The three bugs of the cutter (inside a word, after a backslash, seven positions), planted in the
    /// core's `cut.rs`, must fail it (`results/anu72-step2/plant.py`).
    #[test]
    fn cut_rules() {
        let long = "b".repeat(300);
        let parts: Vec<&str> = vec![
            "The refund policy says: e-mail us, can't wait.",
            "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกันในเกียรติศักดิ์และสิทธิ",
            "모든 인간은 태어날 때부터 자유로우며 그 존엄과 권리에 있어 동등하다",
            "人人生而自由，在尊严和权利上一律平等",
            "すべての人間は、生まれながらにして自由であり",
            "सभी मनुष्यों को गौरव और अधिकारों के मामले में",
            "មនុស្សទាំងអស់\u{200B}កើតមកមានសេរីភាព",
            r#"{"a":"x\nRefund policy\\n \u00e9t\u00e9","path":"C:\\\\new\\tab"}"#,
            r"\n\t\\n\\\nword\u0041b",
            &long,
            "id 0xdeadbeef 42 --- ... !!!",
            "Straße ΟΔΟΣ İstanbul café",
        ];
        let joins = ["", " ", "\\", "\n", ", ", "\u{200B}", "\\n"];
        let mut rng = Rng(7);
        let (mut an, mut whole_an, mut piece_an) = (tapped(), internals::analyzer(), piece_analyzer());
        let (mut cuts, mut found) = (0, 0);
        for round in 0..400 {
            let mut cutter = Cutter::new(if round % 2 == 0 { 64 } else { 256 }, true);
            let mut table = TraceTable::default();
            let mut text = String::new();
            // Three texts of one trace: each starts with the text before it, as an agent sends its history.
            for _ in 0..3 {
                for _ in 0..3 + rng.below(40) {
                    text.push_str(parts[rng.below(parts.len())]);
                    text.push_str(joins[rng.below(joins.len())]);
                }
                if text.len() < INLINE_UNDER {
                    continue;
                }
                let want = words(&mut an, &text);
                let toks = RAW.with(|r| r.borrow().clone());
                assert_eq!(want, words(&mut whole_an, &text));
                let cut = cutter.cut(&mut table, 0, &text, &toks, None);
                assert_eq!((cut.c1_bad, cut.c2_bad), (0, 0), "{text:?}");
                let by_ord: HashMap<u32, &[u8]> = table.known.values().map(|k| (k.ord, &*k.bytes)).collect();
                let mut built: Vec<u8> = Vec::new();
                let mut got: Vec<(u32, String)> = Vec::new();
                let mut base = 0;
                for (i, ord) in cut.ords.iter().enumerate() {
                    let piece = std::str::from_utf8(by_ord[ord]).unwrap();
                    built.extend_from_slice(piece.as_bytes());
                    assert_eq!(cut.first_pos[i], base);
                    // The piece as it is indexed: the start mark at 0, its words from 1, the end mark after them.
                    let marked = words(&mut piece_an, piece);
                    let n = marked.last().unwrap().0 - 1;
                    assert_eq!((&marked[0], marked.last().unwrap()), (&(0, START.to_string()), &(n + 1, END.to_string())));
                    assert!(i + 1 == cut.ords.len() || n >= MIN_WORDS, "a middle piece of {n} positions in {text:?}");
                    got.extend(marked[1..marked.len() - 1].iter().map(|(pos, w)| (base + pos - 1, w.clone())));
                    base += n;
                }
                built.extend_from_slice(&text.as_bytes()[cut.end..]);
                assert_eq!(built, text.as_bytes());
                assert!(words(&mut whole_an, &text[cut.end..]).is_empty(), "the end bytes have a word");
                assert_eq!(got, want, "{text:?}");
                (cuts, found) = (cuts + cut.ords.len(), found + cut.taken_by_start as usize);
            }
        }
        assert!(cuts > 10_000 && found > 100, "{cuts} pieces, {found} found by their start");
    }

    /// R, "inline or pieces": the texts of a trace, each cut with `repeat`. The reference keeps the bytes of every
    /// piece that the trace has seen (in an inline text or in a text kept as pieces) and says from them alone what
    /// the cutter must do. A text kept as pieces makes one document for each piece that has none yet, also when
    /// the piece was seen in an inline text before.
    /// `PIECES_PLANT=repeat-forget-inline|repeat-ignore-known cargo test -p magpie-bench inline_or_pieces` must fail.
    #[test]
    fn inline_or_pieces() {
        let mut rng = Rng(11);
        let mut an = tapped();
        // A paragraph of made-up words: long enough for a piece of 64 or 256 bytes to end inside it.
        let para = |rng: &mut Rng| -> String { (0..20 + rng.below(60)).map(|_| format!("w{} ", rng.below(5000))).collect() };
        let (mut inline, mut cut_texts, mut made_after_inline, mut texts) = (0, 0, 0, 0);
        for round in 0..300 {
            let share = [0.25, 0.5, 0.75][round % 3];
            let mut cutter = Cutter::new(if round % 2 == 0 { 64 } else { 256 }, true);
            let mut table = TraceTable::default();
            // hour -> the bytes of the pieces seen, and of the pieces that have a document
            let (mut seen, mut made): (HashSet<(i64, Vec<u8>)>, HashSet<(i64, Vec<u8>)>) = Default::default();
            let mut history = String::new();
            for call in 0..8 {
                let hour = (call / 5) as i64;
                // The history so far (all of it, or its start), then new text: a small or a large share is a repeat.
                let mut text = String::new();
                if rng.below(4) > 0 {
                    let mut keep = if rng.below(2) == 0 { history.len() } else { rng.below(history.len() + 1) };
                    while !history.is_char_boundary(keep) {
                        keep -= 1;
                    }
                    text.push_str(&history[..keep]);
                }
                for _ in 0..1 + rng.below(4) {
                    text.push_str(&para(&mut rng));
                }
                if rng.below(3) > 0 {
                    history.clone_from(&text);
                }
                words(&mut an, &text);
                let toks = RAW.with(|r| r.borrow().clone());
                let cut = cutter.cut(&mut table, hour, &text, &toks, Some(share));
                let mut here: HashSet<&[u8]> = HashSet::new();
                let before: usize = cut.ranges.iter().filter(|r| seen.contains(&(hour, text.as_bytes()[(*r).clone()].to_vec())) || !here.insert(&text.as_bytes()[(*r).clone()])).map(|r| r.len()).sum();
                assert_eq!(cut.seen_before, before, "the bytes seen before, text {call} of round {round}");
                assert_eq!(cut.inline, (before as f64) < share * text.len() as f64, "inline or pieces, text {call} of round {round}: {before} of {} bytes seen before, share {share}", text.len());
                let pieces: Vec<(i64, Vec<u8>)> = cut.ranges.iter().map(|r| (hour, text.as_bytes()[r.clone()].to_vec())).collect();
                if cut.inline {
                    assert!(cut.ords.is_empty() && cut.new.is_empty());
                    inline += 1;
                } else {
                    // One document for each piece that has none, in the order of the text.
                    let mut want: Vec<&(i64, Vec<u8>)> = Vec::new();
                    for p in &pieces {
                        if !made.contains(p) && !want.contains(&p) {
                            want.push(p);
                        }
                    }
                    made_after_inline += want.iter().filter(|p| seen.contains(**p)).count();
                    assert_eq!(cut.new.iter().map(|n| text.as_bytes()[n.1.clone()].to_vec()).collect::<Vec<_>>(), want.iter().map(|p| p.1.clone()).collect::<Vec<_>>());
                    assert_eq!(cut.ords.len(), cut.ranges.len());
                    made.extend(pieces.iter().cloned());
                    cut_texts += 1;
                }
                seen.extend(pieces);
                texts += 1;
            }
        }
        assert!(inline > 300 && cut_texts > 300 && made_after_inline > 300, "{texts} texts: {inline} inline, {cut_texts} kept as pieces, {made_after_inline} pieces made after an inline text had them");
    }

    /// Step 1f, "which repeat becomes a pointer" (`Cutter::copy_under`). Three texts of one trace: A, then A and new
    /// text after it, then A again. With no limit the second text points to the pieces of the first. With a limit
    /// over its size the repeat stays own text: new numbers that follow each other, no seam, nothing for the words
    /// field. The third text is a repeat and nothing else: it points to the pieces of the FIRST text in both cases.
    #[test]
    fn small_repeats_stay_own() {
        let para = |seed: u32, words: usize| -> String { (0..words).map(|i| format!("p{seed}x{i} ")).collect() };
        let mut an = tapped();
        let mut cut_of = |cutter: &mut Cutter, table: &mut TraceTable, text: &str| {
            words(&mut an, text);
            let toks = RAW.with(|r| r.borrow().clone());
            cutter.cut(table, 0, text, &toks, None)
        };
        let (a, b) = (para(1, 60), para(2, 60));
        for under in [0usize, 1 << 20] {
            let mut cutter = Cutter::new(64, true);
            cutter.copy_under = under;
            let mut table = TraceTable::default();
            let first = cut_of(&mut cutter, &mut table, &a);
            assert!(first.ords.len() >= 3 && first.own.iter().all(|o| *o) && first.copies == 0);
            let second = cut_of(&mut cutter, &mut table, &format!("{a}{b}"));
            let pointers = second.own.iter().filter(|o| !**o).count();
            if under == 0 {
                assert!(pointers >= 2 && second.copies == 0 && second.seam.iter().any(|x| *x), "{pointers} pointers");
            } else {
                assert_eq!((pointers, second.new.len()), (0, second.ords.len()));
                assert!(second.copies >= 2 && second.copy_bytes > 0 && second.seam.iter().all(|x| !*x) && second.seam_first.iter().all(|x| !*x));
                assert!(second.ords.windows(2).all(|w| w[1] == w[0] + 1) && second.ords[0] > *first.ords.last().unwrap());
            }
            let third = cut_of(&mut cutter, &mut table, &a);
            assert!(third.own.iter().all(|o| !*o) && third.copies == 0);
            assert_eq!(third.ords, first.ords);
        }
    }

    #[test]
    fn runs_of_a_recipe() {
        let ords = [0, 1, 2, 7, 8, 3, 3, 4];
        assert_eq!(runs(&ords, 20), [2, 7 << 20 | 1, 3 << 20, 3 << 20 | 1]);
        assert_eq!(runs(&ords, 1), [1, 2 << 1, 7 << 1 | 1, 3 << 1, 3 << 1 | 1]);
        assert_eq!(runs(&ords, 0), ords.map(u64::from));
        for bits in [0, 1, 8, 20] {
            let back: Vec<u32> = runs(&ords, bits).into_iter().flat_map(|v| { let (first, n) = run_of(v, bits); first..first + n }).collect();
            assert_eq!(back, ords);
        }
        assert!(runs(&[], 20).is_empty());
    }
}
