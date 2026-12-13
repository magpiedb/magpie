use super::{Token, TokenStream, Tokenizer};

/// Tokenize the text by splitting on whitespaces.
#[derive(Clone, Default)]
pub struct WhitespaceTokenizer {
    token: Token,
}

pub struct WhitespaceTokenStream<'a> {
    text: &'a str,
    /// Where the next token is looked for. A change of Magpie: bytes are read, not characters. A whitespace is one ASCII
    /// byte, and no byte of another character is an ASCII byte.
    at: usize,
    token: &'a mut Token,
}

impl Tokenizer for WhitespaceTokenizer {
    type TokenStream<'a> = WhitespaceTokenStream<'a>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> WhitespaceTokenStream<'a> {
        self.token.reset();
        WhitespaceTokenStream {
            text,
            at: 0,
            token: &mut self.token,
        }
    }
}

/// How many bytes come before the first ASCII whitespace. Eight bytes at a time are looked at: the lowest one under 0x21
/// is a whitespace, or one of the few other signs that small (then bytes are looked at one by one).
fn token_len(bytes: &[u8]) -> usize {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    let mut at = 0;
    while let Some(eight) = bytes[at..].first_chunk::<8>() {
        let x = u64::from_le_bytes(*eight);
        let small = x.wrapping_sub(ONES * 0x21) & !x & (ONES << 7);
        if small != 0 {
            at += small.trailing_zeros() as usize / 8;
            if bytes[at].is_ascii_whitespace() {
                return at;
            }
            break;
        }
        at += 8;
    }
    let rest = &bytes[at..];
    at + rest
        .iter()
        .position(|b| b.is_ascii_whitespace())
        .unwrap_or(rest.len())
}

impl TokenStream for WhitespaceTokenStream<'_> {
    fn advance(&mut self) -> bool {
        self.token.text.clear();
        self.token.position = self.token.position.wrapping_add(1);
        let bytes = self.text.as_bytes();
        let rest = &bytes[self.at..];
        let Some(skip) = rest.iter().position(|b| !b.is_ascii_whitespace()) else {
            self.at = bytes.len();
            return false;
        };
        let len = token_len(&rest[skip..]);
        let offset_from = self.at + skip;
        let offset_to = offset_from + len;
        self.at = offset_to;
        self.token.offset_from = offset_from;
        self.token.offset_to = offset_to;
        self.token.text.push_str(&self.text[offset_from..offset_to]);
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
    use crate::tokenizer::tests::assert_token;
    use crate::tokenizer::{TextAnalyzer, Token, WhitespaceTokenizer};

    #[test]
    fn test_whitespace_tokenizer() {
        let tokens = token_stream_helper("Hello, happy tax payer!");
        assert_eq!(tokens.len(), 4);
        assert_token(&tokens[0], 0, "Hello,", 0, 6);
        assert_token(&tokens[1], 1, "happy", 7, 12);
        assert_token(&tokens[2], 2, "tax", 13, 16);
        assert_token(&tokens[3], 3, "payer!", 17, 23);
    }

    /// A change of Magpie: the tokens are those of a split at each ASCII whitespace, with every kind of character.
    #[test]
    fn test_whitespace_tokenizer_is_a_split() {
        let parts = [
            " ", "\t", "\n", "\u{c}", "\r", "\u{b}", "\u{a0}", "\u{2003}", "a", "wörd", "日本", "!", "", "\0",
            "\u{1f}", "word", "fourteen", "seventeen-letters",
        ];
        let mut x = 7u64;
        for _ in 0..2000 {
            let mut text = String::new();
            for _ in 0..x % 12 {
                x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
                text.push_str(parts[(x >> 33) as usize % parts.len()]);
            }
            x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            x ^= x >> 33;
            let tokens = token_stream_helper(&text);
            let words: Vec<&str> = text.split(|c: char| c.is_ascii_whitespace()).filter(|w| !w.is_empty()).collect();
            assert_eq!(tokens.len(), words.len(), "{text:?}");
            let mut at = 0;
            for (i, (t, word)) in tokens.iter().zip(words).enumerate() {
                assert_eq!((t.text.as_str(), t.position), (word, i), "{text:?}");
                at += text[at..].find(word).unwrap();
                assert_eq!((t.offset_from, t.offset_to), (at, at + word.len()), "{text:?}");
                at += word.len();
            }
        }
    }

    fn token_stream_helper(text: &str) -> Vec<Token> {
        let mut a = TextAnalyzer::from(WhitespaceTokenizer::default());
        let mut token_stream = a.token_stream(text);
        let mut tokens: Vec<Token> = vec![];
        let mut add_token = |token: &Token| {
            tokens.push(token.clone());
        };
        token_stream.process(&mut add_token);
        tokens
    }
}
