use std::cmp::Ordering;
use std::io;
use std::io::{Read, Write};

use common::*;

use crate::tokenizer::{Token, TokenStream};

/// Struct representing pre-tokenized text
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Eq, PartialEq)]
pub struct PreTokenizedString {
    /// Original text
    pub text: String,
    /// Tokens derived from the text
    pub tokens: Vec<Token>,
}

impl Ord for PreTokenizedString {
    fn cmp(&self, other: &Self) -> Ordering {
        self.text.cmp(&other.text)
    }
}

impl PartialOrd for PreTokenizedString {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl BinarySerializable for PreTokenizedString {
    fn serialize<W: Write + ?Sized>(&self, writer: &mut W) -> io::Result<()> {
        if let Ok(text) = serde_json::to_string(self) {
            <String as BinarySerializable>::serialize(&text, writer)
        } else {
            Err(io::Error::other(
                "Failed to dump PreTokenizedString to json.",
            ))
        }
    }

    fn deserialize<R: Read>(reader: &mut R) -> io::Result<Self> {
        let json_text = <String as BinarySerializable>::deserialize(reader)?;

        if let Ok(value) = serde_json::from_str(&json_text) {
            Ok(value)
        } else {
            Err(io::Error::other(
                "Failed to parse string data as PreTokenizedString.",
            ))
        }
    }
}

/// A change of Magpie: the form that a `CompactDoc` holds in memory. (`BinarySerializable` is the form of the doc store,
/// JSON; the files keep it.) The text, the number of tokens, then each token: four numbers and its text. A number is
/// written seven bits at a time, the low ones first.
impl PreTokenizedString {
    /// The bytes that `write_packed` writes.
    pub fn packed_bytes(&self) -> usize {
        let number = |n: usize| (n | 1).ilog2() as usize / 7 + 1;
        let text = |t: &str| number(t.len()) + t.len();
        let token = |t: &Token| {
            number(t.offset_from)
                + number(t.offset_to)
                + number(t.position)
                + number(t.position_length)
                + text(&t.text)
        };
        text(&self.text) + number(self.tokens.len()) + self.tokens.iter().map(token).sum::<usize>()
    }

    pub(crate) fn write_packed(&self, out: &mut Vec<u8>) {
        fn number(out: &mut Vec<u8>, mut n: usize) {
            while n >= 0x80 {
                out.push(n as u8 | 0x80);
                n >>= 7;
            }
            out.push(n as u8);
        }
        fn text(out: &mut Vec<u8>, t: &str) {
            number(out, t.len());
            out.extend_from_slice(t.as_bytes());
        }
        text(out, &self.text);
        number(out, self.tokens.len());
        for t in &self.tokens {
            for n in [t.offset_from, t.offset_to, t.position, t.position_length] {
                number(out, n);
            }
            text(out, &t.text);
        }
    }

    /// Reads what `write_packed` wrote at the start of `data`.
    pub(crate) fn read_packed(data: &[u8]) -> io::Result<PreTokenizedString> {
        struct In<'a>(&'a [u8]);
        let damaged = || io::Error::new(io::ErrorKind::InvalidData, "tokens that cannot be read");
        impl In<'_> {
            fn number(&mut self) -> Option<usize> {
                let (mut n, mut shift) = (0usize, 0);
                loop {
                    let (&b, rest) = self.0.split_first()?;
                    self.0 = rest;
                    n |= ((b & 0x7f) as usize).checked_shl(shift)?;
                    if b < 0x80 {
                        return Some(n);
                    }
                    shift += 7;
                }
            }
            fn text(&mut self) -> Option<String> {
                let n = self.number()?;
                let (text, rest) = self.0.split_at_checked(n)?;
                self.0 = rest;
                Some(std::str::from_utf8(text).ok()?.to_owned())
            }
            fn token(&mut self) -> Option<Token> {
                Some(Token {
                    offset_from: self.number()?,
                    offset_to: self.number()?,
                    position: self.number()?,
                    position_length: self.number()?,
                    text: self.text()?,
                })
            }
            fn all(&mut self) -> Option<PreTokenizedString> {
                let text = self.text()?;
                let n = self.number()?;
                // A token has five bytes or more.
                let mut tokens = Vec::with_capacity(n.min(self.0.len() / 5));
                for _ in 0..n {
                    tokens.push(self.token()?);
                }
                Some(PreTokenizedString { text, tokens })
            }
        }
        In(data).all().ok_or_else(damaged)
    }
}

/// [`TokenStream`] implementation which wraps [`PreTokenizedString`]
pub struct PreTokenizedStream {
    tokenized_string: PreTokenizedString,
    current_token: i64,
}

impl From<PreTokenizedString> for PreTokenizedStream {
    fn from(s: PreTokenizedString) -> PreTokenizedStream {
        PreTokenizedStream {
            tokenized_string: s,
            current_token: -1,
        }
    }
}

impl TokenStream for PreTokenizedStream {
    fn advance(&mut self) -> bool {
        self.current_token += 1;
        self.current_token < self.tokenized_string.tokens.len() as i64
    }

    fn token(&self) -> &Token {
        assert!(
            self.current_token >= 0,
            "TokenStream not initialized. You should call advance() at least once."
        );
        &self.tokenized_string.tokens[self.current_token as usize]
    }

    fn token_mut(&mut self) -> &mut Token {
        assert!(
            self.current_token >= 0,
            "TokenStream not initialized. You should call advance() at least once."
        );
        &mut self.tokenized_string.tokens[self.current_token as usize]
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn test_tokenized_stream() {
        let tok_text = PreTokenizedString {
            text: String::from("A a"),
            tokens: vec![
                Token {
                    offset_from: 0,
                    offset_to: 1,
                    position: 0,
                    text: String::from("A"),
                    position_length: 1,
                },
                Token {
                    offset_from: 2,
                    offset_to: 3,
                    position: 1,
                    text: String::from("a"),
                    position_length: 1,
                },
            ],
        };

        let mut token_stream = PreTokenizedStream::from(tok_text.clone());

        for expected_token in tok_text.tokens {
            assert!(token_stream.advance());
            assert_eq!(token_stream.token(), &expected_token);
        }
        assert!(!token_stream.advance());
    }

    /// A change of Magpie: the form in memory gives back every token as it was, and says its length before.
    #[test]
    fn test_packed_tokens() {
        let numbers = [0, 1, 127, 128, 16_383, 16_384, u32::MAX as usize, usize::MAX];
        let texts = ["", "a", "wörd", "日本", "\"\\\u{2}", &"x".repeat(300)];
        let tokens = |n: usize| -> Vec<Token> {
            let pick = |i: usize| numbers[i % numbers.len()];
            (0..n)
                .map(|i| Token {
                    offset_from: pick(i),
                    offset_to: pick(i / 3),
                    position: pick(i / 5 + 1),
                    text: texts[i % texts.len()].to_string(),
                    position_length: pick(i / 7 + 2),
                })
                .collect()
        };
        for (n, text) in [(0, ""), (1, "A a"), (200, "日本"), (3000, "")] {
            let x = PreTokenizedString {
                text: text.to_string(),
                tokens: tokens(n),
            };
            let mut bytes = Vec::new();
            x.write_packed(&mut bytes);
            assert_eq!(bytes.len(), x.packed_bytes());
            let whole = bytes.len();
            bytes.extend_from_slice(b"what comes after it");
            assert_eq!(PreTokenizedString::read_packed(&bytes).unwrap(), x);
            for cut in (0..whole).step_by(1 + whole / 100) {
                assert!(PreTokenizedString::read_packed(&bytes[..cut]).is_err());
            }
        }
    }
}
