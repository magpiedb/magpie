//! A writer of span documents laid out by hand, with pointers to the pieces of other spans (ANU-72 build step 3,
//! change 3b-1; docs/DESIGN-PIECES.md 1.1, 2.1, 5.3). FOR TESTS ONLY: it is in a build with the test feature
//! `test-pieces-by-hand` (the tests of this crate turn it on) and in the unit tests, never in a release
//! (`.github/release-check.sh` refuses a library with its mark, `testing::BY_HAND_MARK`). The writer of pointers
//! is change 3b-2; until then this is the only way a document gets a pointer.
//!
//! A test gives the layout of a text (`testing::BY_HAND`) before it writes the span: the pieces of the text in
//! order, each own or a pointer to a piece number, and the number of the first own piece. The span goes through
//! the write path as any span (the log record, the facts, the summary hold the whole span); only its document is
//! laid out here, from the document that `Fields::to_doc` made with no cut. The test chooses the numbers: a pointer
//! names a number that another span (or this one) owns, and the bytes of the pointer piece must be the bytes of
//! that piece (a read puts the owner's bytes there). The rest of the text after the last piece is its end bytes.
//!
//! What the document gets for a text with a layout (the format of 2.1):
//! - `input` / `output`: one value for each own piece, in order, and an empty value (a gap) between two runs of own
//!   pieces with pointers between them;
//! - `p_in`: the own numbers, `first` on, as runs; `r_in`: the recipe, as runs, only when the text has a pointer;
//!   `o_in`: for each own piece the count of words of the own text up to its end (with `tokenizer::GAP` for each
//!   gap) `<< 1 | gap` (the words of the plain analyzer: no reader of change 3b-1 reads `o_in`);
//! - `r_piece`: each pointer number once; `w_in`: the words of the pointer pieces that the own pieces do not have;
//! - `x_in`: a stitch at every seam (two pieces that follow each other and are not two own pieces of one run): the
//!   words of the 8 positions before it and the 8 after it, the first word after the seam at `slot * 32 + 16`, slot
//!   `n - 1 - i` for the seam before piece i of n;
//! - `pv_in`: the first 200 characters of the text when a pointer piece starts inside them (5.3; characters, not
//!   bytes); `r_in_end`: the end bytes.

use std::collections::BTreeSet;

use tantivy::tokenizer::{PreTokenizedString, Token};
use tantivy::TantivyDocument;

use crate::span::Fields;
use crate::trace::KEPT_PREVIEW_CHARS;
use crate::{cut, tokenizer};

/// How one text of a span is laid out: its pieces in the order of the text; the bytes after the last one are its
/// end bytes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HandText {
    /// The number of the first own piece: the own pieces take the numbers from here on, in their order.
    pub first: u64,
    pub pieces: Vec<HandPiece>,
}

/// A piece of a text laid out by hand: its bytes, and whose it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HandPiece {
    /// A piece of the span's own, with this many bytes.
    Own(usize),
    /// A pointer to the piece with this number, of this many bytes.
    Pointer(u64, usize),
}

/// The words of a text with the plain analyzer: (first byte, end byte, position, word).
fn words(text: &str) -> Vec<(usize, usize, usize, String)> {
    let mut a = tokenizer::analyzer();
    let mut s = a.token_stream(text);
    let mut out = Vec::new();
    while s.advance() {
        let t = s.token();
        out.push((t.offset_from, t.offset_to, t.position, t.text.clone()));
    }
    out
}

/// The document of a span with its texts laid out by hand: `d` is the document that `to_doc` made with no cut
/// (each text one value), `texts` its input and output. Returns the document and the number after the largest own
/// number of the layout (the writer's counter moves to it, so that no later piece takes one of these numbers).
pub(crate) fn lay_out(fs: &Fields, d: TantivyDocument, texts: &[String; 2], layout: &[Option<HandText>; 2]) -> crate::Result<(TantivyDocument, u64)> {
    let bad = |what: String| crate::Error::Io(std::io::Error::other(format!("testing::BY_HAND: {what}")));
    let mut next = 0;
    // The values of each laid out text, its end bytes, and the fields of pieces.
    let mut values: [Option<(Vec<String>, String)>; 2] = [None, None];
    let mut rest = TantivyDocument::default();
    for (which, lay) in layout.iter().enumerate() {
        let Some(lay) = lay else { continue };
        let text = &texts[which];
        let words = words(text);
        let (mut at, mut own, mut vals, mut recipe, mut pointers) = (0usize, 0u64, Vec::new(), Vec::new(), BTreeSet::new());
        let (mut o, mut own_words, mut pointer_words, mut starts) = (Vec::<u64>::new(), BTreeSet::new(), BTreeSet::new(), Vec::new());
        let (mut prev_own, mut had_own, mut position) = (false, false, 0u64);
        let mut pv_needed = false;
        for piece in &lay.pieces {
            let (len, number, is_own) = match *piece {
                HandPiece::Own(len) => (len, lay.first + own, true),
                HandPiece::Pointer(n, len) => (len, n, false),
            };
            let end = at + len;
            if len == 0 || end > text.len() || !text.is_char_boundary(at) || !text.is_char_boundary(end) {
                return Err(bad(format!("piece {piece:?} at byte {at} does not fit the text of {} bytes", text.len())));
            }
            let inside: Vec<&String> = words.iter().filter(|w| w.0 >= at && w.1 <= end).map(|w| &w.3).collect();
            if is_own {
                if had_own && !prev_own {
                    // a gap between two runs of own pieces: an empty value, and the gap flag on the piece before
                    vals.push(String::new());
                    if let Some(last) = o.last_mut() {
                        *last |= 1;
                    }
                    position += tokenizer::GAP as u64;
                }
                vals.push(text[at..end].to_string());
                position += inside.len() as u64;
                o.push(position << 1);
                own_words.extend(inside.into_iter().cloned());
                own += 1;
                (prev_own, had_own) = (true, true);
            } else {
                pointers.insert(number);
                pointer_words.extend(inside.into_iter().cloned());
                pv_needed |= text[..at].chars().count() < KEPT_PREVIEW_CHARS;
                prev_own = false;
            }
            starts.push((at, is_own));
            recipe.push(number);
            at = end;
        }
        next = next.max(lay.first + own);
        for run in cut::runs(lay.first..lay.first + own) {
            rest.add_u64(fs.p[which], run);
        }
        o.iter().for_each(|v| rest.add_u64(fs.o[which], *v));
        if !pointers.is_empty() {
            // the recipe as runs: the numbers that follow each other, cut at 256 (`cut::runs`)
            let mut i = 0;
            while i < recipe.len() {
                let mut j = i + 1;
                while j < recipe.len() && recipe[j] == recipe[j - 1] + 1 {
                    j += 1;
                }
                cut::runs(recipe[i]..recipe[j - 1] + 1).for_each(|run| rest.add_u64(fs.r[which], run));
                i = j;
            }
        }
        // `r_piece` takes each number once, for both texts (a set of terms).
        for n in &pointers {
            rest.add_u64(fs.r_piece, *n);
        }
        let w: Vec<&String> = pointer_words.iter().filter(|w| !own_words.contains(*w)).collect();
        if !w.is_empty() {
            rest.add_text(fs.w[which], w.iter().map(|w| w.as_str()).collect::<Vec<_>>().join(" "));
        }
        // A stitch at every seam: not between two own pieces of one run (their numbers follow each other).
        let n = starts.len();
        let mut tokens = Vec::new();
        for i in 1..n {
            if starts[i - 1].1 && starts[i].1 {
                continue;
            }
            let Some(q) = words.iter().find(|w| w.0 >= starts[i].0).map(|w| w.2) else { continue };
            let slot = (n - 1 - i) * cut::SLOT_POSITIONS as usize;
            for w in words.iter().filter(|w| w.2 + 8 >= q && w.2 < q + 8) {
                tokens.push(Token { offset_from: 0, offset_to: 0, position: slot + 16 + w.2 - q, text: w.3.clone(), position_length: 1 });
            }
        }
        if !tokens.is_empty() {
            tokens.sort_by_key(|t| t.position);
            rest.add_pre_tokenized_text(fs.x[which], PreTokenizedString { text: String::new(), tokens });
        }
        if pv_needed {
            rest.add_text(fs.pv[which], text.chars().take(KEPT_PREVIEW_CHARS).collect::<String>());
        }
        values[which] = Some((vals, text[at..].to_string()));
    }
    // The values of `to_doc` in their order, a laid out text in the place of its one value (the parent id stays
    // before the texts: `export::ParentOf`), then the fields of pieces that are not stored, and the previews.
    let mut out = TantivyDocument::default();
    for (field, value) in d.field_values() {
        match (0..2).find(|&i| field == [fs.input, fs.output][i]).and_then(|i| values[i].take().map(|v| (i, v))) {
            Some((which, (vals, end))) => {
                vals.iter().for_each(|v| out.add_text(field, v));
                if !end.is_empty() {
                    out.add_text(fs.r_end[which], end);
                }
            }
            None if (0..2).any(|i| field == [fs.input, fs.output][i] && layout[i].is_some()) => {}
            None => out.add_field_value(field, value),
        }
    }
    for (field, value) in rest.field_values() {
        out.add_field_value(field, value);
    }
    if values.iter().any(Option::is_some) {
        return Err(bad("a laid out text is empty: a span with an empty text has no value for it".into()));
    }
    Ok((out, next))
}
