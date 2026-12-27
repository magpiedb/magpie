//! The rules of the engine: how a text of a question becomes parts (`Store::build`, query.rs), and its matcher.
use crate::contains::closed;
use crate::{Error, Result};
use magpiedb::Text;
use std::collections::HashMap;
use std::sync::Arc;

/// The byte account of the engine's scan is not a part of this prototype: every reservation is granted.
pub struct Workspace;
pub struct Lease;
impl Workspace { fn lease(&self, _: usize) -> Option<Lease> { Some(Lease) } }
fn no_room(_: &str, _: usize, _: &Workspace) -> Error { unreachable!() }

include!(concat!(env!("OUT_DIR"), "/matcher.rs"));

pub fn matcher(n: &Needs) -> Matcher { Matcher::new(n, &Arc::new(Workspace)).expect("granted") }
impl Needs {
    pub fn list(&self) -> &[Need] { &self.all }
    pub fn span(&self) -> usize { self.span as usize }
}

pub struct Part { pub needs: Needs }

/// `query.rs` `MAX_PHRASE_POSITIONS`.
const MAX_PHRASE_POSITIONS: usize = 1 << 12;

/// The parts of a text, each a phrase of its own that a row must have in its input or in its output; the refusals of
/// `Store::build`, in its order.
pub fn parse(text: &Text) -> Result<Vec<Part>> {
    let (between, inside): (Vec<&str>, Option<bool>) = match text {
        Text::Words(t) => (t.split_whitespace().collect(), None),
        Text::Phrase(t) => (vec![t], None),
        Text::Contains(t) => (vec![t], Some(true)),
        Text::Prefix(t) => (vec![t], Some(false)),
    };
    let mut parts = vec![];
    for part in between {
        let words = tokenize(part);
        let positions = words.last().map_or(0, |last| last.0 - words[0].0 + 1);
        if positions >= MAX_PHRASE_POSITIONS { return Err(Error::InvalidQuery("a phrase of too many positions".into())) }
        if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP) { return Err(Error::InvalidQuery("too many long words in a phrase".into())) }
        if !words.is_empty() { parts.push(Part { needs: Needs::new(needs_of(&words, inside)) }) }
    }
    if parts.is_empty() { return Err(Error::InvalidQuery("no searchable words".into())) }
    Ok(parts)
}

/// `query.rs` `tokenize`: the plain analyzer.
pub fn tokenize(text: &str) -> Vec<(usize, String)> {
    use tantivy::tokenizer::TokenStream;
    let mut a = magpiedb::internals::analyzer();
    let mut ts = a.token_stream(text);
    let mut out = vec![];
    while ts.advance() { out.push((ts.token().position, ts.token().text.clone())) }
    out
}

/// The words of a text (position, word), and the positions it takes, also those of words too long to index.
pub fn words(text: &str, room: &mut [String; 2], mut f: impl FnMut(usize, &str)) -> usize {
    crate::tokenizer::each_word::<()>(text, room, |p, w| { f(p, std::str::from_utf8(w).expect("a word is UTF-8")); Ok(()) }).unwrap();
    crate::tokenizer::Words::new(text).last().map_or(0, |w| w.position + 1)
}
/// A sign after which the tokenizer is in its start state, whatever comes next (scan_stream.rs, "PLAIN SIGN").
#[inline]
pub fn plain(b: u8) -> bool { b < 0x80 && !b.is_ascii_alphanumeric() && b != b'\\' }

/// The engine's own lines (query.rs): the parts of a text, and what it refuses.
mod engine {
    use super::*;
    include!(concat!(env!("OUT_DIR"), "/parts.rs"));
}
/// `parse` against the engine's lines, with no store: the same parts, the same refusals. The texts are at the borders:
/// around 4,096 positions, around 64 words too long to index in a row, both kinds of white space, escapes.
pub fn same(seed: u64, n: u64) -> crate::util::Res<()> {
    let r = &mut crate::synth::Rng(seed);
    let v = crate::synth::vocabulary(r);
    let long = "q".repeat(300);
    let mut sum = [0u64; 5]; // equal, refused: positions, long words, no word; parts
    for i in 0..n {
        let mut t = String::new();
        match i % 6 {
            0 => { let n = r.below(40); t = crate::synth::text(r, &v, n, 8) }
            1 => { let n = 4090 + r.below(12); t = vec!["a b", "x"][r.below(2)].split(' ').cycle().take(n).collect::<Vec<_>>().join([" ", "-", "\n"][r.below(3)]) }
            2 => { let n = 60 + r.below(9); t = format!("one {} two", vec![long.as_str(); n].join(" ")) }
            3 => { let (a, b) = (r.below(4), r.below(4)); t = format!("{}{}{}", "\\n".repeat(a), ["", " ", "\u{A0}", "\u{3000}", "\u{200B}", "."][r.below(6)], "\\u00e9 ".repeat(b)) }
            4 => { let n = 4000 + r.below(150); t.push_str("a "); for _ in 0..n { t += if r.one_in(40) { &long } else { r.pick(&v) }; t.push(' ') } }
            _ => { let n = r.below(3); for _ in 0..n { t += r.pick(&v); t += r.pick(&crate::synth::BETWEEN) } }
        }
        let t = match r.below(4) { 0 => Text::Words(t), 1 => Text::Phrase(t), 2 => Text::Contains(t), _ => Text::Prefix(t) };
        let theirs = engine::parts(&t).and_then(|p| if p.0.is_empty() { Err(Error::InvalidQuery("has no searchable words".into())) } else { Ok(p) });
        match (parse(&t), theirs) {
            (Ok(a), Ok((b, inside))) => {
                let b: Vec<Vec<Need>> = b.iter().map(|w| Needs::new(needs_of(w, inside)).all).collect();
                if a.len() != b.len() || a.iter().zip(&b).any(|(a, b)| a.needs.all != *b) { return crate::util::bad(format!("text {i} has other parts")) }
                sum[0] += 1;
                sum[4] += b.len() as u64;
            }
            (Err(a), Err(b)) => {
                let kind = |e: &Error| { let e = e.to_string(); if e.contains("positions") { 1 } else if e.contains("too long to index") || e.contains("too many long words") { 2 } else { 3 } };
                if kind(&a) != kind(&b) { return crate::util::bad(format!("text {i} is refused for another reason")) }
                sum[kind(&a)] += 1;
            }
            (a, _) => return crate::util::bad(format!("text {i} is refused only by {}", if a.is_err() { "this program" } else { "the engine" })),
        }
    }
    println!("{}", serde_json::json!({"texts": n, "same_parts": sum[0], "parts": sum[4], "refused_by_both_for_positions": sum[1], "for_long_words": sum[2], "for_no_word": sum[3]}));
    Ok(())
}
