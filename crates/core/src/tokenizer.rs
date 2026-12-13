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

use std::cmp::Ordering::{Equal, Greater, Less};

use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, TextAnalyzer, Token, TokenStream, Tokenizer};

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
/// words (line-break class SA in LineBreak.txt), and the Hangul syllables. Their digits are digits as in any script.
pub(crate) fn is_pair(c: char) -> bool {
    match c as u32 {
        0xAC00..=0xD7A3 => true, // Hangul syllables
        0x0E00..=0x0EFF          // Thai, Lao
        | 0x1000..=0x109F        // Myanmar (Burmese, Shan, Mon, Karen)
        | 0x1780..=0x17FF        // Khmer
        | 0x1950..=0x19DF        // Tai Le, New Tai Lue
        | 0x1A20..=0x1AAF        // Tai Tham
        | 0xA9E0..=0xA9FF        // Myanmar extended B
        | 0xAA60..=0xAADF        // Myanmar extended A, Tai Viet
        | 0x11700..=0x1174F => c.is_alphabetic() || is_mark(c), // Ahom
        _ => false,
    }
}

/// A zero width space. Writers of Khmer (and of Burmese and Thai) put it between words to say where a line may
/// break, and not every writer does. It does not end a run of pairs, so text with and without it is the same text.
const ZWSP: char = '\u{200B}';

/// Combining marks that `char::is_alphanumeric` does not count (it counts 1,380 of the 2,543 marks of Unicode 17,
/// those with the property Other_Alphabetic). Ranges of general category Mn, Mc, Me from UnicodeData.txt 17.0.0.
/// Two ranges are one when only letters are between them. Left out on purpose: the variation selectors and the
/// marks for symbols (U+20D0..U+20FF), which follow digits in emoji such as the keycaps.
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

/// A combining mark (or a letter between two of them, see `MARKS`). It continues a word and never starts one.
fn is_mark(c: char) -> bool {
    let c = c as u32;
    c >= MARKS[0].0 && MARKS.binary_search_by(|&(lo, hi)| if hi < c { Less } else if lo > c { Greater } else { Equal }).is_ok()
}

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

impl Tokenizer for WordTokenizer {
    type TokenStream<'a> = WordTokenStream<'a>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> WordTokenStream<'a> {
        self.token.reset();
        WordTokenStream { text, at: 0, token: &mut self.token, slashes: 0, variant: None, paired: false }
    }
}

impl TokenStream for WordTokenStream<'_> {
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
    fn token(&self) -> &Token {
        self.token
    }
    fn token_mut(&mut self) -> &mut Token {
        self.token
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<(usize, String)> {
        let mut a = analyzer();
        let mut ts = a.token_stream(text);
        let mut out = vec![];
        while ts.advance() {
            out.push((ts.token().position, ts.token().text.clone()));
        }
        out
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
