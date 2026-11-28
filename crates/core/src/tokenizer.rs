//! The text analyzer for span input, output and error.
//!
//! Words are runs of letters and digits, lowercased. Two changes from Tantivy's default:
//! - Chinese and Japanese characters are one word each. Tantivy's default makes a whole run of them one word,
//!   which is then too long and dropped, so such text cannot be found. With one word per character, a phrase
//!   query finds any exact run of characters.
//! - Words up to 255 bytes are kept (default: 39). Hashes, ids and long identifiers stay searchable.
//!   Longer runs (base64 blobs) are dropped, but they keep their position, so phrases around them still work.
//! - Text that holds JSON has escapes like `\nRefund`: the `n` belongs to the escape, not to the word. A word
//!   right after a backslash that starts an escape (`\b \f \n \r \t \uXXXX`) is indexed twice at the same
//!   position: as written (`nrefund`) and without the escape (`refund`). Two backslashes are a written backslash,
//!   not an escape.

use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, TextAnalyzer, Token, TokenStream, Tokenizer};

pub(crate) const NAME: &str = "magpie";
/// Words of this many bytes or more are not indexed.
pub(crate) const MAX_WORD_BYTES: usize = 256;

pub(crate) fn analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(WordTokenizer::default()).filter(RemoveLongFilter::limit(MAX_WORD_BYTES)).filter(LowerCaser).build()
}

/// Han, Hiragana, Katakana: scripts written without spaces between words.
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF      // Hiragana, Katakana
        | 0x3400..=0x4DBF    // CJK extension A
        | 0x4E00..=0x9FFF    // CJK unified
        | 0xF900..=0xFAFF    // CJK compatibility
        | 0x20000..=0x2FA1F) // CJK extensions B and later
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

#[derive(Clone, Default)]
pub(crate) struct WordTokenizer {
    token: Token,
}

pub(crate) struct WordTokenStream<'a> {
    text: &'a str,
    /// Byte offset of the next character to read.
    at: usize,
    token: &'a mut Token,
    /// Backslashes right before the next character. Odd: the character is escaped.
    slashes: usize,
    /// The next token, at the same position: the last word without its escape letters.
    variant: Option<(usize, usize)>,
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
        WordTokenStream { text, at: 0, token: &mut self.token, slashes: 0, variant: None }
    }
}

impl TokenStream for WordTokenStream<'_> {
    fn advance(&mut self) -> bool {
        self.token.text.clear();
        if let Some((from, to)) = self.variant.take() {
            // same position as the word before
            (self.token.offset_from, self.token.offset_to) = (from, to);
            self.token.text.push_str(&self.text[from..to]);
            return true;
        }
        self.token.position = self.token.position.wrapping_add(1);
        let (text, end) = (self.text, self.text.len());
        while self.at < end {
            let from = self.at;
            let (c, len) = char_at(text, from);
            self.at += len;
            if !c.is_alphanumeric() {
                self.slashes = if c == '\\' { self.slashes + 1 } else { 0 };
                continue;
            }
            let escaped = std::mem::take(&mut self.slashes) % 2 == 1;
            if !is_cjk(c) {
                // extend over the following letters and digits, stop before a CJK character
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
                    if !n.is_alphanumeric() || is_cjk(n) {
                        break;
                    }
                    self.at += len;
                }
            }
            let to = self.at;
            self.token.offset_from = from;
            self.token.offset_to = to;
            self.token.text.push_str(&self.text[from..to]);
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
}
