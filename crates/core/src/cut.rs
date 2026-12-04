//! The cut of a long text into pieces (ANU-72, docs/DESIGN-PIECES.md 1.3).
//!
//! The one copy of the cut rules. It came from the bench (`bench/magpie/src/pieces.rs`), which now takes it from
//! here (`internals`). The rules:
//! 1. The bytes after the last word, at most `END_BYTES`, are taken off (`words_end`): they are kept apart.
//! 2. (Not here: a piece that ended an earlier text of the trace starts here. It needs the table of the trace,
//!    which comes with the pointers, build step 3. The bench has it.)
//! 3. Cut by content: a gear hash over the bytes; from a quarter of `target` bytes on, a cut where the top bits of
//!    the hash are zero; forced at 8 times `target`.
//! 4. The cut moves forward to a safe place where the piece has `MIN_POSITIONS` positions or more. Safe: between
//!    two characters, inside no word, not right after a backslash. The words come from the store's own tokenizer
//!    (`WordTokenizer`): there is no second copy of the word rules.
//!
//! What follows, and what the store needs (measured in the bench on 2,169,737 spans, `results/pieces-1d-TABLES.md`
//! section 7; tested here in `tests::the_pieces_have_the_words_of_the_text`):
//! - C1: the words and positions of a text are those of its pieces, one after the other.
//! - C2: a piece that is not the last of its text has `MIN_POSITIONS` positions or more. So no piece but the last
//!   is a value with no word (such a value moves the next value one position on: `tokenizer::field_analyzer`).

use tantivy::tokenizer::{TokenStream, Tokenizer};

use crate::tokenizer::WordTokenizer;

/// A text under this many bytes is not cut.
pub const CUT_FROM: usize = 256;
/// A piece that is not the last of its text has this many positions or more (C2).
pub const MIN_POSITIONS: u32 = 8;
/// The end of a text with no word in it is kept apart, up to this many bytes.
pub const END_BYTES: usize = 256;
/// The size the pieces of the store aim at, in bytes.
pub const TARGET: usize = 1024;
/// The low bits of a run value (`runs`) that hold the count of its pieces, minus 1.
pub const RUN_BITS: u32 = 8;
/// The positions that the stitch of one seam has for itself in `x_in` / `x_out` (schema 11, docs/DESIGN-PIECES.md
/// 2.1): the stitch of slot `s` has the positions `s * SLOT_POSITIONS .. (s + 1) * SLOT_POSITIONS`, and the first
/// word after the seam is at `s * SLOT_POSITIONS + SLOT_POSITIONS / 2`. No writer makes a stitch yet.
pub const SLOT_POSITIONS: u32 = 32;

/// The 256 numbers of the gear hash: the same as the counting program (`bench/pieces-estimate/cut.mjs`).
const GEAR: [u32; 256] = {
    let (mut gear, mut s, mut i) = ([0u32; 256], 0x9e37_79b9u32, 0);
    while i < 256 {
        s = s.wrapping_add(0x6d2b_79f5);
        let mut t = (s ^ (s >> 15)).wrapping_mul(1 | s);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        gear[i] = t ^ (t >> 14);
        i += 1;
    }
    gear
};

/// A word of the store's tokenizer before the filters: its position and its bytes in the text.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tok {
    pub pos: u32,
    pub from: u32,
    pub to: u32,
}

/// The words of a text and the places where a cut changes no word.
pub struct Places<'a> {
    pub text: &'a str,
    pub toks: &'a [Tok],
    /// The positions of the text: the position of its last word, plus 1.
    pub positions: u32,
}

impl<'a> Places<'a> {
    /// `toks`: the words of `text` (`Cutter::words`).
    pub fn new(text: &'a str, toks: &'a [Tok]) -> Places<'a> {
        Places { text, toks, positions: toks.last().map_or(0, |t| t.pos + 1) }
    }
    /// The position of the first word that starts at or after byte `p`.
    pub fn pos_at(&self, p: usize) -> u32 {
        self.toks.get(self.first_from(p)).map_or(self.positions, |t| t.pos)
    }
    /// The first word that starts at or after byte `p`: its place in `toks`.
    pub fn first_from(&self, p: usize) -> usize {
        self.toks.partition_point(|t| (t.from as usize) < p)
    }
    /// `p` is strictly inside a word: the end of that word. The words are in the order of their starts, and their
    /// ends never go back (the pairs of Thai or Korean overlap; an escape variant ends where its word ends).
    pub fn inside(&self, p: usize) -> Option<usize> {
        self.toks.get(self.toks.partition_point(|t| t.to as usize <= p)).filter(|t| (t.from as usize) < p).map(|t| t.to as usize)
    }
    /// A cut at `p` changes no word and no position: between two characters, inside no word, and not right after a
    /// backslash (the tokenizer counts the backslashes before a word, for JSON escapes).
    pub fn safe(&self, p: usize) -> bool {
        p == 0 || p == self.text.len() || (self.text.is_char_boundary(p) && self.inside(p).is_none() && self.text.as_bytes()[p - 1] != b'\\')
    }
}

/// Where the end bytes of a text start (rule 1): after its last word, when at most `END_BYTES` bytes follow it.
/// Else (a longer end, or a text with no word) the text has no end bytes: its length.
pub fn words_end(len: usize, toks: &[Tok]) -> usize {
    match toks.last() {
        Some(t) if len - t.to as usize <= END_BYTES => t.to as usize,
        _ => len,
    }
}

/// The pieces of one text (`Cutter::cut`).
#[derive(Default, Debug, PartialEq)]
pub struct Cut {
    /// For each piece, in the order of the text: the byte where it ends (the next one starts there; the first
    /// starts at 0), and the position after its last one (the first position of the next piece).
    pub pieces: Vec<(usize, u32)>,
    /// Where the end bytes start: the end of the last piece.
    pub end: usize,
}

pub struct Cutter {
    shift: u32,
    min: usize,
    max: usize,
    raw: WordTokenizer,
    toks: Vec<Tok>,
}

impl Cutter {
    /// `target`: the size the pieces aim at, in bytes (the store: `TARGET`). A power of two.
    pub fn new(target: usize) -> Cutter {
        assert!(target.is_power_of_two() && target >= 64, "target must be a power of two");
        Cutter { shift: 32 - target.trailing_zeros(), min: target / 4, max: target * 8, raw: WordTokenizer::default(), toks: Vec::new() }
    }

    /// The words of a text, before the filters (a word too long to index is there: it has a position).
    pub fn words(&mut self, text: &str, out: &mut Vec<Tok>) {
        out.clear();
        let mut ts = self.raw.token_stream(text);
        while ts.advance() {
            let t = ts.token();
            out.push(Tok { pos: t.position as u32, from: t.offset_from as u32, to: t.offset_to as u32 });
        }
    }

    /// Rules 3 and 4. The end of the piece that starts at `s`: where the content says so (a gear hash over 32
    /// bytes whose top bits are zero, or `max` bytes), moved forward to the first safe place where the piece has
    /// `MIN_POSITIONS` positions. `end`: where the end bytes start.
    pub fn piece_end(&self, pl: &Places, s: usize, end: usize) -> usize {
        let b = pl.text.as_bytes();
        let mut h = 0u32;
        let mut p = end;
        for (i, byte) in b[s..end].iter().enumerate() {
            h = (h << 1).wrapping_add(GEAR[*byte as usize]);
            if (i + 1 >= self.min && h >> self.shift == 0) || i + 1 >= self.max {
                p = s + i + 1;
                break;
            }
        }
        let first = pl.pos_at(s);
        while p < end {
            if !pl.text.is_char_boundary(p) {
                p += 1;
            } else if let Some(word_end) = pl.inside(p) {
                p = word_end;
            } else if b[p - 1] == b'\\' {
                p += 1;
            } else if pl.pos_at(p) - first < MIN_POSITIONS {
                // to the end of the next word
                match pl.toks.get(pl.first_from(p)) {
                    Some(t) => p = t.to as usize,
                    None => return end,
                }
            } else {
                return p;
            }
        }
        end
    }

    /// Cuts one text by rules 1, 3 and 4: by its content alone. The pieces, one after the other, and then the
    /// bytes from `Cut::end` on, are the text.
    pub fn cut(&mut self, text: &str) -> Cut {
        let mut toks = std::mem::take(&mut self.toks);
        self.words(text, &mut toks);
        let pl = Places::new(text, &toks);
        let end = words_end(text.len(), &toks);
        let (mut pieces, mut s) = (Vec::new(), 0);
        while s < end {
            s = self.piece_end(&pl, s, end);
            pieces.push((s, if s == end { pl.positions } else { pl.pos_at(s) }));
        }
        self.toks = toks;
        Cut { pieces, end }
    }
}

/// Piece numbers as a column holds them (`p_in`, `r_in`, ...): one value for each run of numbers that follow each
/// other, `first number << RUN_BITS | (count - 1)`. A run holds at most `1 << RUN_BITS` pieces.
pub fn runs(numbers: std::ops::Range<u64>) -> impl Iterator<Item = u64> {
    let per = 1u64 << RUN_BITS;
    (numbers.start..numbers.end).step_by(per as usize).map(move |first| first << RUN_BITS | ((numbers.end - first).min(per) - 1))
}

/// The numbers of a run value.
pub fn run_of(v: u64) -> std::ops::Range<u64> {
    let first = v >> RUN_BITS;
    first..first + (v & ((1 << RUN_BITS) - 1)) + 1
}

/// What a piece is known by (docs/DESIGN-PIECES.md 3.3): a hash of 128 bits and the length. Identity by chance,
/// not by proof: two unequal pieces of one length have one hash with a chance of 2^-128, if the two halves act as
/// random numbers. Two pieces of unequal length are never one piece, whatever the hash says.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PieceId {
    pub hash: u128,
    pub len: u32,
}

/// Makes the identity of a piece and of a cut text. Two SipHash values of the standard library, each with keys
/// of its own. The keys are made here (a store makes one hasher at `open`) and are in memory only: a hash is never
/// written to a file, and the hashes of two opens do not compare. So: never store this hash or send it to another
/// process. The same bytes have another hash in every process, and in every hasher of one process (design 3.3,
/// D92: the table of a trace is in memory only).
///
/// Nothing in the write path calls this yet: the table of a trace comes with the pointers (build step 3, gate 3).
pub struct PieceHasher {
    keys: [std::collections::hash_map::RandomState; 2],
    /// `testing::PIECE_HASH` of the thread that made the hasher.
    hook: Option<fn(&[u8]) -> Option<u128>>,
}

impl Default for PieceHasher {
    fn default() -> PieceHasher {
        PieceHasher { keys: Default::default(), hook: crate::store::testing::PIECE_HASH.get() }
    }
}

impl PieceHasher {
    /// The 128 bits of two hashes that take the same input.
    fn wide(&self, input: impl Fn(&mut std::collections::hash_map::DefaultHasher)) -> u128 {
        use std::hash::{BuildHasher, Hasher};
        let half = |key: &std::collections::hash_map::RandomState| {
            let mut h = key.build_hasher();
            input(&mut h);
            h.finish() as u128
        };
        half(&self.keys[0]) << 64 | half(&self.keys[1])
    }

    /// A piece of a span that starts in `hour` (`started_at.div_euclid(3,600,000)`). The hour is in the hash: a
    /// span points only to a piece of its own hour (1.4), so the same bytes in two hours are two pieces.
    pub fn piece(&self, hour: i64, bytes: &[u8]) -> PieceId {
        use std::hash::Hasher;
        let hash = self.hook.and_then(|hook| hook(bytes)).unwrap_or_else(|| {
            self.wide(|h| {
                h.write_i64(hour);
                h.write_u64(bytes.len() as u64);
                h.write(bytes);
            })
        });
        PieceId { hash, len: bytes.len() as u32 }
    }

    /// A cut text: its pieces in order, then its end bytes (3.6: a text that did not change keeps its part of
    /// the document). The hour is in each piece.
    pub fn text(&self, pieces: &[PieceId], end: &[u8]) -> u128 {
        self.text_of(pieces.len(), pieces.iter().copied(), end)
    }

    /// `text` with the pieces as an iterator of `n` identities (gate 3d: the identities of a recipe, walked from its
    /// runs, never kept as a list). The iterator is walked once for each of the two hashes. The same value as `text`.
    pub fn text_of(&self, n: usize, pieces: impl Iterator<Item = PieceId> + Clone, end: &[u8]) -> u128 {
        use std::hash::Hasher;
        self.wide(|h| {
            h.write_u64(n as u64);
            for p in pieces.clone() {
                h.write_u128(p.hash);
                h.write_u32(p.len);
            }
            h.write(end);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::analyzer;

    /// The identity of a piece: the same bytes in the same hour are one piece; other bytes, another hour or
    /// another length are another piece. With the test hook two unequal pieces get one hash: they are one piece
    /// when their lengths are equal (identity by chance: this is what a collision does, written down), and two
    /// when the lengths differ. The keys are per hasher. A text: its pieces in order and its end bytes.
    #[test]
    fn the_identity_of_a_piece() {
        let h = PieceHasher::default();
        let (a, b) = (h.piece(7, b"the refund policy"), h.piece(7, b"the refund policy"));
        assert_eq!(a, b);
        assert_eq!(a.len, 17);
        assert_ne!(a, h.piece(7, b"the refund polocy"), "other bytes of the same length");
        assert_ne!(a.hash, h.piece(8, b"the refund policy").hash, "the same bytes in another hour");
        assert_ne!(a.hash, h.piece(-1, b"the refund policy").hash, "an hour before 1970");
        assert_ne!(a.hash >> 64, a.hash & u64::MAX as u128, "the two halves have keys of their own");
        assert_ne!(a.hash, PieceHasher::default().piece(7, b"the refund policy").hash, "another hasher has other keys");
        // many pieces: no two with one hash
        let many: std::collections::HashSet<u128> = (0..20_000u32).map(|i| h.piece((i % 3) as i64, format!("piece {}", i / 3).as_bytes()).hash).collect();
        assert_eq!(many.len(), 20_000);
        // a text
        let (x, y, z) = (h.piece(7, b"one "), h.piece(7, b"two "), h.piece(7, b"three"));
        let t = h.text(&[x, y, z], b" .\n");
        assert_eq!(t, h.text(&[x, y, z], b" .\n"));
        for (other, what) in [(h.text(&[y, x, z], b" .\n"), "another order"), (h.text(&[x, y], b" .\n"), "a piece less"), (h.text(&[x, y, z], b" ."), "other end bytes"), (h.text(&[x, y, z], b""), "no end bytes")] {
            assert_ne!(t, other, "{what}");
        }
        let later = [h.piece(8, b"one "), h.piece(8, b"two "), h.piece(8, b"three")];
        assert_ne!(t, h.text(&later, b" .\n"), "the same text in another hour");
        // the hook: every piece that starts with "same" has the hash 5
        crate::store::testing::PIECE_HASH.set(Some(|bytes| bytes.starts_with(b"same").then_some(5)));
        let hooked = PieceHasher::default();
        crate::store::testing::PIECE_HASH.set(None);
        let (p, q, longer) = (hooked.piece(7, b"same one"), hooked.piece(7, b"same two"), hooked.piece(7, b"same three"));
        assert_eq!((p.hash, q.hash, longer.hash), (5, 5, 5));
        assert_eq!(p, q, "two unequal pieces of one length and one hash are one piece: identity by chance");
        assert_ne!(p, longer, "unequal lengths are two pieces, whatever the hash");
        assert_ne!(hooked.piece(7, b"other"), hooked.piece(7, b"wards"), "the hook leaves the other pieces alone");
        assert_ne!(hooked.text(&[p], b""), hooked.text(&[longer], b""), "the length is in the hash of a text");
        assert!(PieceHasher::default().hook.is_none(), "the hook is off again");
        // Gate 3d: the hash of a text from an iterator of identities is the hash from a slice.
        let h = PieceHasher::default();
        let ids = [h.piece(1, b"one"), h.piece(1, b"two"), h.piece(1, b"one")];
        assert_eq!(h.text_of(3, ids.iter().copied(), b" end"), h.text(&ids, b" end"));
        assert_ne!(h.text_of(2, ids[..2].iter().copied(), b" end"), h.text(&ids, b" end"));
    }

    /// (position, word) of a text, as the plain analyzer gives them.
    fn words(text: &str) -> Vec<(usize, String)> {
        let mut a = analyzer();
        let mut ts = a.token_stream(text);
        let mut out = vec![];
        while ts.advance() {
            out.push((ts.token().position, ts.token().text.clone()));
        }
        out
    }

    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n.max(1) as u64) as usize
        }
    }

    /// Texts in every kind of script of the tokenizer, with JSON escapes, words too long to index and zero width
    /// spaces. `n`: how many parts.
    pub(crate) fn mixed_text(rng: &mut Rng, n: usize) -> String {
        let long = "b".repeat(300);
        let parts: [&str; 13] = [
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
            "cafe\u{301} nai\u{308}ve ที่นี่",
        ];
        let joins = ["", " ", "\\", "\n", ", ", "\u{200B}", "\\n", "-- ... !!! "];
        let mut text = String::new();
        for _ in 0..n {
            text.push_str(parts[rng.below(parts.len())]);
            text.push_str(joins[rng.below(joins.len())]);
        }
        text
    }

    /// C1 and C2 on mixed texts, for small pieces and for the store's size: the pieces and the end bytes are the
    /// text; the words of the pieces, each piece tokenized alone, are the words of the text at the same positions;
    /// a piece that is not the last has 8 positions or more and a quarter of the target size or more; every piece
    /// has the end position that the cut says; the end bytes hold no word and are at most 256.
    #[test]
    fn the_pieces_have_the_words_of_the_text() {
        let mut rng = Rng(7);
        let (mut texts, mut pieces, mut with_end, mut biggest) = (0, 0, 0, 0);
        for round in 0..600 {
            let target = [64, 256, TARGET][round % 3];
            let mut cutter = Cutter::new(target);
            let n = 3 + rng.below(if round % 3 == 2 { 400 } else { 60 });
            let mut text = mixed_text(&mut rng, n);
            if round % 5 == 0 {
                text.push_str(&" \n\t.,;-".repeat(1 + rng.below(60))); // an end with no word, up to 420 bytes
            }
            if text.len() < CUT_FROM {
                continue;
            }
            let want = words(&text);
            let cut = cutter.cut(&text);
            assert_eq!(cut.pieces.last().map(|p| p.0), Some(cut.end), "the last piece ends where the end bytes start");
            let (mut start, mut base, mut got) = (0, 0u32, Vec::new());
            for (i, &(end, end_pos)) in cut.pieces.iter().enumerate() {
                assert!(end > start, "an empty piece in {text:?}");
                let piece = &text[start..end]; // panics when a cut is inside a character
                let alone = words(piece);
                got.extend(alone.iter().map(|(pos, w)| (base as usize + pos, w.clone())));
                // the positions of the piece: its words as the tokenizer counts them, the long ones too
                let mut raw = Vec::new();
                cutter.words(piece, &mut raw);
                let n = raw.last().map_or(0, |t| t.pos + 1);
                assert_eq!(base + n, end_pos, "the end position of piece {i} of {text:?}");
                assert!(i + 1 == cut.pieces.len() || n >= MIN_POSITIONS, "a middle piece of {n} positions in {text:?}");
                assert!(i + 1 == cut.pieces.len() || piece.len() >= target / 4, "a middle piece of {} bytes, target {target}", piece.len());
                (start, base, biggest) = (end, end_pos, biggest.max(piece.len()));
            }
            assert_eq!(got, want, "{text:?}");
            let tail = &text[cut.end..];
            assert!(words(tail).is_empty() && (tail.len() <= END_BYTES || cut.end == text.len()), "the end bytes of {text:?}");
            let mut raw = Vec::new();
            cutter.words(tail, &mut raw);
            assert!(raw.is_empty(), "the end bytes have a word (too long to index)");
            (texts, pieces, with_end) = (texts + 1, pieces + cut.pieces.len(), with_end + (cut.end < text.len()) as usize);
        }
        assert!(texts > 500 && pieces > 5_000 && with_end > 100 && biggest > TARGET, "{texts} texts, {pieces} pieces, {with_end} with end bytes, the biggest piece {biggest} bytes");
    }

    /// The edges of rule 1 and of a text with no word.
    #[test]
    fn end_bytes_and_texts_with_no_word() {
        let mut c = Cutter::new(TARGET);
        // no word at all: one piece, the whole text, no end bytes
        let signs = "-- ".repeat(200);
        assert_eq!(c.cut(&signs), Cut { pieces: vec![(600, 0)], end: 600 });
        // an end of 256 bytes with no word is taken off; one of 257 bytes stays in the last piece
        let words: String = (0..40).map(|i| format!("w{i} ")).collect::<String>().trim_end().to_string();
        for (tail, off) in [(256, true), (257, false)] {
            let text = format!("{words}{}", ".".repeat(tail));
            let cut = c.cut(&text);
            assert_eq!(cut.end, if off { words.len() } else { text.len() }, "an end of {tail} bytes");
            assert_eq!(cut.pieces.last(), Some(&(cut.end, 40)));
        }
        // a short text can be cut too (the store does not ask: `CUT_FROM`): one piece
        assert_eq!(c.cut("one two"), Cut { pieces: vec![(7, 2)], end: 7 });
        assert_eq!(c.cut(""), Cut { pieces: vec![], end: 0 });
    }

    /// The cut depends on the content only: the same bytes later in a text are cut at the same places once a cut
    /// falls on the same byte (this is what makes a repeat a repeat, build step 3).
    #[test]
    fn the_cut_follows_the_content() {
        let mut rng = Rng(3);
        let block: String = (0..4000).map(|_| format!("w{} ", rng.below(5000))).collect();
        let mut c = Cutter::new(TARGET);
        let a = c.cut(&block);
        let before = "some other start of the text, with a few words in it. ";
        let b = c.cut(&format!("{before}{block}"));
        let ends = |cut: &Cut, shift: usize| cut.pieces.iter().map(|p| p.0).filter(|e| *e >= shift).map(|e| e - shift).collect::<std::collections::BTreeSet<_>>();
        let (in_a, in_b) = (ends(&a, 0), ends(&b, before.len()));
        let same = in_a.intersection(&in_b).count();
        assert!(a.pieces.len() > 15 && same + 2 >= a.pieces.len(), "{} pieces, {same} of them end at the same byte after a new start", a.pieces.len());
    }

    /// A text with no place where the content asks for a cut (the same 3 bytes again and again: the hash of the
    /// last 32 bytes has 3 values) is cut at 8 times the target, at the next safe place.
    #[test]
    fn the_cut_is_forced_at_eight_times_the_target() {
        let text = "ab ".repeat(20_000);
        let cut = Cutter::new(64).cut(&text);
        let sizes: Vec<usize> = cut.pieces.iter().scan(0, |start, p| Some(p.0 - std::mem::replace(start, p.0))).collect();
        assert!(sizes.len() >= 100 && sizes.iter().all(|n| *n <= 8 * 64 + 2), "{} pieces, the biggest {:?} bytes", sizes.len(), sizes.iter().max());
    }

    #[test]
    fn runs_of_numbers() {
        let all = |r: std::ops::Range<u64>| runs(r).collect::<Vec<_>>();
        assert_eq!(all(5..5), [0u64; 0]);
        assert_eq!(all(5..6), [5 << 8]);
        assert_eq!(all(5..8), [5 << 8 | 2]);
        assert_eq!(all(0..256), [255]);
        assert_eq!(all(0..257), [255, 256 << 8]);
        assert_eq!(all(3..600), [3 << 8 | 255, 259 << 8 | 255, 515 << 8 | 84]);
        for r in [0..1, 7..300, 1000..1001, (1 << 40)..(1 << 40) + 513] {
            assert_eq!(runs(r.clone()).flat_map(run_of).collect::<Vec<_>>(), r.collect::<Vec<_>>());
        }
    }
}
