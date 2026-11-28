//! The text analyzer for span input, output and error.
//!
//! Words are runs of letters and digits, lowercased. Two changes from Tantivy's default:
//! - Chinese and Japanese characters are one word each. Tantivy's default makes a whole run of them one word,
//!   which is then too long and dropped, so such text cannot be found. With one word per character, a phrase
//!   query finds any exact run of characters.
//! - Words up to 255 bytes are kept (default: 39). Hashes, ids and long identifiers stay searchable.
//!   Longer runs (base64 blobs) are dropped, but they keep their position, so phrases around them still work.

use std::str::CharIndices;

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

#[derive(Clone, Default)]
pub(crate) struct WordTokenizer {
    token: Token,
}

pub(crate) struct WordTokenStream<'a> {
    text: &'a str,
    chars: std::iter::Peekable<CharIndices<'a>>,
    token: &'a mut Token,
}

impl Tokenizer for WordTokenizer {
    type TokenStream<'a> = WordTokenStream<'a>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> WordTokenStream<'a> {
        self.token.reset();
        WordTokenStream { text, chars: text.char_indices().peekable(), token: &mut self.token }
    }
}

impl TokenStream for WordTokenStream<'_> {
    fn advance(&mut self) -> bool {
        self.token.text.clear();
        self.token.position = self.token.position.wrapping_add(1);
        while let Some((from, c)) = self.chars.next() {
            if !c.is_alphanumeric() {
                continue;
            }
            let mut to = from + c.len_utf8();
            if !is_cjk(c) {
                // extend over the following letters and digits, stop before a CJK character
                while let Some(&(i, n)) = self.chars.peek() {
                    if !n.is_alphanumeric() || is_cjk(n) {
                        break;
                    }
                    to = i + n.len_utf8();
                    self.chars.next();
                }
            }
            self.token.offset_from = from;
            self.token.offset_to = to;
            self.token.text.push_str(&self.text[from..to]);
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
}
