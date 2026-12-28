//! The cut of a long text into pieces (ANU-72, docs/DESIGN-PIECES.md 1.3).
//!
//! The one copy of the cut rules. It came from the bench (`bench/magpie/src/pieces.rs`), which now takes it from
//! here (`internals`). The rules:
//! 1. The bytes after the last word, at most `END_BYTES`, are taken off (`words_end`): they are kept apart.
//! 2. Where an earlier text ended that has the same pieces until there, a piece ends (`Cutter::cut_after`). Which places
//!    these are, the memory of the store says (`seen.rs`).
//! 3. Cut by content: a gear hash over the bytes; from a quarter of `target` bytes on, a cut where the top bits of
//!    the hash are zero; forced at 8 times `target`.
//! 4. The cut moves forward to a safe place where the piece has `MIN_POSITIONS` positions or more. Safe: between
//!    two characters, inside no word, not right after a backslash. Where the words are, the store's own tokenizer says
//!    (`tokenizer::Words`): there is no second copy of the word rules.
//!
//! What follows, and what the store needs (measured in the bench on 2,169,737 spans, `results/pieces-1d-TABLES.md`
//! section 7; tested here in `tests::the_pieces_have_the_words_of_the_text`):
//! - C1: the words and positions of a text are those of its pieces, one after the other.
//! - C2: a piece that is not the last of its text has `MIN_POSITIONS` positions or more. So no piece but the last
//!   is a value with no word (such a value moves the next value one position on: `tokenizer::field_analyzer`).

use crate::tokenizer::{inside_word, last_word_end, word_at, WordMap, Words};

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

/// Where the end bytes of a text start (rule 1): after its last word, when at most `END_BYTES` bytes follow it.
/// Else (a longer end, or a text with no word) the text has no end bytes: its length.
pub fn words_end(len: usize, toks: &[Tok]) -> usize {
    toks.last().map(|t| t.to as usize).filter(|to| len - to <= END_BYTES).unwrap_or(len)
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
    /// Of the text whose positions are counted (`count`).
    map: WordMap,
}

/// A text that is cut already, for `Cutter::cut_after`.
#[derive(Clone, Copy)]
pub struct Earlier<'a> {
    pub text: &'a str,
    pub pieces: &'a [(usize, u32)],
    pub end: usize,
}

/// The bytes that two texts have at their start: the same.
pub fn common_start(a: &[u8], b: &[u8]) -> usize {
    const BLOCK: usize = 1024;
    let len = a.len().min(b.len());
    let (a, b) = (&a[..len], &b[..len]);
    let mut at = 0;
    while at + BLOCK <= len && a[at..at + BLOCK] == b[at..at + BLOCK] {
        at += BLOCK;
    }
    while at + 8 <= len && a[at..at + 8] == b[at..at + 8] {
        at += 8;
    }
    at + a[at..].iter().zip(&b[at..]).take_while(|(x, y)| x == y).count()
}

impl Earlier<'_> {
    /// How many of its pieces, from the first on, are pieces of every longer text that starts with the same `common`
    /// bytes. An ASCII byte that is neither a letter nor a digit ends every word before it, whatever comes after it, so
    /// up to the last such byte of the common start the words of the two texts are the same: and the end of a piece
    /// comes from the bytes and the words up to it. (Not the last piece: it ends because its text ends.)
    pub(crate) fn same_pieces(&self, common: usize) -> usize {
        let b = self.text.as_bytes();
        let Some(sure) = b[..common].iter().rposition(|x| x.is_ascii() && !x.is_ascii_alphanumeric()) else { return 0 };
        self.pieces.partition_point(|&(to, _)| to <= sure && to < self.end)
    }
}

impl Cutter {
    /// `target`: the size the pieces aim at, in bytes (the store: `TARGET`). A power of two.
    pub fn new(target: usize) -> Cutter {
        assert!(target.is_power_of_two() && target >= 64, "target must be a power of two");
        Cutter { shift: 32 - target.trailing_zeros(), min: target / 4, max: target * 8, map: WordMap::default() }
    }

    /// The words of a text, before the filters (a word too long to index is there: it has a position).
    pub fn words(&mut self, text: &str, out: &mut Vec<Tok>) {
        out.clear();
        out.extend(Words::new(text).map(|w| Tok { pos: w.position as u32, from: w.from as u32, to: w.to as u32 }));
    }

    /// Rules 3 and 4. The end of the piece of `text` that starts at `s`: where the content says so (a gear hash over 32 bytes
    /// whose top bits are zero, or `max` bytes), moved forward to the first safe place where the piece has `MIN_POSITIONS`
    /// positions. `end`: where the end bytes start. (For the bench too, which has a rule 2 of its own.)
    pub fn piece_end(&self, text: &str, s: usize, end: usize) -> usize {
        let b = text.as_bytes();
        // The hash after a byte comes from that byte and the 31 before it (each moves one bit up and out), so it starts
        // 32 bytes before the first place where it is asked.
        let piece = &b[s..end.min(s + self.max)];
        let (from, first) = (self.min.saturating_sub(32).min(piece.len()), (self.min - 1).min(piece.len()));
        let mut h = piece[from..first].iter().fold(0u32, |h, x| (h << 1).wrapping_add(GEAR[*x as usize]));
        let at = piece[first..].iter().position(|x| {
            h = (h << 1).wrapping_add(GEAR[*x as usize]);
            h >> self.shift == 0
        });
        let mut p = match at {
            Some(i) => s + first + i + 1,
            None => s + piece.len(), // the end, or forced
        };
        while p < end {
            if !text.is_char_boundary(p) {
                p += 1;
            } else if let Some(word_end) = inside_word(text, s, p) {
                p = word_end;
            } else if b[p - 1] == b'\\' {
                p += 1; // the tokenizer counts the backslashes before a word, for JSON escapes
            } else {
                return match word_at(text, s, MIN_POSITIONS as usize - 1) {
                    Some((from, _)) if from < p => p,
                    // The piece ends with the last of its `MIN_POSITIONS` words.
                    Some((from, to)) => inside_word(text, from, to).unwrap_or(to),
                    None => end,
                };
            }
        }
        end
    }

    /// Cuts one text by rules 1, 3 and 4: by its content alone. The pieces, one after the other, and then the
    /// bytes from `Cut::end` on, are the text.
    pub fn cut(&mut self, text: &str) -> Cut {
        self.cut_after(text, None, |_, _| None).0
    }

    /// `cut` of a text that can start as a text that is cut already (the next step of a chat), and that can have all of
    /// an earlier text at its start (rule 2). `earlier`: its pieces that come again are taken over; the bytes are
    /// compared, and the rest is made from there on only. `known`: asked before each new piece, with the
    /// pieces so far and how many of them are taken over: a place where an earlier text with these pieces ended (the
    /// bytes until there are the same). The piece ends there when that is a safe place. Gives the number of the first
    /// piece that ended so (`usize::MAX`: none).
    pub fn cut_after(&mut self, text: &str, earlier: Option<(Earlier, usize)>, mut known: impl FnMut(&[(usize, u32)], usize) -> Option<usize>) -> (Cut, usize) {
        let mut taken = 0;
        let (mut cut, first) = self.ends_after(text, earlier, |pieces, kept| {
            taken = kept;
            known(pieces, kept)
        });
        self.count(text, &mut cut.pieces, taken);
        (cut, first)
    }

    /// The positions of the pieces of a cut text, from piece `known` on; those before it have theirs. This reads all the words
    /// of these pieces: the store asks only for a text that it writes as pieces (one of ten in `real-wildchat`, D757).
    pub(crate) fn count(&mut self, text: &str, pieces: &mut [(usize, u32)], known: usize) {
        let (Some(&(end, _)), (from, mut positions)) = (pieces.last(), known.checked_sub(1).map_or((0, 0), |i| pieces[i])) else { return };
        self.map.read(&text[from..end]);
        let mut at = 0;
        for (to, count) in &mut pieces[known..] {
            positions += self.map.count(at, *to - from);
            (at, *count) = (*to - from, positions);
        }
    }

    /// `cut_after` with no positions (0) in the pieces that are not taken over.
    pub(crate) fn ends_after(&self, text: &str, earlier: Option<(Earlier, usize)>, mut known: impl FnMut(&[(usize, u32)], usize) -> Option<usize>) -> (Cut, usize) {
        let mut pieces: Vec<(usize, u32)> = Vec::new();
        if let Some((e, common)) = earlier {
            pieces.extend_from_slice(&e.pieces[..e.same_pieces(common)]);
            if pieces.last().is_some_and(|&(from, _)| Words::new(&text[from..]).next().is_none()) {
                // No word after them: the end of the text decides where its last piece ends (`words_end`).
                pieces.clear();
            }
        }
        let (kept, from) = (pieces.len(), pieces.last().map_or(0, |p| p.0));
        // The part that is left, from the start of a piece on: there no word goes on.
        let rest = &text[from..];
        let end = last_word_end(rest, END_BYTES).unwrap_or(rest.len());
        let (mut s, mut first) = (0, usize::MAX);
        while s < end {
            let to = match known(&pieces, kept).map(|to| to - from).filter(|to| *to < end && safe(rest, s, *to)) {
                Some(to) => {
                    first = first.min(pieces.len());
                    to
                }
                None => self.piece_end(rest, s, end),
            };
            s = to;
            pieces.push((from + s, 0));
        }
        let end = from + end;
        (Cut { pieces, end }, first)
    }
}

/// A piece of `text` that starts at `s` can end at `p` (rule 4).
fn safe(text: &str, s: usize, p: usize) -> bool {
    text.is_char_boundary(p) && text.as_bytes()[p - 1] != b'\\' && inside_word(text, s, p).is_none() && word_at(text, s, MIN_POSITIONS as usize - 1).is_some_and(|w| w.0 < p)
}

/// Finds, for a text of a batch, an earlier text of the batch that starts with the same bytes: the step before it of its
/// chat. Its answers are places (item, text); whoever asks compares the bytes, so a wrong one costs a little time and
/// no more.
#[derive(Default)]
pub(crate) struct Starts {
    keys: std::collections::hash_map::RandomState,
    /// By the trace and the first `CUT_FROM` bytes: the last texts with them, the newest first. With many traces in a
    /// batch, the entry of a text has its trace and the same start in it; a text with no such entry gets the last text
    /// of any trace that starts so (the instructions of an agent).
    last: std::collections::HashMap<u64, [(u32, u8); STARTS], crate::piece_memory::Numbers>,
}

/// The chats of one trace with one start that are told apart (agents that run side by side with the same instructions).
const STARTS: usize = 4;
const NO_TEXT: (u32, u8) = (u32::MAX, 0);
/// A text that has all of an earlier one but for this many bytes holds it: `[m1, m2]` and then `[m1, m2, m3]`.
pub(crate) const CLOSING: usize = 32;

impl Starts {
    /// The keys of a text (`CUT_FROM` bytes or more): in its trace, and in any.
    pub fn keys(&self, trace: &str, text: &str) -> [u64; 2] {
        use std::hash::BuildHasher;
        let any = self.keys.hash_one(&text.as_bytes()[..CUT_FROM]);
        [self.keys.hash_one((trace, any)), any]
    }

    /// The best earlier text for the text with these keys, and how many bytes are the same. `get`: a text by its place.
    pub fn find<'a>(&self, keys: [u64; 2], text: &str, get: impl Fn((u32, u8)) -> &'a str) -> Option<((u32, u8), usize)> {
        let mut best = None;
        for key in keys {
            for &at in self.last.get(&key).into_iter().flatten().take_while(|at| **at != NO_TEXT) {
                let earlier = get(at);
                let common = common_start(earlier.as_bytes(), text.as_bytes());
                if best.is_none_or(|(_, most)| common > most) {
                    best = Some((at, common));
                }
                if common + CLOSING >= earlier.len() {
                    return best; // the whole of it: the step before this one
                }
            }
            if best.is_some() {
                break;
            }
        }
        best
    }

    /// The text with these keys is cut and is at this place. `after`: the place that `find` gave for it, when the text
    /// holds (nearly) all of that one: it takes its place, so the steps of one chat are one entry.
    pub fn put(&mut self, [own, any]: [u64; 2], at: (u32, u8), after: Option<(u32, u8)>) {
        let list = self.last.entry(own).or_insert([NO_TEXT; STARTS]);
        let i = list.iter().position(|x| Some(*x) == after || *x == NO_TEXT).unwrap_or(STARTS - 1);
        list[..=i].rotate_right(1);
        list[0] = at;
        self.last.entry(any).or_insert([NO_TEXT; STARTS])[0] = at;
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
pub(crate) mod tests {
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
    pub(crate) fn words(text: &str) -> Vec<(usize, String)> {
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

    /// The words of a text and the places where a cut changes no word, from the list of its words: the first form.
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
    }

    /// The end of a piece as it was written first: the hash over every byte of the piece, one after the other. The cut
    /// must stay as it is: a trace that an older build wrote shares its pieces with the texts of this build.
    fn piece_end_reference(c: &Cutter, pl: &Places, s: usize, end: usize) -> usize {
        let b = pl.text.as_bytes();
        let (mut h, mut p) = (0u32, end);
        for (i, byte) in b[s..end].iter().enumerate() {
            h = (h << 1).wrapping_add(GEAR[*byte as usize]);
            if (i + 1 >= c.min && h >> c.shift == 0) || i + 1 >= c.max {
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

    /// Rule 2 with a place that somebody names anywhere, in a word, in a character, after a backslash, too near: the piece
    /// ends there only when the words and the positions stay those of the text, and when the place is safe it does.
    #[test]
    fn a_piece_ends_at_a_known_place_only_when_it_is_safe() {
        let mut rng = Rng(29);
        let (mut used, mut asked) = (0, 0);
        let mut cutter = Cutter::new(TARGET);
        for _ in 0..4000 {
            let n = 3 + rng.below(60);
            let text = mixed_text(&mut rng, n);
            let mut named = Vec::new();
            let (c, _) = cutter.cut_after(&text, None, |pieces, _| {
                let from = pieces.last().map_or(0, |p| p.0);
                let mut to = from + 1 + rng.below(600);
                if rng.below(3) == 0 {
                    // (After a backslash: an escape can go on there.)
                    to = text.as_bytes()[to.min(text.len())..].iter().position(|b| *b == b'\\').map_or(to, |i| to + i + 1);
                }
                named.push(to);
                Some(to)
            });
            asked += named.len();
            let at = c.pieces.iter().zip(&named).filter(|(p, to)| p.0 == **to).count();
            used += at;
            let (mut start, mut base, mut got) = (0, 0u32, Vec::new());
            for (k, &(end, positions)) in c.pieces.iter().enumerate() {
                got.extend(words(&text[start..end]).into_iter().map(|(pos, w)| (base as usize + pos, w)));
                assert!(k + 1 == c.pieces.len() || positions - base >= MIN_POSITIONS, "piece {k} of {text:?}");
                (start, base) = (end, positions);
            }
            assert_eq!(got, words(&text), "{text:?} cut at {:?}", c.pieces);
        }
        assert!(used > 400 && used < asked / 2, "{used} of {asked} places used");
    }

    /// A text that starts as an earlier one is cut as if it came alone (`cut_after` = `cut`), whatever the two have in
    /// common: nothing, half of a word, an escape, half of a run of pairs, all of the earlier text, all of the new one,
    /// and wherever the earlier one ends. And each piece ends where the hash over every byte says.
    #[test]
    fn a_text_after_an_earlier_one_is_cut_as_alone() {
        let mut rng = Rng(11);
        let (mut kept, mut none, mut whole) = (0, 0, 0);
        for round in 0..6000 {
            let target = [64, 256, TARGET][round % 3];
            let mut c = Cutter::new(target);
            let n = 3 + rng.below(if round % 3 == 2 { 400 } else { 60 });
            let mut earlier = mixed_text(&mut rng, n);
            if round % 4 == 0 {
                earlier.push_str(&[" \n\t.,;-", "\\\\", "\u{200b}", "ก"][rng.below(4)].repeat(1 + rng.below(60)));
            }
            // The same bytes up to somewhere, and then the rest of it, other words, or nothing.
            let mut common = rng.below(earlier.len() + 1);
            if round % 3 == 0 {
                common = earlier.len();
            }
            while !earlier.is_char_boundary(common) {
                common -= 1;
            }
            let n = rng.below(40);
            let mut text = format!("{}{}", &earlier[..common], mixed_text(&mut rng, n));
            match rng.below(6) {
                0 => text.truncate(common),
                1 => text.push_str(&" .\n".repeat(rng.below(120))),
                _ => {}
            }
            let e = c.cut(&earlier);
            let common = common_start(earlier.as_bytes(), text.as_bytes());
            assert!(earlier.as_bytes()[..common] == text.as_bytes()[..common] && earlier.as_bytes().get(common).is_none_or(|x| Some(x) != text.as_bytes().get(common)));
            let alone = c.cut(&text);
            let mut n = 0;
            let (after, known) = c.cut_after(&text, Some((Earlier { text: &earlier, pieces: &e.pieces, end: e.end }, common)), |_, kept| {
                n = kept;
                None
            });
            assert_eq!(known, usize::MAX);
            assert_eq!(after, alone, "{n} pieces of {earlier:?} for {text:?}");
            assert_eq!(after.pieces[..n], e.pieces[..n]);
            (kept, none, whole) = (kept + n, none + (n == 0) as usize, whole + (common == earlier.len()) as usize);
            // The pieces of the reference.
            let mut toks = Vec::new();
            c.words(&text, &mut toks);
            let (pl, end) = (Places::new(&text, &toks), words_end(text.len(), &toks));
            let (mut s, mut ends) = (0, Vec::new());
            while s < end {
                s = piece_end_reference(&c, &pl, s, end);
                ends.push(s);
            }
            assert_eq!(after.pieces.iter().map(|p| p.0).collect::<Vec<_>>(), ends, "{text:?}");
        }
        assert!(kept > 5_000 && none > 500 && whole > 1_000, "{kept} {none} {whole}");
    }

    /// The cutter as it was before D757, word for word: a map of ALL the words of a text first, and the rules ask that map.
    /// It is the judge of the cutter of the store, which reads a few words around a place only. A cut at another place
    /// costs sharing; a wrong position is a wrong answer of a phrase.
    struct Judge {
        shift: u32,
        min: usize,
        max: usize,
        map: WordMap,
    }

    impl Judge {
        fn new(target: usize) -> Judge {
            Judge { shift: 32 - target.trailing_zeros(), min: target / 4, max: target * 8, map: WordMap::default() }
        }

        fn piece_end(&self, text: &str, s: usize, end: usize) -> usize {
            let b = text.as_bytes();
            let piece = &b[s..end.min(s + self.max)];
            let (from, first) = (self.min.saturating_sub(32).min(piece.len()), (self.min - 1).min(piece.len()));
            let mut h = piece[from..first].iter().fold(0u32, |h, x| (h << 1).wrapping_add(GEAR[*x as usize]));
            let at = piece[first..].iter().position(|x| {
                h = (h << 1).wrapping_add(GEAR[*x as usize]);
                h >> self.shift == 0
            });
            let mut p = match at {
                Some(i) => s + first + i + 1,
                None => s + piece.len(),
            };
            while p < end {
                if !text.is_char_boundary(p) {
                    p += 1;
                } else if let Some(word_end) = self.map.inside(p) {
                    p = word_end;
                } else if b[p - 1] == b'\\' {
                    p += 1;
                } else if self.map.count(s, p) < MIN_POSITIONS {
                    match self.map.next_end(p) {
                        Some(word_end) => p = word_end,
                        None => return end,
                    }
                } else {
                    return p;
                }
            }
            end
        }

        fn cut_after(&mut self, text: &str, earlier: Option<(Earlier, usize)>, mut known: impl FnMut(&[(usize, u32)], usize) -> Option<usize>) -> (Cut, usize) {
            let mut pieces = Vec::new();
            if let Some((e, common)) = earlier {
                pieces.extend_from_slice(&e.pieces[..e.same_pieces(common)]);
                if let Some(&(from, _)) = pieces.last() {
                    self.map.read(&text[from..]);
                    if self.map.end().is_none() {
                        pieces.clear();
                    }
                }
            }
            let (kept, (from, mut positions)) = (pieces.len(), pieces.last().copied().unwrap_or((0, 0)));
            if kept == 0 {
                self.map.read(text);
            }
            let rest = &text[from..];
            let end = self.map.end().filter(|to| rest.len() - to <= END_BYTES).unwrap_or(rest.len());
            let (mut s, mut first) = (0, usize::MAX);
            while s < end {
                let to = match known(&pieces, kept).map(|to| to - from).filter(|to| *to < end && self.safe(rest, s, *to)) {
                    Some(to) => {
                        first = first.min(pieces.len());
                        to
                    }
                    None => self.piece_end(rest, s, end),
                };
                positions += self.map.count(s, to);
                s = to;
                pieces.push((from + s, positions));
            }
            let end = from + end;
            (Cut { pieces, end }, first)
        }

        fn safe(&self, text: &str, s: usize, p: usize) -> bool {
            text.is_char_boundary(p) && self.map.inside(p).is_none() && text.as_bytes()[p - 1] != b'\\' && self.map.count(s, p) >= MIN_POSITIONS
        }
    }

    /// Texts that are hard for a cutter that reads a few words only: one word, one script with no space, runs of marks, of
    /// zero width spaces, of backslashes and of signs, few words between many signs, and every kind of character next to
    /// every other one. `n`: how many parts.
    fn hard_text(r: &mut Rng, n: usize) -> String {
        let chars: Vec<char> = "azAZ09nru\\\\\".,-_ \n{[日本語、。・゛ไทยกำ한국မြန်មាភា\u{200b}\u{200b}éßΣςя\u{300}\u{301}\u{3099}İ٣ၐ𝒳😀\u{2019}\u{a0}\u{fe0f}".chars().collect();
        let mut text = String::new();
        match r.below(8) {
            // One character, or two of them in turn: one word, or none.
            0 => {
                let two = [chars[r.below(chars.len())], chars[r.below(chars.len())]];
                (0..n * 40).for_each(|i| text.push(two[i % 2]));
            }
            // Few words between long runs of one sign.
            1 => (0..n).for_each(|_| {
                let sign = [' ', '-', '\\', '\u{301}', '\u{200b}', '。', '😀'][r.below(7)];
                text.extend(std::iter::repeat_n(sign, r.below(90)));
                text.push(chars[r.below(chars.len())]);
            }),
            // Every character, from a few kinds of them to all.
            2..=4 => {
                let (from, kinds) = (r.below(chars.len()), 1 + r.below(chars.len()));
                (0..n * 30).for_each(|_| text.push(chars[(from + r.below(kinds)) % chars.len()]));
            }
            _ => text = mixed_text(r, n),
        }
        // An end with no word (or with one), around the 256 bytes that can be taken off.
        if r.below(3) == 0 {
            let sign = [".", " ", "。", "\u{301}", "\u{200b}", "\\"][r.below(6)];
            text.push_str(&sign.repeat((250 + r.below(12)) / sign.len()));
            text.push_str(["", "", "é", "x"][r.below(4)]);
        }
        text
    }

    /// The pieces, their positions, the end and the first known place are those of the judge: for a text alone, for one
    /// that starts as an earlier one, and with places that somebody names anywhere.
    #[test]
    fn every_text_is_cut_as_the_judge_cuts_it() {
        judged(757);
    }

    /// The same with other seeds (the review of step B): 8 times the texts. `cargo test --release -p magpiedb --lib -- --ignored other_seeds`
    #[test]
    #[ignore = "8 times the work of the test above"]
    fn every_text_is_cut_as_the_judge_cuts_it_with_other_seeds() {
        (1..=8).for_each(judged);
    }

    fn judged(seed: u64) {
        let mut r = Rng(seed);
        let (mut texts, mut cuts, mut near_the_end, mut one, mut kept, mut taken) = (0, 0, 0, 0, 0, 0);
        let fixed = ["", "a", "\\", "日", "ก", "\u{301}", "\u{200b}", " "].map(String::from);
        for round in 0..60_000 {
            let target = [64, 256, TARGET][round % 3];
            let (mut c, mut j) = (Cutter::new(target), Judge::new(target));
            let n = r.below(if round % 3 == 2 { 200 } else { 40 });
            let mut text = if round < fixed.len() { fixed[round].clone() } else { hard_text(&mut r, n) };
            let mut before = None;
            if round % 2 == 1 {
                let mut common = r.below(text.len() + 1);
                while !text.is_char_boundary(common) {
                    common -= 1;
                }
                let n = r.below(20);
                let next = format!("{}{}", &text[..common], hard_text(&mut r, n));
                before = Some(std::mem::replace(&mut text, next));
            }
            let e = before.as_ref().map(|t| j.cut_after(t, None, |_, _| None).0);
            let earlier = || before.as_ref().zip(e.as_ref()).map(|(t, e)| (Earlier { text: t, pieces: &e.pieces, end: e.end }, common_start(t.as_bytes(), text.as_bytes())));
            // A place for each piece, the same for both: near or far, also behind the end of the text.
            let names: Vec<usize> = (0..if round % 4 < 2 { 0 } else { 40 }).map(|_| 1 + r.below(700)).collect();
            let name = |pieces: &[(usize, u32)], _: usize| names.get(pieces.len()).map(|n| pieces.last().map_or(0, |p| p.0) + n);
            let (want, got) = (j.cut_after(&text, earlier(), name), c.cut_after(&text, earlier(), name));
            assert_eq!(got, want, "target {target}, after {before:?}, names {names:?}: {text:?}");
            let pieces = &want.0.pieces;
            texts += 1;
            cuts += pieces.len();
            one += usize::from(pieces.len() == 1);
            near_the_end += usize::from(pieces.iter().rev().nth(1).is_some_and(|p| text.len() - p.0 <= END_BYTES));
            kept += usize::from(earlier().is_some_and(|(e, common)| e.same_pieces(common) > 0));
            taken += usize::from(want.1 != usize::MAX);
        }
        assert!(cuts > 200_000 && near_the_end > 5_000 && one > 5_000 && kept > 5_000 && taken > 2_000, "{texts} texts, {cuts} pieces, {near_the_end} with a cut in the last bytes, {one} with one piece, {kept} after an earlier one, {taken} with a known place");
    }

    /// The step before a text is found among the texts of its batch: in its own trace first, also when several chats of
    /// the trace start with the same words and their steps are mixed; else any text with the same start.
    #[test]
    fn the_step_before_is_found() {
        let start = "You are an agent. ".repeat(30);
        let step = |chat: usize, k: usize| format!("{start}{}", (0..=k).map(|i| format!("chat {chat} message {i}, with some more words. ")).collect::<String>());
        let (mut s, mut texts) = (Starts::default(), Vec::<(String, String)>::new());
        let mut put = |trace: &str, text: String| {
            let get = |(i, _): (u32, u8)| texts[i as usize].1.as_str();
            let keys = s.keys(trace, &text);
            let found = s.find(keys, &text, get);
            let after = found.filter(|(at, common)| common + CLOSING >= get(*at).len()).map(|f| f.0);
            s.put(keys, (texts.len() as u32, 0), after);
            texts.push((trace.to_string(), text));
            found.map(|(at, common)| (at.0 as usize, common))
        };
        assert_eq!(put("a", step(0, 0)), None);
        assert_eq!(put("b", step(9, 0)), Some((0, start.len() + 5)), "the same instructions in another trace");
        // Three chats of one trace, side by side.
        for chat in 1..3 {
            assert_eq!(put("a", step(chat, 0)).map(|f| f.1), Some(start.len() + 5));
        }
        for k in 1..8 {
            for chat in 0..3 {
                let (at, common) = put("a", step(chat, k)).unwrap();
                let before = if k == 1 { [0, 2, 3][chat] } else { 4 + (k - 2) * 3 + chat };
                assert_eq!((at, common), (before, step(chat, k - 1).len()), "chat {chat}, step {k}");
            }
        }
        assert_eq!(put("a", "Something else. ".repeat(40)), None);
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
