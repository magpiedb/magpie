// The three invariants of pieces (docs/DESIGN-PIECES.md 1.5, check 2 of 12.1), and the form of the fields of pieces,
// on what the INDEX says (`testing::pieces_of`: columns, word lists, stored documents), never on the memory of the
// writer. Not a test file of its own: `tests/pointers.rs` and `tests/model.rs` take it by `#[path]`.
//
// After every commit, for every live span E:
// - I1, pieces: each number of a recipe of E has exactly one live document that owns it, of E's trace and hour;
// - I2, words: for each text field of E, W holds exactly the words of E's pointer pieces of that field that E's own
//   text of that field does not have;
// - I3, seams: for each two pieces (x, y) that follow each other in a recipe of E, they are a glued pair in a live
//   document (two own pieces next to each other, no gap between them), or E's own document has the stitch of that
//   seam (its slot `n - 1 - i`), when a word of the stitch's positions is there.
// And the form: a recipe only for a text with a pointer (2.2); the own numbers follow each other; the values are the
// own pieces in the order of the recipe with an empty value (a gap) between two runs of own pieces; `r_piece` is the
// set of the pieces of the recipes that are not own once (a piece of the span's own a second time too); a stored
// preview exactly when a piece that is not own starts inside the first 200 characters, and then it is those 200.

use std::collections::{BTreeSet, HashMap};

use magpiedb::testing::SpanPieces;
use magpiedb::{internals, testing, Store, KEPT_PREVIEW_CHARS};

/// What one check saw: [spans, texts with a pointer, pointer pieces, seams, stitches, glued pairs, stored previews,
/// texts with a pointer and an empty W, texts of pointers only, two pointer pieces next to each other with two
/// owners].
pub type Seen = [usize; 10];

fn words(text: &str) -> Vec<(u32, String)> {
    let mut a = internals::analyzer();
    let mut s = a.token_stream(text);
    let mut out = Vec::new();
    while s.advance() {
        let t = s.token();
        out.push((t.position as u32, t.text.clone()));
    }
    out
}

/// The positions of the words of a text before the filters (a word too long to index has one): (position, first
/// byte) of each, as the cutter sees them.
fn raw(text: &str) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    internals::Cutter::new(internals::TARGET).words(text, &mut out);
    out.into_iter().map(|t| (t.pos, t.from)).collect()
}

pub fn check(st: &Store) -> Result<Seen, String> {
    let spans: Vec<SpanPieces> = testing::pieces_of(st).map_err(|e| e.to_string())?;
    let hour = |at: i64| at.div_euclid(3_600_000);
    // (trace, hour, number) -> (the text of the piece, how many live documents own it, the span id of the last).
    let mut owner: HashMap<(String, i64, u64), (String, usize, String)> = HashMap::new();
    // (trace, hour, number) -> the next number is glued to it: the next own piece of the same text, no gap between.
    let mut glued: BTreeSet<(String, i64, u64)> = BTreeSet::new();
    for sp in &spans {
        for t in &sp.texts {
            if t.own.is_empty() && !t.has_recipe {
                // A text written whole (one value) or a text of pointers only: nothing of its own.
                if t.values.len() > 1 || !t.ends.is_empty() {
                    return Err(format!("span {:?} of trace {:?}: a text with no own piece has {} values and {} ends", sp.span_id, sp.trace_id, t.values.len(), t.ends.len()));
                }
                continue;
            }
            if t.own.len() != t.own_texts.len() || t.ends.len() != t.own.len() {
                return Err(format!("span {:?} of trace {:?}: {} own numbers, {} own values, {} ends", sp.span_id, sp.trace_id, t.own.len(), t.own_texts.len(), t.ends.len()));
            }
            for (k, n) in t.own.iter().enumerate() {
                let e = owner.entry((sp.trace_id.clone(), hour(sp.started_at), *n)).or_insert((t.own_texts[k].clone(), 0, String::new()));
                (e.1, e.2) = (e.1 + 1, sp.span_id.clone());
                if k + 1 < t.own.len() && !t.ends[k].1 {
                    glued.insert((sp.trace_id.clone(), hour(sp.started_at), *n));
                }
            }
            if t.own.windows(2).any(|w| w[1] != w[0] + 1) {
                return Err(format!("span {:?} of trace {:?}: own numbers that do not follow each other: {:?}", sp.span_id, sp.trace_id, t.own));
            }
        }
    }
    let mut seen: Seen = [0; 10];
    for sp in &spans {
        seen[0] += 1;
        let at = |w: &str| format!("span {:?} of trace {:?} (start {}), {w}", sp.span_id, sp.trace_id, sp.started_at);
        let mut pointers: BTreeSet<u64> = BTreeSet::new();
        for (which, t) in sp.texts.iter().enumerate() {
            let field = ["input", "output"][which];
            let own: BTreeSet<u64> = t.own.iter().copied().collect();
            // A number of the span's own that is in the recipe a second time, or in the other text: a pointer to the
            // span itself.
            let mut once = BTreeSet::new();
            let not_own: Vec<bool> = t.recipe.iter().map(|n| !own.contains(n) || !once.insert(*n)).collect();
            let has_pointer = not_own.iter().any(|x| *x);
            if t.has_recipe != has_pointer {
                return Err(at(&format!("{field}: a recipe {} and a pointer {}", t.has_recipe, has_pointer)));
            }
            if t.recipe.is_empty() {
                if t.preview.is_some() || !t.words.is_empty() || !t.stitches.is_empty() || !t.end.is_empty() {
                    return Err(at(&format!("{field}: a text with no piece has a preview, words or stitches")));
                }
                continue;
            }
            seen[1] += has_pointer as usize;
            // I1, and the text of each piece of the recipe.
            let mut texts: Vec<&str> = Vec::with_capacity(t.recipe.len());
            let mut owners: Vec<&str> = Vec::with_capacity(t.recipe.len());
            for (i, n) in t.recipe.iter().enumerate() {
                match owner.get(&(sp.trace_id.clone(), hour(sp.started_at), *n)) {
                    Some((text, 1, id)) => {
                        texts.push(text);
                        owners.push(id);
                    }
                    Some((_, k, _)) => return Err(at(&format!("{field}: I1: piece {n} has {k} live owners in its trace and hour"))),
                    None => return Err(at(&format!("{field}: I1: piece {n} (place {i}) has no live owner in its trace and hour"))),
                }
                if not_own[i] {
                    pointers.insert(*n);
                    seen[2] += 1;
                }
            }
            // The values: the own pieces in the order of the recipe, a gap between two runs of own pieces.
            let mut values = Vec::new();
            let (mut last, mut k) = (None::<usize>, 0);
            for i in 0..t.recipe.len() {
                if not_own[i] {
                    continue;
                }
                if last.is_some_and(|l| l + 1 != i) {
                    values.push(0);
                }
                values.push(t.own_texts.get(k).map_or(usize::MAX, String::len));
                (last, k) = (Some(i), k + 1);
            }
            if values != t.values {
                return Err(at(&format!("{field}: values {:?}, the recipe says {values:?} (a gap between two runs of own pieces)", t.values)));
            }
            // I2.
            let (mut own_words, mut pointer_words) = (BTreeSet::new(), BTreeSet::new());
            for (i, piece) in texts.iter().enumerate() {
                let set = if not_own[i] { &mut pointer_words } else { &mut own_words };
                set.extend(words(piece).into_iter().map(|w| w.1));
            }
            let want: Vec<String> = pointer_words.difference(&own_words).cloned().collect();
            let mut got = t.words.clone();
            got.dedup();
            seen[7] += (has_pointer && want.is_empty()) as usize;
            seen[8] += (has_pointer && t.own.is_empty()) as usize;
            seen[9] += (1..t.recipe.len()).filter(|i| not_own[i - 1] && not_own[*i] && owners[i - 1] != owners[*i]).count();
            if got != want {
                return Err(at(&format!("{field}: I2: W has {} words, the pointer pieces give {} ({:?} .. / {:?} ..)", got.len(), want.len(), &got[..got.len().min(3)], &want[..want.len().min(3)])));
            }
            // I3, on the whole text that the recipe gives.
            let whole: String = texts.concat() + &t.end;
            let (raw, words) = (raw(&whole), words(&whole));
            let mut starts = vec![0usize];
            for piece in &texts {
                starts.push(starts.last().unwrap() + piece.len());
            }
            let positions = raw.last().map_or(0, |w| w.0 + 1);
            let first_pos = |i: usize| raw.iter().find(|w| w.1 as usize >= starts[i]).map_or(positions, |w| w.0);
            let n = t.recipe.len();
            for i in 1..n {
                let (x, y) = (t.recipe[i - 1], t.recipe[i]);
                if y == x + 1 && glued.contains(&(sp.trace_id.clone(), hour(sp.started_at), x)) {
                    seen[5] += 1;
                    continue;
                }
                seen[3] += 1;
                let p = first_pos(i);
                let (lo, hi) = (p.saturating_sub(8).max(first_pos(i - 1)), (p + 8).min(if i + 1 < n { first_pos(i + 1) } else { u32::MAX }));
                let word = words.iter().any(|w| w.0 >= lo && w.0 < hi);
                let slot = (n - 1 - i) as u32;
                if word && !t.stitches.contains(&slot) {
                    return Err(at(&format!("{field}: I3: the seam before piece {i} of {n} ({x}, {y}) is glued nowhere and has no stitch (slot {slot}; slots {:?})", t.stitches)));
                }
                seen[4] += word as usize;
            }
            // The stored preview.
            let first_pointer = (0..n).find(|i| not_own[*i]);
            let want_pv = first_pointer.filter(|i| whole[..starts[*i]].chars().count() < KEPT_PREVIEW_CHARS).map(|_| whole.chars().take(KEPT_PREVIEW_CHARS).collect::<String>());
            if t.preview != want_pv {
                return Err(at(&format!("{field}: the stored preview is {:?}, the rule says {:?}", t.preview.as_ref().map(|p| p.chars().count()), want_pv.as_ref().map(|p| p.chars().count()))));
            }
            seen[6] += t.preview.is_some() as usize;
        }
        let got: BTreeSet<u64> = sp.pointers.iter().copied().collect();
        if got != pointers || got.len() != sp.pointers.len() {
            return Err(at(&format!("r_piece {:?}, the recipes give {:?}", sp.pointers, pointers)));
        }
    }
    Ok(seen)
}
