//! The text analyzer for span input, output and error.
//!
//! Words are runs of letters and digits, lowercased. The changes from Tantivy's default:
//! - Chinese and Japanese characters (Han, Hiragana, Katakana) are one word each. Tantivy's default makes a whole
//!   run of them one word, which is then too long and dropped, so such text cannot be found. With one word per
//!   character, a phrase query finds any exact run of characters.
//! - Thai, Lao, Khmer and Burmese are written without spaces between words, and Korean joins a noun and its
//!   particles into one word. A run of their characters is indexed as pairs that overlap: `ภาษา` is `ภา`, `าษ`,
//!   `ษา`. A query is split in the same way, so any run of two or more characters is found, and a phrase query
//!   finds it exactly. A character alone is a word only where it stands alone in the text. Pairs and not single
//!   characters, because these scripts have few different characters: almost every text has each of them.
//!   There is no word list: word lists are big, differ per language and need updates.
//! - A combining mark stays in its word. `char::is_alphanumeric` is false for 1,163 of the 2,543 marks of
//!   Unicode 17: the virama and nukta of the Indic scripts, the Thai and Lao tone marks, accents written as a
//!   character of their own (NFD text). As separators they cut `हिन्दी` into `हिन` and `दी`.
//! - Three case rules that lowercase letter by letter gets wrong: `ß` is `ss` (the capitals of `Straße` are
//!   `STRASSE`), the Greek `ς` at the end of a word is `σ` (the capitals have one sigma), and the Turkish `İ` is
//!   `i` (and not `i` with a dot mark after it).
//! - Words up to 255 bytes are kept (default: 39). Hashes, ids and long identifiers stay searchable.
//!   Longer runs (base64 blobs) are dropped, but they keep their position, so phrases around them still work.
//! - Text that holds JSON has escapes like `\nRefund`: the `n` belongs to the escape, not to the word. A word
//!   right after a backslash that starts an escape (`\b \f \n \r \t \uXXXX`) is indexed twice at the same
//!   position: as written (`nrefund`) and without the escape (`refund`). Two backslashes are a written backslash,
//!   not an escape.
//!
//! Not done: no word forms (stems), no text without its accents, no one form for text in two Unicode normal
//! forms (NFC and NFD): a word is found as it is written. A change here changes the file format: bump
//! `SCHEMA_VERSION`, and change the copy of these rules in `tests/model.rs`. `tests/languages.rs` has a real
//! sentence for each script.

use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, TextAnalyzer, Token, TokenStream, Tokenizer};

use crate::letters::LETTERS;

pub const NAME: &str = "magpie";
/// Words of this many bytes or more are not indexed.
pub const MAX_WORD_BYTES: usize = 256;

/// The plain analyzer: the words of a text. A query is tokenized with it (`Store::build`), never with the
/// analyzer of the field (`field_analyzer`): that one adds marks that are not words.
pub fn analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(WordTokenizer::default()).filter(RemoveLongFilter::limit(MAX_WORD_BYTES)).filter(LowerCaser).build()
}

/// The positions that an empty value of a text field takes (`GAP_MARK`): 64 since schema 11 (4,096 in schema 10,
/// where it cost 0.56 points of raw on `real-swe-smith`; docs/DESIGN-PIECES.md 2.3). A phrase can match over a
/// gap only when it leaves out this many positions or more between two of its words: such a query is refused
/// (the guard in `Store::build`). Only a store with pieces on writes an empty value (`Fields::put_texts`, where a pointer stands).
pub const GAP: usize = 64;
/// The word at the last position of a value that ends with a word too long to index.
pub const END_MARK: &str = "\u{2}";
/// The one word of an empty value: a gap of `GAP` positions.
pub const GAP_MARK: &str = "\u{3}";

/// The analyzer of the text fields (`error`, `input`, `output`), registered under `NAME`. It gives the words of
/// `analyzer()` at the same positions, and it makes the values of one field of one document follow each other
/// with no hole (ANU-72, docs/DESIGN-PIECES.md 2.2: a text can be kept as several values, one for each piece).
/// Tantivy starts the next value at the largest `position + position_length` of this one, plus 1 (Tantivy 0.27,
/// postings_writer.rs, `index_text`). So:
/// - every word has a `position_length` of 0: the next value starts right after the last word;
/// - a value that ends with a word too long to index (the word has a position and no entry) gets `END_MARK` at
///   that position, or the next value would start one position too early;
/// - an empty value is one `GAP_MARK` that is `GAP - 1` positions long: the next value starts `GAP` positions
///   later. A text that is empty has no value (`Fields::to_doc`); a text with a pointer has an empty one in its place.
///
/// The marks cannot come from text: the tokenizer makes words from letters, digits and the marks of scripts.
/// For a field with one value, the words and positions in the index are those of `analyzer()`, plus the end mark
/// (test `one_value_has_the_positions_of_the_plain_analyzer`).
pub fn field_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(Glue { inner: WordTokenizer::default(), out: Token::default() }).filter(RemoveLongFilter::limit(MAX_WORD_BYTES)).filter(LowerCaser).build()
}

/// Gives an index the analyzer of its text fields.
///
/// RESTARTABLE (D614): a text that starts with the text of an earlier document of its segment (the next step of a
/// chat) is read from there on only. That is right for this tokenizer, because it carries nothing over the end of a
/// word that an ASCII separator follows: the count of backslashes starts again after each word, a run of pairs ends
/// there, and the word without its escape letters (`variant`) comes before the cut. The words that are not in the text
/// (`END_MARK`, `GAP_MARK`) have the place 0 and are never a cut, and only the end of a text makes them.
/// A change of the tokenizer that looks further back or ahead must end this (`tests/repeats.rs`).
pub fn register(index: &tantivy::Index) {
    index.tokenizers().register_restartable(NAME, field_analyzer());
}

/// The tokenizer of `field_analyzer`: the words of the tokenizer inside, glued to the next value.
#[derive(Clone)]
struct Glue<T> {
    inner: T,
    out: Token,
}

struct GlueStream<'a, S> {
    inner: S,
    out: &'a mut Token,
    /// 0: words. 1: an empty value. 2: done.
    state: u8,
    /// The position of the last word, and if that word is too long to index.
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
        let mark = |out: &mut Token, text: &str, position: usize, length: usize| {
            out.text.clear();
            out.text.push_str(text);
            (out.position, out.offset_from, out.offset_to, out.position_length) = (position, 0, 0, length);
        };
        match self.state {
            0 if self.inner.advance() => {
                // A copy: the tokenizer inside counts its positions in its own token.
                let t = self.inner.token();
                self.out.text.clear();
                self.out.text.push_str(&t.text);
                (self.out.position, self.out.offset_from, self.out.offset_to, self.out.position_length) = (t.position, t.offset_from, t.offset_to, 0);
                // The filter after this tokenizer drops the word by this length (`RemoveLongFilter`).
                (self.last, self.last_long) = (t.position, t.text.len() >= MAX_WORD_BYTES);
            }
            0 if self.last_long => {
                mark(self.out, END_MARK, self.last, 0);
                self.state = 2;
            }
            1 => {
                mark(self.out, GAP_MARK, 0, GAP - 1);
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

/// Han, Hiragana, Katakana: one word per character.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF      // Hiragana, Katakana
        | 0x3400..=0x4DBF    // CJK extension A
        | 0x4E00..=0x9FFF    // CJK unified
        | 0xF900..=0xFAFF    // CJK compatibility
        | 0x20000..=0x2FA1F) // CJK extensions B and later
}

/// The letters and marks that are indexed as pairs: the scripts that Unicode says need a word list to find the
/// words (line-break class SA in LineBreak.txt), and the Hangul syllables. Their digits are digits as in any script: they
/// are not in these ranges. A character here that is no letter and no mark is a sign.
#[rustfmt::skip]
const PAIRS: &[(u32, u32)] = &[
    (0x0E00, 0x0E4F), (0x0E5A, 0x0ECF), (0x0EDA, 0x0EFF),    // Thai, Lao
    (0x1000, 0x103F), (0x104A, 0x108F), (0x109A, 0x109F),    // Myanmar (Burmese, Shan, Mon, Karen)
    (0x1780, 0x17DF),                                        // Khmer
    (0x1950, 0x19CF),                                        // Tai Le, New Tai Lue
    (0x1A20, 0x1A7F), (0x1A9A, 0x1AAF),                      // Tai Tham
    (0xA9E0, 0xA9EF), (0xA9FA, 0xA9FF), (0xAA60, 0xAADF),    // Myanmar extended B and A, Tai Viet
    (0xAC00, 0xD7A3),                                        // Hangul syllables
    (0x11700, 0x1172F), (0x1173C, 0x1174F),                  // Ahom
];

/// What a character is for the words. `Mark`: a combining mark that is no letter (`MARKS`), it continues a word and never
/// starts one. `Letter`: a letter or a digit, those of `is_cjk` too.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
enum Kind {
    Sign,
    Mark,
    Letter,
    Pair,
}

/// The kind of each character, two bits for each (D760). The compiler makes it from `LETTERS`, `MARKS` and `PAIRS`. The
/// standard library adds up 344 numbers to say that U+0E01 (Thai) is a letter (Rust 1.99.1); this table reads one byte.
/// Nothing after its end has a word.
static KINDS: [u8; 0x40000 / 4] = {
    const fn set(kinds: &mut [u8], (mut c, last): (u32, u32), kind: Kind) {
        while c <= last {
            let (at, bit) = (c as usize / 4, c % 4 * 2);
            if bit == 0 && c + 3 <= last {
                kinds[at] = kind as u8 * 0b0101_0101; // four characters at once
                c += 4;
            } else {
                kinds[at] = kinds[at] & !(3 << bit) | (kind as u8) << bit;
                c += 1;
            }
        }
    }
    let (mut kinds, mut i) = ([Kind::Sign as u8; 0x40000 / 4], 0);
    while i < MARKS.len() {
        set(&mut kinds, MARKS[i], Kind::Mark);
        i += 1;
    }
    i = 0;
    while i < LETTERS.len() {
        set(&mut kinds, LETTERS[i], Kind::Letter);
        i += 1;
    }
    i = 0;
    while i < PAIRS.len() {
        let (mut c, last) = PAIRS[i];
        while c <= last {
            if kinds[c as usize / 4] >> (c % 4 * 2) & 3 != Kind::Sign as u8 {
                set(&mut kinds, (c, c), Kind::Pair);
            }
            c += 1;
        }
        i += 1;
    }
    kinds
};

#[inline]
fn kind(c: char) -> Kind {
    match KINDS.get(c as usize / 4).map_or(0, |k| k >> (c as u32 % 4 * 2) & 3) {
        0 => Kind::Sign,
        1 => Kind::Mark,
        2 => Kind::Letter,
        _ => Kind::Pair,
    }
}

/// A letter or a mark that is indexed as a pair with the next one (`PAIRS`).
pub(crate) fn is_pair(c: char) -> bool {
    kind(c) == Kind::Pair
}

/// A zero width space. Writers of Khmer (and of Burmese and Thai) put it between words to say where a line may
/// break, and not every writer does. It does not end a run of pairs, so text with and without it is the same text.
const ZWSP: char = '\u{200B}';

/// Combining marks that `char::is_alphanumeric` does not count (it counts 1,380 of the 2,543 marks of Unicode 17,
/// those with the property Other_Alphabetic). Ranges of general category Mn, Mc, Me from UnicodeData.txt 17.0.0.
/// Two ranges are one when only letters are between them (`KINDS` has those as letters). Left out on purpose: the
/// variation selectors and the marks for symbols (U+20D0..U+20FF), which follow digits in emoji such as the keycaps.
/// The test `marks_table` makes this table again from UnicodeData.txt.
#[rustfmt::skip]
const MARKS: &[(u32, u32)] = &[
    (0x0300, 0x0362), (0x0483, 0x0489), (0x0591, 0x05AF), (0x0658, 0x0658), (0x06DF, 0x06E0), (0x06EA, 0x06EC),
    (0x0740, 0x074A), (0x07EB, 0x07F3), (0x07FD, 0x07FD), (0x0818, 0x082D), (0x0859, 0x085B), (0x0898, 0x08E1),
    (0x08EA, 0x0954), (0x09BC, 0x09BC), (0x09CD, 0x09CD), (0x09FE, 0x09FE), (0x0A3C, 0x0A3C), (0x0A4D, 0x0A4D),
    (0x0ABC, 0x0ABC), (0x0ACD, 0x0ACD), (0x0AFD, 0x0AFF), (0x0B3C, 0x0B3C), (0x0B4D, 0x0B4D), (0x0B55, 0x0B55),
    (0x0BCD, 0x0BCD), (0x0C3C, 0x0C3C), (0x0C4D, 0x0C4D), (0x0CBC, 0x0CBC), (0x0CCD, 0x0CCD), (0x0D3B, 0x0D3C),
    (0x0D4D, 0x0D4D), (0x0DCA, 0x0DCA), (0x0E47, 0x0E4E), (0x0EBA, 0x0EBA), (0x0EC8, 0x0ECE), (0x0F18, 0x0F19),
    (0x0F35, 0x0F35), (0x0F37, 0x0F37), (0x0F39, 0x0F39), (0x0F3E, 0x0F3F), (0x0F84, 0x0F84), (0x0F86, 0x0F87),
    (0x0FC6, 0x0FC6), (0x1037, 0x103A), (0x135D, 0x135F), (0x1714, 0x1715), (0x1734, 0x1734), (0x17B4, 0x17D3),
    (0x17DD, 0x17DD), (0x180B, 0x180D), (0x180F, 0x180F), (0x1939, 0x193B), (0x1A60, 0x1A7C), (0x1A7F, 0x1A7F),
    (0x1AB0, 0x1ADD), (0x1AE0, 0x1AEB), (0x1B34, 0x1B44), (0x1B6B, 0x1B73), (0x1BAA, 0x1BAB), (0x1BE6, 0x1BF3),
    (0x1C37, 0x1C37), (0x1CD0, 0x1CD2), (0x1CD4, 0x1CF9), (0x1DC0, 0x1DFF), (0x2CEF, 0x2CF1), (0x2D7F, 0x2D7F),
    (0x302A, 0x302F), (0x3099, 0x309A), (0xA66F, 0xA672), (0xA67C, 0xA67D), (0xA6F0, 0xA6F1), (0xA806, 0xA806),
    (0xA82C, 0xA82C), (0xA8C4, 0xA8C4), (0xA8E0, 0xA8F1), (0xA92B, 0xA92D), (0xA953, 0xA953), (0xA9B3, 0xA9C0),
    (0xAABF, 0xAAC1), (0xAAF6, 0xAAF6), (0xABEC, 0xABED), (0xFE20, 0xFE2F), (0x101FD, 0x101FD), (0x102E0, 0x102E0),
    (0x10A38, 0x10A3A), (0x10A3F, 0x10A3F), (0x10AE5, 0x10AE6), (0x10D6A, 0x10D6D), (0x10EFD, 0x10EFF),
    (0x10F46, 0x10F50), (0x10F82, 0x10F85), (0x11046, 0x11046), (0x11070, 0x11070), (0x1107F, 0x110BA),
    (0x11133, 0x11134), (0x11173, 0x11173), (0x111C0, 0x111C0), (0x111C9, 0x111CC), (0x11235, 0x11236),
    (0x112E9, 0x112EA), (0x1133B, 0x1133C), (0x1134D, 0x1134D), (0x11366, 0x1136C), (0x11370, 0x11374),
    (0x113CE, 0x113D2), (0x113E1, 0x113E2), (0x11442, 0x11446), (0x1145E, 0x1145E), (0x114C2, 0x114C3),
    (0x115BF, 0x115C0), (0x1163F, 0x1163F), (0x116B6, 0x116B7), (0x1172B, 0x1172B), (0x11839, 0x1183A),
    (0x1193D, 0x11943), (0x119E0, 0x119E0), (0x11A33, 0x11A34), (0x11A47, 0x11A47), (0x11A98, 0x11A99),
    (0x11C3F, 0x11C3F), (0x11D42, 0x11D45), (0x11D97, 0x11D97), (0x11F41, 0x11F42), (0x11F5A, 0x11F5A),
    (0x13440, 0x13455), (0x1612F, 0x1612F), (0x16AF0, 0x16AF4), (0x16B30, 0x16B36), (0x16FE4, 0x16FE4),
    (0x1BC9D, 0x1BC9D), (0x1CF00, 0x1CF2D), (0x1CF30, 0x1CF46), (0x1D165, 0x1D169), (0x1D16D, 0x1D172),
    (0x1D17B, 0x1D182), (0x1D185, 0x1D18B), (0x1D1AA, 0x1D1AD), (0x1D242, 0x1D244), (0x1DA00, 0x1DA36),
    (0x1DA3B, 0x1DA6C), (0x1DA75, 0x1DA75), (0x1DA84, 0x1DA84), (0x1DA9B, 0x1DA9F), (0x1DAA1, 0x1DAAF),
    (0x1E130, 0x1E136), (0x1E2AE, 0x1E2AE), (0x1E2EC, 0x1E2EF), (0x1E4EC, 0x1E4EF), (0x1E5EE, 0x1E5EF),
    (0x1E8D0, 0x1E8D6), (0x1E944, 0x1E94A),
];

/// Adds a word to a token with the three case rules of the module doc. `LowerCaser` does the rest.
fn push_folded(out: &mut String, word: &str) {
    if word.is_ascii() {
        return out.push_str(word);
    }
    for c in word.chars() {
        match c {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ς' => out.push('σ'),
            'İ' => out.push('i'),
            c => out.push(c),
        }
    }
}

/// The character at byte `i` and its length in bytes. ASCII is read without decoding: most text is ASCII.
#[inline]
fn char_at(text: &str, i: usize) -> (char, usize) {
    let b = text.as_bytes()[i];
    if b < 0x80 {
        return (b as char, 1);
    }
    let c = text[i..].chars().next().expect("i is at a character boundary");
    (c, c.len_utf8())
}

/// The words of a text with their positions and byte places, before the long words are dropped and before lower case.
#[derive(Clone, Default)]
pub struct WordTokenizer {
    token: Token,
}

pub struct WordTokenStream<'a> {
    words: Words<'a>,
    token: &'a mut Token,
}

/// The places of the words of a text. THE word rules are here, once: `WordTokenizer` gives these words with their text,
/// `each_word` the same in lower case, and `WordMap` says where they are.
pub(crate) struct Words<'a> {
    text: &'a str,
    /// Byte offset of the next character to read.
    at: usize,
    /// The position of the last word (before the first one: the number before 0).
    position: usize,
    /// Backslashes right before the next character. Odd: the character is escaped.
    slashes: usize,
    /// The next token, at the same position: the last word without its escape letters.
    variant: Option<(usize, usize, bool)>,
    /// The next character is the second half of the pair before it.
    paired: bool,
}

/// One word: its position and its bytes in the text.
#[derive(Clone, Copy)]
pub(crate) struct Word {
    pub position: usize,
    pub from: usize,
    pub to: usize,
    /// Its text is these one or two characters (`is_pair`: a zero width space between them is not a part of it). None:
    /// its text is its bytes.
    pair: Option<(char, Option<char>)>,
    /// ASCII letters and digits only.
    ascii: bool,
}

/// What an ASCII byte is: a separator, a backslash (a separator too), a letter or a digit. `OTHER`: not ASCII.
const SEPARATOR: u8 = 0;
const SLASH: u8 = 1;
const LETTER: u8 = 2;
const OTHER: u8 = 3;
const KIND: [u8; 256] = {
    let (mut kind, mut b) = ([SEPARATOR; 256], 0);
    while b < 256 {
        kind[b] = match b as u8 {
            b'\\' => SLASH,
            x if x.is_ascii_alphanumeric() => LETTER,
            0x80.. => OTHER,
            _ => SEPARATOR,
        };
        b += 1;
    }
    kind
};

/// The top bit of each of eight bytes that is an ASCII letter or digit.
#[inline]
fn letters(x: u64) -> u64 {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    let low = x & !(ONES << 7);
    // Each of these has its top bit set when the byte is `n` or more. No byte is over 0x7f, so no sum goes over 0xff.
    let from = |x: u64, n: u8| x + ONES * (0x80 - n) as u64;
    let small = low | ONES << 5; // `A` is `a`
    let letter = from(small, b'a') & !from(small, b'z' + 1);
    let digit = from(low, b'0') & !from(low, b'9' + 1);
    (letter | digit) & !x & ONES << 7
}

/// How many bytes of a word that follows a backslash belong to a JSON escape: `n` in `\nRefund`, `u00e9` in
/// `\u00e9t`. 0 if none, or if nothing would be left of the word.
fn escape_len(word: &str) -> usize {
    let b = word.as_bytes();
    let n = match b.first() {
        Some(b'b' | b'f' | b'n' | b'r' | b't') => 1,
        Some(b'u') if b.len() >= 5 && b[1..5].iter().all(u8::is_ascii_hexdigit) => 5,
        _ => 0,
    };
    if n < b.len() { n } else { 0 }
}

impl<'a> Words<'a> {
    pub fn new(text: &'a str) -> Words<'a> {
        Words { text, at: 0, position: usize::MAX, slashes: 0, variant: None, paired: false }
    }

    /// The end of a word whose bytes up to `at` are read: the letters, digits and marks that follow each other. It stops
    /// before a character that is a word or a pair of its own (`is_cjk`, `is_pair`). And: all of it from `at` on is ASCII.
    #[inline]
    fn end_of(&self, mut at: usize) -> (usize, bool) {
        let (bytes, mut ascii) = (self.text.as_bytes(), true);
        loop {
            // Eight bytes at a time: most words end in the first eight.
            while let Some(eight) = bytes[at..].first_chunk::<8>() {
                let n = (!letters(u64::from_le_bytes(*eight)) & 0x8080_8080_8080_8080).trailing_zeros() as usize / 8;
                at += n;
                if n < 8 {
                    break;
                }
            }
            while at < bytes.len() && KIND[bytes[at] as usize] == LETTER {
                at += 1;
            }
            if at == bytes.len() || KIND[bytes[at] as usize] != OTHER {
                return (at, ascii);
            }
            let (n, len) = char_at(self.text, at);
            if !matches!(kind(n), Kind::Letter | Kind::Mark) || is_cjk(n) {
                return (at, ascii);
            }
            at += len;
            ascii = false;
        }
    }

    /// The word from `from` to `to` (its end: `self.at`).
    #[inline]
    fn word(&mut self, from: usize, to: usize, ascii: bool) -> Word {
        self.at = to;
        if std::mem::take(&mut self.slashes) % 2 == 1 {
            let skip = escape_len(&self.text[from..to]);
            if skip > 0 {
                self.variant = Some((from + skip, to, ascii));
            }
        }
        Word { position: self.position, from, to, pair: None, ascii }
    }
}

impl Iterator for Words<'_> {
    type Item = Word;

    #[inline]
    fn next(&mut self) -> Option<Word> {
        if let Some((from, to, ascii)) = self.variant.take() {
            // same position as the word before
            return Some(Word { position: self.position, from, to, pair: None, ascii });
        }
        self.position = self.position.wrapping_add(1);
        let (text, bytes) = (self.text, self.text.as_bytes());
        while self.at < bytes.len() {
            let from = self.at;
            match KIND[bytes[from] as usize] {
                SEPARATOR => {
                    self.slashes = 0;
                    self.at += 1;
                }
                SLASH => {
                    self.slashes += 1;
                    self.at += 1;
                }
                LETTER => {
                    let (to, ascii) = self.end_of(from + 1);
                    return Some(self.word(from, to, ascii));
                }
                _ => {
                    let (c, len) = char_at(text, from);
                    self.at += len;
                    if is_pair(c) {
                        self.slashes = 0;
                        let second = std::mem::take(&mut self.paired);
                        let mut next = self.at;
                        while text[next..].starts_with(ZWSP) {
                            next += ZWSP.len_utf8();
                        }
                        let n = text[next..].chars().next().filter(|&n| is_pair(n));
                        if n.is_none() && second {
                            continue; // the last character of a run: it is in the pair before it
                        }
                        let mut to = self.at;
                        if let Some(n) = n {
                            // the pair; the next token starts at its second character
                            to = next + n.len_utf8();
                            (self.at, self.paired) = (next, true);
                        }
                        return Some(Word { position: self.position, from, to, pair: Some((c, n)), ascii: false });
                    }
                    if kind(c) != Kind::Letter {
                        // a mark with no letter before it is a separator too
                        self.slashes = 0;
                        continue;
                    }
                    let to = if is_cjk(c) { self.at } else { self.end_of(self.at).0 };
                    return Some(self.word(from, to, false));
                }
            }
        }
        None
    }
}

/// Calls `f` with the position and the bytes (UTF-8) of each word of `analyzer()`, without its boxes and its copies: the
/// plan of a text asks for the words of each piece (`plan::budget::BatchWords`). `room`: for words that are not ASCII.
pub(crate) fn each_word<E>(text: &str, room: &mut [String; 2], mut f: impl FnMut(usize, &[u8]) -> Result<(), E>) -> Result<(), E> {
    let bytes = text.as_bytes();
    let mut small = [0u8; MAX_WORD_BYTES];
    for w in Words::new(text) {
        if w.ascii {
            let n = w.to - w.from;
            if n >= MAX_WORD_BYTES {
                continue;
            }
            match bytes[w.from..].first_chunk::<8>() {
                // Most words: eight bytes are read and written at once.
                Some(eight) if n <= 8 => small[..8].copy_from_slice(&lower(u64::from_le_bytes(*eight)).to_le_bytes()),
                _ => {
                    small[..n].copy_from_slice(&bytes[w.from..w.to]);
                    small[..n].make_ascii_lowercase();
                }
            }
            f(w.position, &small[..n])?;
            continue;
        }
        let [folded, small] = &mut *room;
        folded.clear();
        match w.pair {
            None => push_folded(folded, &text[w.from..w.to]),
            Some((a, b)) => {
                folded.push(a);
                folded.extend(b);
            }
        }
        if folded.len() < MAX_WORD_BYTES {
            // As `LowerCaser` does it: character by character.
            small.clear();
            small.extend(folded.chars().flat_map(char::to_lowercase));
            f(w.position, small.as_bytes())?;
        }
    }
    Ok(())
}

/// No word goes on over this character, and nothing that comes before it changes the words after it. (A Han or Kana
/// character is a word alone. A zero width space can be inside a pair.)
fn is_edge(c: char) -> bool {
    is_cjk(c) || kind(c) == Kind::Sign && c != ZWSP
}

/// The last place up to `at` where the words can be read from: after an edge, or `from`, a place inside no word.
fn edge_before(text: &str, from: usize, at: usize) -> usize {
    text[from..at].char_indices().rev().find(|(_, c)| is_edge(*c)).map_or(from, |(i, c)| from + i + c.len_utf8())
}

/// A cut at `at` is inside a word: the end of it (of a run of pairs: the end of the run). `from`: a place before it that is
/// inside no word. Only the text around `at` is read (as `last_word_end` and `word_at`: the cutter asks at a few places, and
/// most texts are never cut).
pub(crate) fn inside_word(text: &str, from: usize, at: usize) -> Option<usize> {
    let sign = |b: Option<&u8>| b.is_none_or(|b| b.is_ascii() && !b.is_ascii_alphanumeric());
    let bytes = text.as_bytes();
    if at == from || sign(bytes.get(at)) || sign(bytes.get(at - 1)) {
        return None;
    }
    let (start, mut end) = (edge_before(text, from, at), at);
    for w in Words::new(&text[start..]) {
        if start + w.from >= end {
            break;
        }
        end = end.max(start + w.to);
    }
    (end > at).then_some(end)
}

/// The word with this position in `text[from..]`, where no word goes on over `from`: its first byte, and its end (in a run of
/// pairs a cut there is inside the next one: `inside_word`).
pub(crate) fn word_at(text: &str, from: usize, position: usize) -> Option<(usize, usize)> {
    Words::new(&text[from..]).find(|w| w.position == position).map(|w| (from + w.from, from + w.to))
}

/// The end of the last word of a text, when `most` bytes or fewer follow it.
pub(crate) fn last_word_end(text: &str, most: usize) -> Option<usize> {
    let mut end = text.len();
    loop {
        end = text[..end].trim_end_matches(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric()).len();
        let c = text[..end].chars().next_back().filter(|_| text.len() - end <= most)?;
        let at = end - c.len_utf8();
        // What follows `end` has no word in it, and no word goes on into it.
        let start = if is_edge(c) { at } else { edge_before(text, 0, at) };
        if let Some(w) = Words::new(&text[start..end]).last() {
            return Some(start + w.to).filter(|to| text.len() - to <= most);
        }
        end = start;
    }
}

/// Eight bytes with each ASCII capital in lower case.
#[inline]
fn lower(x: u64) -> u64 {
    let mut b = x.to_le_bytes();
    b.make_ascii_lowercase();
    u64::from_le_bytes(b)
}

/// Where the words of a text are, one bit for each of its bytes: the cutter counts the positions of a text that is cut
/// with it (`cut::Cutter::count`). A list of the words is twice as large as the text.
#[derive(Default)]
pub(crate) struct WordMap {
    /// The first byte of each word that has a position of its own.
    starts: Vec<u64>,
    /// A cut before this byte is inside a word.
    inside: Vec<u64>,
}

impl WordMap {
    /// The words of `text`, which starts where no word goes on (`Words`). 64 bytes at a time where they are ASCII:
    /// there a word is a run of letters and digits. Around every other character `Words` says what a word is.
    pub fn read(&mut self, text: &str) {
        let bytes = text.as_bytes();
        for bits in [&mut self.starts, &mut self.inside] {
            bits.clear();
            bits.resize(bytes.len() / 64 + 1, 0);
        }
        // The next byte to read, and: the byte before it is a letter or a digit of a word that can go on here.
        let (mut at, mut goes_on) = (0, false);
        while at < bytes.len() {
            let block = at / 64;
            let mut last = [0u8; 64];
            let b: &[u8; 64] = match bytes[block * 64..].first_chunk() {
                Some(b) => b,
                None => {
                    last[..bytes.len() - block * 64].copy_from_slice(&bytes[block * 64..]);
                    &last
                }
            };
            let (mut letter, mut other) = (0u64, 0u64);
            for (i, eight) in b.as_chunks::<8>().0.iter().enumerate() {
                let x = u64::from_le_bytes(*eight);
                // The top bits of the eight bytes, next to each other.
                let pack = |x: u64| ((x >> 7 & 0x0101_0101_0101_0101).wrapping_mul(0x0102_0408_1020_4080)) >> 56;
                letter |= pack(letters(x)) << (i * 8);
                other |= pack(x) << (i * 8);
            }
            while at / 64 == block {
                let from = !0u64 << (at % 64);
                let end = match other & from {
                    0 => 64,
                    o => o.trailing_zeros() as usize,
                };
                let here = letter & from & if end == 64 { !0 } else { (1 << end) - 1 };
                let after = here << 1 | u64::from(goes_on) << (at % 64);
                self.starts[block] |= here & !after;
                self.inside[block] |= here & after;
                if end == 64 {
                    goes_on = here >> 63 == 1;
                    at = (block + 1) * 64;
                } else {
                    at = self.slowly(text, block * 64 + end);
                    goes_on = false;
                }
            }
        }
    }

    /// The words around byte `at`, the first byte of a character that is not ASCII, until one of them ends at an ASCII
    /// byte that is no part of a word. Gives the place of that byte (or the end of the text).
    fn slowly(&mut self, text: &str, at: usize) -> usize {
        let bytes = text.as_bytes();
        // The word that can go on over `at` is read again from its start.
        let from = at - bytes[..at].iter().rev().take_while(|b| b.is_ascii_alphanumeric()).count();
        let mut words = Words::new(&text[from..]);
        let mut position = usize::MAX;
        while let Some(w) = words.next() {
            if w.position == position {
                continue; // the word again, without its escape letters
            }
            position = w.position;
            let (start, to) = (from + w.from, from + w.to);
            self.starts[start / 64] |= 1 << (start % 64);
            self.set_inside(start + 1, to);
            if w.pair.is_none() && bytes.get(to).is_none_or(|b| b.is_ascii() && !b.is_ascii_alphanumeric()) {
                return to;
            }
        }
        bytes.len()
    }

    fn set_inside(&mut self, from: usize, to: usize) {
        let mut at = from;
        while at < to {
            let n = (64 - at % 64).min(to - at);
            self.inside[at / 64] |= (!0u64 >> (64 - n)) << (at % 64);
            at += n;
        }
    }

    /// The words with a position of their own that start in these bytes. From a place inside no word to another one: the
    /// positions between them.
    pub fn count(&self, from: usize, to: usize) -> u32 {
        let (a, b) = (from / 64, to / 64);
        let (low, high) = (!0u64 << (from % 64), !(!0u64 << (to % 64)));
        if a == b {
            return (self.starts[a] & low & high).count_ones();
        }
        (self.starts[a] & low).count_ones() + self.starts[a + 1..b].iter().map(|w| w.count_ones()).sum::<u32>() + (self.starts[b] & high).count_ones()
    }

    /// The first byte at `at` or after it where the bit is `set`.
    #[cfg(test)]
    fn next(bits: &[u64], at: usize, set: bool) -> Option<usize> {
        let of = |w: u64| if set { w } else { !w };
        let mut mask = !0u64 << (at % 64);
        for (i, w) in bits.iter().enumerate().skip(at / 64) {
            let found = of(*w) & mask;
            if found != 0 {
                return Some(i * 64 + found.trailing_zeros() as usize);
            }
            mask = !0;
        }
        None
    }

    /// A cut at `at` is inside a word: the end of it (of a run of pairs: the end of the run). This and the next two are for
    /// the judge of the cutter (`cut::tests::Judge`), which asked the map before D757.
    #[cfg(test)]
    pub fn inside(&self, at: usize) -> Option<usize> {
        (self.inside[at / 64] >> (at % 64) & 1 == 1).then(|| WordMap::next(&self.inside, at, false).expect("the bit after the text is not set"))
    }

    /// The end of the first word that starts at `at` or after it.
    #[cfg(test)]
    pub fn next_end(&self, at: usize) -> Option<usize> {
        let start = WordMap::next(&self.starts, at, true)?;
        Some(WordMap::next(&self.inside, start + 1, false).expect("the bit after the text is not set"))
    }

    /// The end of the last word.
    #[cfg(test)]
    pub fn end(&self) -> Option<usize> {
        let (i, w) = self.starts.iter().zip(&self.inside).map(|(a, b)| a | b).enumerate().rfind(|(_, w)| *w != 0)?;
        Some(i * 64 + 64 - w.leading_zeros() as usize)
    }
}

impl Tokenizer for WordTokenizer {
    type TokenStream<'a> = WordTokenStream<'a>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> WordTokenStream<'a> {
        self.token.reset();
        WordTokenStream { words: Words::new(text), token: &mut self.token }
    }
}

impl TokenStream for WordTokenStream<'_> {
    fn advance(&mut self) -> bool {
        let t = &mut *self.token;
        t.text.clear();
        let Some(w) = self.words.next() else { return false };
        (t.position, t.offset_from, t.offset_to) = (w.position, w.from, w.to);
        match w.pair {
            None => push_folded(&mut t.text, &self.words.text[w.from..w.to]),
            Some((a, b)) => {
                t.text.push(a);
                t.text.extend(b);
            }
        }
        true
    }
    fn token(&self) -> &Token {
        self.token
    }
    fn token_mut(&mut self) -> &mut Token {
        self.token
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::letters::UNICODE;

    fn words(text: &str) -> Vec<(usize, String)> {
        let mut a = analyzer();
        let mut ts = a.token_stream(text);
        let mut out = vec![];
        while ts.advance() {
            out.push((ts.token().position, ts.token().text.clone()));
        }
        out
    }

    /// `is_mark` and `is_pair` as they were before the table (D760), with the letters of the standard library. (They hide the
    /// two of the tokenizer in this module.)
    fn is_mark(c: char) -> bool {
        MARKS.iter().any(|&(lo, hi)| (lo..=hi).contains(&(c as u32)))
    }

    fn is_pair(c: char) -> bool {
        match c as u32 {
            0xAC00..=0xD7A3 => true,
            0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x1950..=0x19DF | 0x1A20..=0x1AAF | 0xA9E0..=0xA9FF | 0xAA60..=0xAADF | 0x11700..=0x1174F => {
                c.is_alphabetic() || is_mark(c)
            }
            _ => false,
        }
    }

    /// The table of the kinds: a hash of it, on every compiler. And where the standard library has the same Unicode version,
    /// every character has the kind that the rule with the standard library gives.
    #[test]
    fn the_table_is_the_rule() {
        let what_to_do = "The words of a text are in the files of every store. Keep the table as it is, so that old stores stay right. \
                          Another table is a step of the file format: a decision in docs/PLAN.md (crates/core/docs/agent-queries.md, D760).";
        let hash = ('\0'..=char::MAX).fold(0xcbf2_9ce4_8422_2325_u64, |h, c| (h ^ kind(c) as u64).wrapping_mul(0x100_0000_01b3)); // FNV-1a
        assert_eq!(hash, HASH, "{what_to_do}");
        // (not `eprintln!`: the test runner hides that when a test passes)
        let (its, ours, same) = (char::UNICODE_VERSION, UNICODE, char::UNICODE_VERSION == UNICODE);
        let said = if same { "compared with the standard library" } else { "NOT compared with the standard library" };
        writeln!(std::io::stderr(), "the_table_is_the_rule: {said}: this Rust has Unicode {its:?}, the table {ours:?}").unwrap();
        if !same {
            return;
        }
        for c in '\0'..=char::MAX {
            let want = match () {
                _ if is_pair(c) => Kind::Pair,
                _ if c.is_alphanumeric() => Kind::Letter,
                _ if is_mark(c) => Kind::Mark,
                _ => Kind::Sign,
            };
            assert_eq!(kind(c), want, "U+{:04X}. {what_to_do}", c as u32);
            assert_eq!(is_edge(c), is_cjk(c) || !(c.is_alphanumeric() || is_mark(c) || is_pair(c) || c == ZWSP), "U+{:04X}", c as u32);
        }
    }

    const HASH: u64 = 0x07af_1057_ee17_3c56;

    /// The word rules as they were written first, one character after the other. The words are in the files of every
    /// store: a change of them changes the file format.
    struct Reference<'a> {
        text: &'a str,
        /// Byte offset of the next character to read.
        at: usize,
        token: &'a mut Token,
        /// Backslashes right before the next character. Odd: the character is escaped.
        slashes: usize,
        /// The next token, at the same position: the last word without its escape letters.
        variant: Option<(usize, usize)>,
        /// The next character is the second half of the pair before it.
        paired: bool,
    }

    impl Reference<'_> {
        fn advance(&mut self) -> bool {
            self.token.text.clear();
            if let Some((from, to)) = self.variant.take() {
                // same position as the word before
                (self.token.offset_from, self.token.offset_to) = (from, to);
                push_folded(&mut self.token.text, &self.text[from..to]);
                return true;
            }
            self.token.position = self.token.position.wrapping_add(1);
            let (text, end) = (self.text, self.text.len());
            while self.at < end {
                let from = self.at;
                let (c, len) = char_at(text, from);
                self.at += len;
                if len > 1 && is_pair(c) {
                    self.slashes = 0;
                    let second = std::mem::take(&mut self.paired);
                    let mut next = self.at;
                    while text[next..].starts_with(ZWSP) {
                        next += ZWSP.len_utf8();
                    }
                    let n = text[next..].chars().next().filter(|&n| is_pair(n));
                    if n.is_none() && second {
                        continue; // the last character of a run: it is in the pair before it
                    }
                    (self.token.offset_from, self.token.offset_to) = (from, self.at);
                    self.token.text.push(c);
                    if let Some(n) = n {
                        // the pair; the next token starts at its second character
                        self.token.text.push(n);
                        self.token.offset_to = next + n.len_utf8();
                        (self.at, self.paired) = (next, true);
                    }
                    return true;
                }
                if !c.is_alphanumeric() {
                    // a mark with no letter before it is a separator too
                    self.slashes = if c == '\\' { self.slashes + 1 } else { 0 };
                    continue;
                }
                let escaped = std::mem::take(&mut self.slashes) % 2 == 1;
                if !is_cjk(c) {
                    // extend over the following letters, digits and marks; stop before a character of the other two kinds
                    let bytes = text.as_bytes();
                    while self.at < end {
                        let b = bytes[self.at];
                        if b < 0x80 {
                            if !b.is_ascii_alphanumeric() {
                                break;
                            }
                            self.at += 1;
                            continue;
                        }
                        let (n, len) = char_at(text, self.at);
                        if !(n.is_alphanumeric() || is_mark(n)) || is_cjk(n) || is_pair(n) {
                            break;
                        }
                        self.at += len;
                    }
                }
                let to = self.at;
                self.token.offset_from = from;
                self.token.offset_to = to;
                push_folded(&mut self.token.text, &self.text[from..to]);
                let skip = if escaped { escape_len(&self.text[from..to]) } else { 0 };
                if skip > 0 {
                    self.variant = Some((from + skip, to));
                }
                return true;
            }
            false
        }
    }

    /// The words, their positions and their places are those of the reference, with and without their text: for texts
    /// of every script, escapes, marks with no letter, zero width spaces, and the same texts cut at every place.
    #[test]
    fn the_words_are_those_of_the_reference() {
        let mut texts = sample_texts();
        let mut x = 5u64;
        let parts: Vec<char> = "ab9 \\\\nru00e9.\n\"日本語ไทย한국\u{200b}\u{200b}éßΣς\u{300}\u{301}İ٣ၐ𝒳\t{}_-😀".chars().collect();
        for n in 0..4000usize {
            texts.push((0..n % 70).map(|_| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                parts[(x >> 33) as usize % parts.len()]
            }).collect());
        }
        let mut words = 0;
        for text in &texts {
            let (mut token, mut want) = (Token::default(), Vec::new());
            token.reset();
            let mut r = Reference { text, at: 0, token: &mut token, slashes: 0, variant: None, paired: false };
            while r.advance() {
                want.push((r.token.position, r.token.offset_from, r.token.offset_to, r.token.text.clone()));
            }
            let (mut t, mut got) = (WordTokenizer::default(), Vec::new());
            let mut s = t.token_stream(text);
            while s.advance() {
                let t = s.token();
                got.push((t.position, t.offset_from, t.offset_to, t.text.clone()));
            }
            assert_eq!(got, want, "{text:?}");
            assert_eq!(Words::new(text).map(|w| (w.position, w.from, w.to)).collect::<Vec<_>>(), want.iter().map(|w| (w.0, w.1, w.2)).collect::<Vec<_>>(), "{text:?}");
            words += want.len();
            // `each_word`: the words of the analyzer.
            let (mut room, mut small) = (Default::default(), Vec::new());
            each_word(text, &mut room, |at, w| {
                small.push((at, std::str::from_utf8(w).unwrap().to_owned()));
                Ok::<_, ()>(())
            }).unwrap();
            assert_eq!(small, self::words(text), "{text:?}");
        }
        assert!(words > 20_000, "{words}");
        // It stops at the first error.
        let mut n = 0;
        assert_eq!(each_word("one two three", &mut Default::default(), |_, w| { n += 1; if w == b"two" { Err(n) } else { Ok(()) } }), Err(2));
    }

    /// `WordMap` says of every place of a text what the list of its words says: how many positions are before it, if it
    /// is inside a word and where that ends, where the next word ends, and where the last one ends. For texts with every
    /// kind of character at every place of a block of 64 bytes.
    #[test]
    fn the_map_of_the_words_is_the_list_of_them() {
        let mut texts = sample_texts();
        let mut x = 9u64;
        let mut below = |n: usize| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (x >> 33) as usize % n
        };
        let rare: Vec<char> = "日本語ไทย한국\u{200b}éßΣς\u{300}\u{301}İ٣ၐ𝒳😀\u{2019}\u{a0}".chars().collect();
        let plain: Vec<char> = "azAZ09ab  \\nru.\n\"/@[`{_-".chars().collect();
        for n in 0..3000 {
            // From only ASCII to nearly none of it; runs of letters that go over the end of a block.
            let every = [1000, 100, 20, 5, 2][n % 5];
            let letters = [0, 0, 3, 8][below(4)];
            texts.push((0..below(400)).map(|_| if below(every) == 0 { rare[below(rare.len())] } else if below(10) < letters { 'k' } else { plain[below(plain.len())] }).collect());
        }
        let (mut map, mut asked) = (WordMap::default(), 0);
        for text in &texts {
            map.read(text);
            let toks: Vec<Word> = Words::new(text).collect();
            assert_eq!(map.end(), toks.last().map(|t| t.to), "{text:?}");
            let inside = |p: usize| toks.iter().find(|t| t.from < p && p < t.to).map(|t| t.to);
            for at in 0..=text.len() {
                // A run of pairs is one word after the other, each inside the one before it.
                let end = inside(at).map(|mut to| { while let Some(next) = inside(to) { to = next } to });
                assert_eq!(map.inside(at), end, "{at} in {text:?}");
                // The same, from the text around the place only: read from the start, and from the last place inside no word.
                if text.is_char_boundary(at) {
                    let before = (0..at).rev().find(|p| text.is_char_boundary(*p) && inside(*p).is_none()).unwrap_or(0);
                    assert_eq!((inside_word(text, 0, at), inside_word(text, before, at)), (end, end), "{at} after {before} in {text:?}");
                }
                assert_eq!(last_word_end(text, at), map.end().filter(|to| text.len() - to <= at), "{at} bytes after the last word of {text:?}");
                if end.is_some() || !text.is_char_boundary(at) {
                    continue;
                }
                let next = toks.iter().find(|t| t.from >= at);
                let all = toks.last().map_or(0, |t| t.position + 1);
                let before = next.map_or(all, |t| t.position);
                assert_eq!((map.count(0, at) as usize, map.count(at, text.len()) as usize), (before, all - before), "{at} in {text:?}");
                let end = next.map(|t| { let mut to = t.to; while let Some(next) = inside(to) { to = next } to });
                assert_eq!(map.next_end(at), end, "{at} in {text:?}");
                let first = word_at(text, at, 0).map(|(from, to)| (from, inside_word(text, from, to).unwrap_or(to)));
                assert_eq!(first, next.map(|t| t.from).zip(end), "{at} in {text:?}");
                asked += 1;
            }
        }
        assert!(asked > 100_000, "{asked}");
    }

    #[test]
    fn splits_words_cjk_and_long_tokens() {
        let w = |t: &str| words(t).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
        assert_eq!(w("Hello, WORLD! can't x_1"), ["hello", "world", "can", "t", "x", "1"]);
        assert_eq!(w("错误: 内存不足 OOM"), ["错", "误", "内", "存", "不", "足", "oom"]);
        assert_eq!(w("abc東京def"), ["abc", "東", "京", "def"]);
        assert_eq!(w("ひらがな"), ["ひ", "ら", "が", "な"]);
        let sha = "a".repeat(64);
        assert_eq!(w(&format!("id {sha} ok")), ["id", sha.as_str(), "ok"]);
        // 255 bytes kept, 256 dropped, and the dropped word keeps its position
        assert_eq!(w(&"b".repeat(255)).len(), 1);
        assert_eq!(words(&format!("x {} y", "b".repeat(256))), [(0, "x".to_string()), (2, "y".to_string())]);
    }

    #[test]
    fn json_escapes_before_a_word() {
        let p = |v: &[(usize, &str)]| v.iter().map(|(i, w)| (*i, w.to_string())).collect::<Vec<_>>();
        // `\nRefund` in JSON text: the word as written and without the escape, at one position
        assert_eq!(words(r#"{"a":"x\nRefund policy"}"#), p(&[(0, "a"), (1, "x"), (2, "nrefund"), (2, "refund"), (3, "policy")]));
        assert_eq!(words(r"\tab \u00e9t\u00e9"), p(&[(0, "tab"), (0, "ab"), (1, "u00e9t"), (1, "t"), (2, "u00e9")]));
        // two backslashes are a written backslash: no escape; a lone escape letter stays
        assert_eq!(words(r"C:\\new \n"), p(&[(0, "c"), (1, "new"), (2, "n")]));
    }

    #[test]
    fn pairs_for_scripts_without_spaces() {
        let w = |t: &str| words(t).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
        // Thai: every character and mark is in two pairs, but for the first and the last of a run
        assert_eq!(w("ภาษาไทย"), ["ภา", "าษ", "ษา", "าไ", "ไท", "ทย"]);
        assert_eq!(w("ที่นี่"), ["ที", "ี่", "่น", "นี", "ี่"]); // the tone mark U+0E48 is not alphanumeric
        // a run ends at a space, a digit, a Latin letter, a Han character; a character alone is one word
        assert_eq!(w("ปี 2567 ณ กรุงเทพฯ"), ["ปี", "2567", "ณ", "กร", "รุ", "ุง", "งเ", "เท", "ทพ", "พฯ"]);
        assert_eq!(w("ปี๒๕๖๗"), ["ปี", "๒๕๖๗"]);
        assert_eq!(w("appไทย中文ไทย"), ["app", "ไท", "ทย", "中", "文", "ไท", "ทย"]);
        assert_eq!(w("ພາສາລາວ"), ["ພາ", "າສ", "ສາ", "າລ", "ລາ", "າວ"]); // Lao
        assert_eq!(w("ខ្មែរ"), ["ខ្", "្ម", "មែ", "ែរ"]); // Khmer: the sign U+17D2 that joins two letters is a mark
        assert_eq!(w("မြန်မာ"), ["မြ", "ြန", "န်", "်မ", "မာ"]); // Burmese
        // Korean: a noun and its particle are one written word; the pairs find the noun
        assert_eq!(w("한국어를 배운다"), ["한국", "국어", "어를", "배운", "운다"]);
        assert_eq!(w("그 물"), ["그", "물"]);
        assert_eq!(w("ㅋㅋㅋ"), ["ㅋㅋㅋ"]); // single jamo are letters, not syllables
        // a zero width space does not end a run, and is not in the pair
        assert_eq!(w("ខ្មែរ\u{200B}ភាសា"), w("ខ្មែរភាសា"));
        assert_eq!(w("ไทย\u{200B}\u{200B} ไทย\u{200B}"), ["ไท", "ทย", "ไท", "ทย"]);
        // positions count the pairs, so a phrase is a run of pairs
        assert_eq!(words("ไทย ok"), [(0, "ไท".to_string()), (1, "ทย".to_string()), (2, "ok".to_string())]);
    }

    #[test]
    fn marks_stay_in_the_word() {
        let w = |t: &str| words(t).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
        assert_eq!(w("हिन्दी क़लम"), ["हिन्दी", "क़लम"]); // virama U+094D and nukta U+093C
        assert_eq!(w("தமிழ் বাংলা"), ["தமிழ்", "বাংলা"]);
        assert_eq!(w("cafe\u{301} nai\u{308}ve"), ["cafe\u{301}", "nai\u{308}ve"]); // NFD: as written, not the NFC word
        assert_eq!(w("שָׁלוֹם בְּרֵאשִׁ֖ית"), ["שָׁלוֹם", "בְּרֵאשִׁ֖ית"]); // Hebrew points, and an accent of the Bible text
        assert_eq!(w("བོད་ཡིག"), ["བོད", "ཡིག"]); // Tibetan: the mark between syllables is punctuation
        // a mark does not start a word; the marks of emoji are not in a word
        assert_eq!(w("\u{301}a 1\u{FE0F}\u{20E3} x"), ["a", "1", "x"]);
        assert_eq!(words("great \u{2764}\u{FE0F} work"), [(0, "great".to_string()), (1, "work".to_string())]);
        // Han and kana stay one word per character
        assert_eq!(w("か\u{3099}"), ["か"]);
    }

    #[test]
    fn three_case_rules() {
        let w = |t: &str| words(t).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
        assert_eq!(w("Straße STRASSE strasse GROẞ"), ["strasse", "strasse", "strasse", "gross"]);
        assert_eq!(w("ΣΊΣΥΦΟΣ σίσυφος"), ["σίσυφοσ", "σίσυφοσ"]);
        assert_eq!(w("İstanbul istanbul ISTANBUL ıstanbul"), ["istanbul", "istanbul", "istanbul", "ıstanbul"]);
        // the length is that of the word after the three rules: 255 bytes kept, 256 dropped
        assert_eq!(w(&"ß".repeat(127)).len(), 1);
        assert_eq!(w(&"ß".repeat(128)).len(), 0);
    }

    /// (position, position length, word) of the analyzer of the text fields.
    fn field_words(text: &str) -> Vec<(usize, usize, String)> {
        let mut a = field_analyzer();
        let mut ts = a.token_stream(text);
        let mut out = vec![];
        while ts.advance() {
            out.push((ts.token().position, ts.token().position_length, ts.token().text.clone()));
        }
        out
    }

    /// Texts for the two tests below: fixed ones for each rule, and 3,000 made from parts by a fixed seed. Words,
    /// words of 255, 256 and more bytes (ASCII, two bytes a letter, `ß` that is two letters after the case
    /// rule) at the start, in the middle and at the end, JSON escapes, scripts without spaces, signs only, empty.
    fn sample_texts() -> Vec<String> {
        let long = |c: &str, bytes: usize| c.repeat(bytes / c.len());
        let parts: Vec<String> = [
            "refund", "Policy", "x", "42", "e-mail", "a_b", "tool.call", " ", "  ", ", ", ". ", "\n", "\\n", "\\\\n", "\\u00e9t", "\"", "{", "}", ":", "错误", "内存不足", "ひらがな", "ภาษาไทย", "ที่นี่",
            "한국어를", "ខ្មែរ", "हिन्दी", "Straße", "ΣΊΣΥΦΟΣ", "İstanbul", "cafe\u{301}", "\u{200B}", "\u{2764}\u{FE0F}", "\u{2028}",
        ]
        .iter()
        .map(|p| p.to_string())
        .chain([long("b", 255), long("b", 256), long("q", 300), long("é", 254), long("é", 256), long("ß", 254), long("ß", 256), long("Z", 1000)])
        .collect();
        let big = long("k", 256);
        let mut texts: Vec<String> = vec![
            String::new(),
            " ".into(),
            "?!".into(),
            "one".into(),
            "one two three".into(),
            big.clone(),
            format!("{big} {big}"),
            format!("{big} tail"),
            format!("head {big}"),
            format!("head {big} "),
            format!("head {big}?!"),
            format!("head {big} {big}"),
            format!("head \\n{big}"),            // the word as written (257 bytes) and without the escape (256): both too long
            format!("head \\n{}", long("k", 255)), // as written: 256 bytes, too long; without the escape: 255, kept
            format!("{} {}", long("ß", 256), "x"),
            format!("x {}", long("ß", 256)),
            format!("ไทย{big}"),
            format!("{big}错"),
            format!("错{big}"),
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..3000 {
            let n = next(12);
            let mut t = String::new();
            for _ in 0..n {
                t.push_str(&parts[next(parts.len())]);
                if next(3) > 0 {
                    t.push(' ');
                }
            }
            texts.push(t);
        }
        texts
    }

    /// The analyzer of the text fields gives the words of the plain analyzer at the same positions, each with
    /// length 0, and after them an end mark if the last word is too long to index. An empty text is one gap mark.
    #[test]
    fn field_analyzer_words() {
        let texts = sample_texts();
        let (mut marks, mut long_not_last) = (0, 0);
        for t in &texts {
            let plain = words(t);
            let field = field_words(t);
            if t.is_empty() {
                assert_eq!(field, [(0, GAP - 1, GAP_MARK.to_string())]);
                continue;
            }
            // the words of the tokenizer before the long ones are dropped: is the last one too long?
            let mut raw = WordTokenizer::default();
            let mut ts = raw.token_stream(t);
            let (mut last, mut any_long) = (None, false);
            while ts.advance() {
                let long = ts.token().text.len() >= MAX_WORD_BYTES;
                (last, any_long) = (Some((ts.token().position, long)), any_long || long);
            }
            let mut want: Vec<(usize, usize, String)> = plain.into_iter().map(|(p, w)| (p, 0, w)).collect();
            match last {
                Some((p, true)) => {
                    want.push((p, 0, END_MARK.to_string()));
                    marks += 1;
                }
                _ => long_not_last += any_long as u32,
            }
            assert_eq!(field, want, "{t:?}");
        }
        // the samples have both cases often
        assert!(marks >= 100 && long_not_last >= 100, "{marks} texts end with a long word, {long_not_last} have one elsewhere");
        // the cases by hand
        let big = "k".repeat(256);
        assert_eq!(field_words(&format!("a {big}")), [(0, 0, "a".to_string()), (1, 0, END_MARK.to_string())]);
        assert_eq!(field_words(&format!("a {big} b")), [(0, 0, "a".to_string()), (2, 0, "b".to_string())]);
        assert_eq!(field_words(&format!("a {big}?! ")), [(0, 0, "a".to_string()), (1, 0, END_MARK.to_string())]);
        // the word without its escape is kept: it is at the last position, so no mark
        assert_eq!(field_words(&format!("a \\n{}", "k".repeat(255))), [(0, 0, "a".to_string()), (1, 0, "k".repeat(255))]);
        assert_eq!(field_words("?!"), []);
    }

    /// Every (word, document, positions) of an index, for one field.
    fn postings(searcher: &tantivy::Searcher, field: tantivy::schema::Field) -> std::collections::BTreeMap<(String, u32), Vec<u32>> {
        use tantivy::{postings::Postings as _, DocSet as _};
        let mut out = std::collections::BTreeMap::new();
        assert_eq!(searcher.segment_readers().len(), 1);
        let inv = searcher.segment_reader(0).inverted_index(field).unwrap();
        let mut terms = inv.terms().stream().unwrap();
        while terms.advance() {
            let word = String::from_utf8(terms.key().to_vec()).unwrap();
            let mut p = inv.read_postings_from_terminfo(terms.value(), tantivy::schema::IndexRecordOption::WithFreqsAndPositions).unwrap();
            while p.doc() != tantivy::TERMINATED {
                let mut at = Vec::new();
                p.positions(&mut at);
                out.insert((word.clone(), p.doc()), at);
                p.advance();
            }
        }
        out
    }

    fn index_of(tokenizers: &[(&str, TextAnalyzer)]) -> (tantivy::Index, Vec<tantivy::schema::Field>) {
        use tantivy::schema::{IndexRecordOption, Schema, TextFieldIndexing, TextOptions};
        let mut b = Schema::builder();
        let fields = tokenizers
            .iter()
            .map(|(name, _)| b.add_text_field(name, TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer(name).set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions))))
            .collect();
        let index = tantivy::Index::create_in_ram(b.build());
        for (name, a) in tokenizers {
            index.tokenizers().register(name, a.clone());
        }
        (index, fields)
    }

    /// In an index, a text field with ONE value has the words and positions of the plain analyzer (the analyzer
    /// until schema 9), and one thing more: the end mark of a text that ends with a word too long to index.
    /// So the reference copies of the word rules (`tests/model.rs`, `bench/real/convert.mjs`) hold as they are.
    #[test]
    fn one_value_has_the_positions_of_the_plain_analyzer() {
        let (index, fields) = index_of(&[("plain", analyzer()), ("field", field_analyzer())]);
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 50 << 20).unwrap();
        let texts = sample_texts();
        for t in &texts {
            let mut d = tantivy::TantivyDocument::default();
            d.add_text(fields[0], t);
            // as the store does: a text that is empty has no value
            if !t.is_empty() {
                d.add_text(fields[1], t);
            }
            w.add_document(d).unwrap();
        }
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        let plain = postings(&s, fields[0]);
        let mut field = postings(&s, fields[1]);
        assert!(plain.len() > 10_000, "{} entries", plain.len());
        // the end marks: one for each text that ends with a long word, at the position of that word
        let mut marks = 0;
        for (doc, t) in texts.iter().enumerate() {
            let mut raw = WordTokenizer::default();
            let mut ts = raw.token_stream(t);
            let mut last = None;
            while ts.advance() {
                last = Some((ts.token().position as u32, ts.token().text.len() >= MAX_WORD_BYTES));
            }
            let mark = field.remove(&(END_MARK.to_string(), doc as u32));
            match last {
                Some((p, true)) => {
                    assert_eq!(mark, Some(vec![p]), "{t:?}");
                    marks += 1;
                }
                _ => assert_eq!(mark, None, "{t:?}"),
            }
        }
        assert!(marks >= 100, "{marks}");
        assert!(!field.keys().any(|(w, _)| w == GAP_MARK || w == END_MARK));
        assert!(field == plain, "the words or positions of a text with one value differ");
    }

    /// What the marks are for (the build steps after this one): the values of one field of one document follow
    /// each other with no hole, and an empty value is a gap of `GAP` positions.
    #[test]
    fn values_follow_each_other() {
        let (index, fields) = index_of(&[("field", field_analyzer()), ("plain", analyzer())]);
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 50 << 20).unwrap();
        let big = "k".repeat(256);
        // "?!" has no word: Tantivy still starts the next value one position later (a hole of one position)
        let values = ["a b", &format!("c {big}"), &format!("{big}"), "d ", "", "e", "", "", "f g", "?!", "h"];
        let mut d = tantivy::TantivyDocument::default();
        for v in values {
            d.add_text(fields[0], v);
        }
        // the same words as one text: the positions of the first run must be these
        d.add_text(fields[1], format!("a b c {big} {big} d"));
        w.add_document(d).unwrap();
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        let at: Vec<(String, Vec<u32>)> = postings(&s, fields[0]).into_iter().map(|((w, _), p)| (w, p)).collect();
        let g = GAP as u32;
        let want: Vec<(String, Vec<u32>)> =
            [(END_MARK, vec![3, 4]), (GAP_MARK, vec![6, 7 + g, 7 + 2 * g]), ("a", vec![0]), ("b", vec![1]), ("c", vec![2]), ("d", vec![5]), ("e", vec![6 + g]), ("f", vec![7 + 3 * g]), ("g", vec![8 + 3 * g]), ("h", vec![10 + 3 * g])]
                .into_iter()
                .map(|(w, p)| (w.to_string(), p))
                .collect();
        assert_eq!(at, want);
        let one: Vec<(String, Vec<u32>)> = postings(&s, fields[1]).into_iter().map(|((w, _), p)| (w, p)).collect();
        assert_eq!(one, [("a", 0), ("b", 1), ("c", 2), ("d", 5)].map(|(w, p)| (w.to_string(), vec![p])));
    }

    /// `UNICODE_DATA=<UnicodeData.txt> cargo test --release -p magpiedb --lib marks_table -- --ignored`
    /// (the file: https://www.unicode.org/Public/17.0.0/ucd/UnicodeData.txt). Makes `MARKS` again and compares.
    #[test]
    #[ignore]
    fn marks_table() {
        let data = std::fs::read_to_string(std::env::var("UNICODE_DATA").expect("UNICODE_DATA")).unwrap();
        let (mut marks, mut first) = (Vec::new(), None);
        for line in data.lines() {
            let f: Vec<&str> = line.split(';').collect();
            let cp = u32::from_str_radix(f[0], 16).unwrap();
            let from = if f[1].ends_with("Last>") { first.take().unwrap() } else { cp };
            if f[1].ends_with("First>") {
                first = Some(cp);
            } else if f[2].starts_with('M') {
                marks.extend(from..=cp);
            }
        }
        marks.retain(|&c| !matches!(c, 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF) && !char::from_u32(c).unwrap().is_alphanumeric());
        let mut table: Vec<(u32, u32)> = Vec::new();
        for c in marks {
            match table.last_mut() {
                Some((_, hi)) if (*hi + 1..c).all(|g| char::from_u32(g).is_some_and(char::is_alphabetic)) => *hi = c,
                _ => table.push((c, c)),
            }
        }
        assert_eq!(table, MARKS);
    }

    /// `TOKENS_TEXT=<file> cargo test --release -p magpiedb --lib count_tokens -- --ignored --nocapture`
    /// Counts for a text file, one text per line: what the index has to hold.
    #[test]
    #[ignore]
    fn count_tokens() {
        let text = std::fs::read_to_string(std::env::var("TOKENS_TEXT").expect("TOKENS_TEXT")).unwrap();
        let mut a = analyzer();
        // The analyzer alone, 3 passes over the text: a time only on a quiet machine (AGENTS rule 2).
        let mut passes = Vec::new();
        for _ in 0..3 {
            let (start, mut n) = (std::time::Instant::now(), 0u64);
            for line in text.lines() {
                let mut ts = a.token_stream(line);
                while ts.advance() {
                    n += ts.token().text.len() as u64;
                }
            }
            std::hint::black_box(n);
            passes.push(start.elapsed().as_secs_f64());
        }
        passes.sort_by(f64::total_cmp);
        let (mut tokens, mut token_bytes, mut terms) = (0u64, 0u64, std::collections::HashSet::new());
        for line in text.lines() {
            let mut ts = a.token_stream(line);
            while ts.advance() {
                tokens += 1;
                token_bytes += ts.token().text.len() as u64;
                terms.insert(ts.token().text.clone());
            }
        }
        let term_bytes: usize = terms.iter().map(String::len).sum();
        println!(
            "{{\"lines\": {}, \"text_bytes\": {}, \"tokens\": {tokens}, \"token_bytes\": {token_bytes}, \"distinct_terms\": {}, \"distinct_term_bytes\": {term_bytes}, \"analyzer_seconds_median_of_3\": {:.4}}}",
            text.lines().count(), text.len(), terms.len(), passes[1]
        );
    }
}
