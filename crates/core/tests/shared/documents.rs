//! "A rebuilt document is the document that the write path makes" (ANU-72 build step 3, change 3a-2;
//! docs/DESIGN-PIECES.md 3.7 and check 5 of 12.1), for `tests/rebuild.rs` and `tests/model.rs`.
//!
//! Two stores got the same writes: one with forced rebuilds (and maybe the cut), and a control store with no
//! rebuild and no cut. For every span the two documents must have the same stored values in the same order, the
//! same value in every column (`trace_num` too) and the same entries in every word list, with counts and
//! positions. Two documents of one span id are compared as a multiset.
//!
//! A document of the first store that still has pieces (it was written with the cut on and not rebuilt) cannot be
//! the control's document value for value: it is compared in its whole form (`whole`): the values of a text and
//! its end bytes as one value, without the columns of pieces and without the end marks of the text fields (a piece
//! that ends with a word too long to index has one, the whole text only at its own end). A document with no field
//! of pieces, so every rebuilt one, is compared as it is.

use magpiedb::testing::IndexedSpan;
use magpiedb::{internals, testing, Store};

const PIECE_COLUMNS: [&str; 6] = ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out"];
const PIECE_STORED: [&str; 4] = ["r_in_end", "r_out_end", "pv_in", "pv_out"];
const PIECE_TERMS: [&str; 5] = ["r_piece", "w_in", "w_out", "x_in", "x_out"];

/// Does the document have a value in a field of pieces, or a text in more than one value?
pub fn has_pieces(d: &IndexedSpan) -> bool {
    let values = |name: &str| d.stored.iter().filter(|(n, _)| n == name).count();
    d.columns.iter().any(|(n, _)| PIECE_COLUMNS.contains(&n.as_str()))
        || d.stored.iter().any(|(n, _)| PIECE_STORED.contains(&n.as_str()))
        || d.terms.iter().any(|t| PIECE_TERMS.contains(&t.0.as_str()))
        || values("input") > 1
        || values("output") > 1
}

/// The text of a stored value that `testing::documents` shows as `Str("..")`, still with the escapes of Rust (they
/// are made character by character, so two such texts one after the other are the text of the two values joined).
fn inner(shown: &str) -> &str {
    shown.strip_prefix("Str(\"").and_then(|s| s.strip_suffix("\")")).unwrap_or_else(|| panic!("a text field holds {shown:?}"))
}

/// The whole form of a document: see the module doc. For a document with no pieces: the document, without the end
/// marks of its text fields.
fn whole(d: &IndexedSpan) -> IndexedSpan {
    let mut out = IndexedSpan { trace_id: d.trace_id.clone(), span_id: d.span_id.clone(), started_at: d.started_at, ..Default::default() };
    let mut at: [Option<usize>; 2] = [None; 2];
    for (name, value) in &d.stored {
        match ["input", "output"].iter().position(|t| name == t || *name == format!("r_{}_end", &t[..t.len() - 3])) {
            Some(which) => match at[which] {
                Some(i) => out.stored[i].1.push_str(inner(value)),
                None => {
                    at[which] = Some(out.stored.len());
                    out.stored.push((["input", "output"][which].to_string(), inner(value).to_string()));
                }
            },
            None if name.starts_with("pv_") => {}
            None => out.stored.push((name.clone(), value.clone())),
        }
    }
    for i in at.into_iter().flatten() {
        out.stored[i].1 = format!("Str(\"{}\")", out.stored[i].1);
    }
    out.columns = d.columns.iter().filter(|(n, _)| !PIECE_COLUMNS.contains(&n.as_str())).cloned().collect();
    let mark = internals::END_MARK.as_bytes();
    out.terms = d.terms.iter().filter(|t| !(["input", "output"].contains(&t.0.as_str()) && t.1 == mark)).cloned().collect();
    out
}

fn without_trace_num(mut d: IndexedSpan) -> IndexedSpan {
    d.columns.retain(|(n, _)| n != "trace_num");
    d
}

fn short(text: &str) -> String {
    if text.len() <= 300 {
        return text.to_string();
    }
    let cut = |at: usize| (0..=at).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    format!("{} .. {} ({} bytes)", &text[..cut(150)], &text[cut(text.len() - 100)..], text.len())
}

/// The first thing that two documents differ in, in few words.
fn first_difference(a: &IndexedSpan, b: &IndexedSpan) -> String {
    fn part<T: PartialEq + std::fmt::Debug>(what: &str, a: &[T], b: &[T]) -> Option<String> {
        let i = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
        (a != b).then(|| format!("{what} ({} and {}), entry {i}: {} | the control: {}", a.len(), b.len(), short(&format!("{:?}", a.get(i))), short(&format!("{:?}", b.get(i)))))
    }
    part("the stored values", &a.stored, &b.stored).or_else(|| part("the columns", &a.columns, &b.columns)).or_else(|| part("the word lists", &a.terms, &b.terms)).unwrap_or_else(|| "nothing".into())
}

/// The span documents of `st` are the documents of `control`: see the module doc. `trace_num`: the trace numbers
/// are compared too (not for two stores with a commit timer: a trace that is deleted and written again keeps its
/// number only when no commit came between the two, so the numbers can differ where the commits do).
///
/// Returns how many documents were compared as they are, and how many in their whole form (they have pieces).
pub fn same_documents(st: &Store, control: &Store, trace_num: bool) -> Result<[usize; 2], String> {
    let list = |s: &Store| -> Result<Vec<(IndexedSpan, IndexedSpan)>, String> {
        let form = |d: &IndexedSpan| if trace_num { whole(d) } else { without_trace_num(whole(d)) };
        let mut v: Vec<(IndexedSpan, IndexedSpan)> = testing::documents(s).map_err(|e| e.to_string())?.into_iter().map(|d| (form(&d), d)).collect();
        v.sort();
        Ok(v)
    };
    let (got, want) = (list(st)?, list(control)?);
    if let Some(d) = want.iter().find(|d| has_pieces(&d.1)) {
        return Err(format!("the control store has a document with pieces: span {:?} of trace {:?}", d.1.span_id, d.1.trace_id));
    }
    let key = |d: &IndexedSpan| (d.trace_id.clone(), d.span_id.clone(), d.started_at);
    let (keys_got, keys_want): (Vec<_>, Vec<_>) = (got.iter().map(|d| key(&d.1)).collect(), want.iter().map(|d| key(&d.1)).collect());
    if keys_got != keys_want {
        let i = keys_got.iter().zip(&keys_want).position(|(x, y)| x != y).unwrap_or(keys_got.len().min(keys_want.len()));
        return Err(format!("the store has {} span documents, the control {}; the first that differs (trace, span, start): {:?} | the control: {:?}", got.len(), want.len(), keys_got.get(i), keys_want.get(i)));
    }
    let mut compared = [0; 2];
    for ((whole_got, got), (whole_want, want)) in got.iter().zip(&want) {
        let name = format!("span {:?} of trace {:?} (start {})", got.span_id, got.trace_id, got.started_at);
        // A document with a pointer (change 3b-2): its texts are compared whole (`testing::documents` put them
        // together from their owners); its words of `input` and `output` in the index are those of its own pieces,
        // so they are left out on both sides (the invariants and the answers of the searches hold them).
        let own_words_only = |d: &IndexedSpan| IndexedSpan { terms: d.terms.iter().filter(|t| t.0 != "input" && t.0 != "output" && !PIECE_TERMS.contains(&t.0.as_str())).cloned().collect(), pointed: false, ..d.clone() };
        let (whole_got, whole_want) = match got.pointed {
            true => (&own_words_only(whole_got), &own_words_only(whole_want)),
            false => (whole_got, whole_want),
        };
        if whole_got != whole_want {
            return Err(format!("the document of {name} is not the control's, in its whole form (pieces: {}): {}", has_pieces(got), first_difference(whole_got, whole_want)));
        }
        if has_pieces(got) {
            compared[1] += 1;
        } else {
            compared[0] += 1;
            let (a, b) = if trace_num { (got.clone(), want.clone()) } else { (without_trace_num(got.clone()), without_trace_num(want.clone())) };
            if a != b {
                return Err(format!("the document of {name} has no pieces and is not the control's: {}", first_difference(&a, &b)));
            }
        }
    }
    Ok(compared)
}
