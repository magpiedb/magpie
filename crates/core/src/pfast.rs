//! Gate 5 step 2 (D325): the fast search of a `prefix` of several pieces of at most 9 positions, for one segment X
//! and text field with a recipe, after the word limit's count (`expand::walk`) found it legal and kept its words.
//!
//! The rule of a match is Tantivy's phrase with a group of words at each requirement (`expand::matches`), and the
//! words of a group are the words of the WHOLE text of X's field that its pattern takes: the kept words (own and W,
//! D320). No other word can be in a match of a text of X, so every other word list is LOOKED UP with them, never
//! walked with the pattern: an owner's own text (B) and X's stitches (C) cost a look for each kept word, and no word
//! of an owner that X's texts do not have can count, match or refuse.
//!
//! The answer of X's field is gate 4's for a phrase (D185, DESIGN-PIECES 6.4), with groups for words:
//! - A: the matches in X's own text (`expand::own_docs`, from the kept own words; deleted documents too, D320);
//! - C: the matches in X's stitches (`x_in` / `x_out`: 8 positions on each side of each seam of a text with a
//!   pointer, a slot of 32 positions each), live spans; a match must lie in one slot;
//! - B: for each segment Y whose spans own pieces that X points to, and each of Y's text fields: the matches in
//!   Y's own text of its live spans, as runs of own pieces `lo ..= hi`; a live span of X whose recipe has `lo` and
//!   names `lo ..= hi` one after the other holds the match.
//!
//! A match of at most 9 positions in a text with a pointer lies in its own runs (A), in pieces of one owner that
//! follow each other there and in the text (B), or over a seam, where the stitch holds 8 positions on each side (C):
//! gate 4's proof, where a word of a group is one word (the choice of a word changes no position). A longer prefix,
//! and a `contains` (step 3), are scanned. Work: A is today's work from the kept words; B and C a LOOK for each
//! kept word in each list, the lists of those words, and the recipes of the spans that point to a match. Every
//! buffer is reserved in the call's search budget first; no room: None, and the scan answers the field.

use tantivy::postings::TermInfo;
use tantivy::schema::{IndexRecordOption, Term};
use tantivy::{BitSet, DocId, DocSet, Searcher, SegmentReader, TERMINATED};

use crate::cut;
use crate::expand::{Budget, Pattern, Plan, Walks};
use crate::fast::{Ask, ReaderState};
use crate::span::Fields;

/// The most positions of a prefix that this search answers (C: a stitch holds 8 positions on each side of a seam).
pub(crate) const MOST: u32 = 9;

/// The context of one segment's search.
pub(crate) struct Ctx<'a> {
    pub(crate) seg: &'a SegmentReader,
    pub(crate) which: usize,
    pub(crate) fs: &'a Fields,
    pub(crate) searcher: &'a Searcher,
    pub(crate) state: &'a ReaderState,
    pub(crate) ask: &'a Ask,
    pub(crate) walks: &'a Walks,
}

/// The term infos, in the word list `inv`, of the kept words of each group (a word the list lacks is left out).
fn look(inv: &tantivy::InvertedIndexReader, keys: &[(Vec<u8>, Vec<u32>)], budget: Budget<'_>, lease: &mut crate::fast::Lease, walks: &Walks) -> tantivy::Result<Option<Vec<Vec<TermInfo>>>> {
    let mut out: Vec<Vec<TermInfo>> = Vec::new();
    if !budget.room(lease, &mut out, keys.len()) {
        return Ok(None);
    }
    for (bytes, ends) in keys {
        let mut infos = Vec::new();
        let mut start = 0usize;
        for &end in ends {
            walks.add(crate::expand::LOOKS, 1);
            if let Some(info) = inv.terms().get(&bytes[start..end as usize])? {
                if !budget.room(lease, &mut infos, 1) {
                    return Ok(None);
                }
                infos.push(info);
            }
            start = end as usize;
        }
        out.push(infos);
    }
    Ok(Some(out))
}

/// The answer of X's field: A (`own`), then C and B. None: no room (the scan answers).
pub(crate) fn answer(c: &Ctx<'_>, p: &Pattern, plan: &Plan, own: &BitSet) -> tantivy::Result<Option<(BitSet, crate::fast::Lease)>> {
    let Some(keys) = &plan.keys else { return Ok(None) };
    let budget = Budget { state: c.state, ask: c.ask };
    let Some(info) = crate::fast::info_of(c.state, c.seg, c.fs)? else { return Ok(None) };
    let mut lease = budget.lease();
    if !budget.grow(&mut lease, crate::expand::bitset_bytes(c.seg.max_doc())) {
        return Ok(None);
    }
    let mut found = own.clone();
    let alive = |d: DocId| !c.seg.is_deleted(d);
    // C: the stitches of the field.
    if info.has_x[c.which] {
        let xinv = c.seg.inverted_index(c.fs.x[c.which])?;
        let Some(lists) = look(&xinv, keys, budget, &mut lease, c.walks)? else { return Ok(None) };
        let mut infos: Vec<&[TermInfo]> = Vec::new();
        if !budget.room(&mut lease, &mut infos, lists.len()) {
            return Ok(None);
        }
        infos.extend(lists.iter().map(Vec::as_slice));
        let slot = cut::SLOT_POSITIONS;
        let last = p.len - 1;
        let mut hits = 0;
        let all = crate::expand::matches(&xinv, c.seg.max_doc(), &p.offsets, &p.group, &infos, false, alive, budget, &mut lease, c.walks, |d, starts| {
            // In one slot: a stitch is 16 positions of a slot of 32, so a match of at most 9 never spans two; kept as
            // a check of the layout.
            if starts.iter().any(|s| s / slot == (s + last) / slot) && !found.contains(d) {
                found.insert(d);
                hits += 1;
            }
            true
        })?;
        if !all {
            return Ok(None);
        }
        c.walks.add(crate::expand::C_SPANS, hits);
    }
    // B: the matches in the own pieces of the owners X points to.
    if let Some(pointed) = info.pointed {
        let Some(bits) = crate::fast::bits_of(c.state, c.seg, c.fs, pointed)? else { return Ok(None) };
        let Some(cols) = crate::fast::cols_whole(c.ask, c.state, c.seg)? else { return Ok(None) };
        let r = &cols.r[c.which];
        let pieces = c.seg.inverted_index(c.fs.r_piece)?;
        let mut recipe: Vec<u64> = Vec::new();
        let mut hits = 0;
        for yseg in c.searcher.segment_readers() {
            let Some(yinfo) = crate::fast::info_of(c.state, yseg, c.fs)? else { return Ok(None) };
            if !yinfo.own.is_some_and(|(a, b)| a <= pointed.1 && b > pointed.0) {
                continue;
            }
            let Some(ycols) = crate::fast::cols_whole(c.ask, c.state, yseg)? else { return Ok(None) };
            for ywhich in 0..2 {
                if ycols.p[ywhich].values.num_vals() == 0 {
                    continue;
                }
                let Some((ranges, _held)) = owner_ranges(c, p, keys, yseg, ywhich, &ycols, budget, &mut lease)? else { return Ok(None) };
                for &(lo, hi) in &ranges {
                    if lo < pointed.0 || lo > pointed.1 || !bits.has(lo) {
                        continue;
                    }
                    let Some(mut list) = pieces.read_postings(&Term::from_field_u64(c.fs.r_piece, lo), IndexRecordOption::Basic)? else { continue };
                    while list.doc() != TERMINATED {
                        let d = list.doc();
                        if alive(d) && !found.contains(d) {
                            recipe.clear();
                            if !budget.room(&mut lease, &mut recipe, r.index.value_row_ids(d).len()) {
                                return Ok(None);
                            }
                            recipe.extend(r.values_for_doc(d));
                            if crate::fast::names(&recipe, lo, hi) {
                                found.insert(d);
                                hits += 1;
                            }
                        }
                        list.advance();
                    }
                }
            }
        }
        c.walks.add(crate::expand::B_SPANS, hits);
    }
    // The answer keeps its reservation: the scorer that holds it holds the lease (`scan::Kept`).
    Ok(Some((found, lease)))
}

/// The matches of the pattern in the own text of field `ywhich` of the live spans of `yseg`, with X's kept words
/// looked up there: for each span that owns pieces of the field, the own pieces `lo ..= hi` that each match lies in.
/// Sorted, each once, with the lease of their bytes. None: no room.
#[allow(clippy::too_many_arguments)]
fn owner_ranges(
    c: &Ctx<'_>,
    p: &Pattern,
    keys: &[(Vec<u8>, Vec<u32>)],
    yseg: &SegmentReader,
    ywhich: usize,
    ycols: &crate::fast::Cols,
    budget: Budget<'_>,
    lease: &mut crate::fast::Lease,
) -> tantivy::Result<Option<(Vec<(u64, u64)>, crate::fast::Lease)>> {
    let yinv = yseg.inverted_index([c.fs.input, c.fs.output][ywhich])?;
    let Some(lists) = look(&yinv, keys, budget, lease, c.walks)? else { return Ok(None) };
    let mut infos: Vec<&[TermInfo]> = Vec::new();
    if !budget.room(lease, &mut infos, lists.len()) {
        return Ok(None);
    }
    infos.extend(lists.iter().map(Vec::as_slice));
    let (pcol, ocol) = (&ycols.p[ywhich], &ycols.o[ywhich]);
    let last = p.len - 1;
    let (mut own, mut ends, mut ranges): (Vec<u64>, Vec<u64>, Vec<(u64, u64)>) = (Vec::new(), Vec::new(), Vec::new());
    // A second lease for the buffers of the matcher's callback (the closure cannot hold the first).
    let mut mine = budget.lease();
    let mut fits = true;
    let all = crate::expand::matches(&yinv, yseg.max_doc(), &p.offsets, &p.group, &infos, false, |d| !yseg.is_deleted(d), budget, lease, c.walks, |d, starts| {
        if !pcol.index.has_value(d) {
            return true;
        }
        own.clear();
        ends.clear();
        if !budget.room(&mut mine, &mut own, pcol.index.value_row_ids(d).len()) || !budget.room(&mut mine, &mut ends, ocol.index.value_row_ids(d).len()) {
            fits = false;
            return false;
        }
        own.extend(pcol.values_for_doc(d));
        ends.extend(ocol.values_for_doc(d));
        let pieces = own.iter().map(|v| cut::run_of(*v).end - cut::run_of(*v).start).sum::<u64>() as usize;
        for &s in starts {
            let piece = |x: u32| ends.partition_point(|e| (*e >> 1) <= x as u64);
            let (j0, j1) = (piece(s), piece(s + last));
            if j1 >= pieces || ends[j0..j1].iter().any(|e| e & 1 == 1) {
                continue; // not reached: the guard of `Store::build` keeps a phrase off a gap
            }
            if !budget.room(&mut mine, &mut ranges, 1) {
                fits = false;
                return false;
            }
            ranges.push((crate::fast::nth(&own, j0), crate::fast::nth(&own, j1)));
        }
        true
    })?;
    if !fits || !all {
        return Ok(None);
    }
    ranges.sort_unstable();
    ranges.dedup();
    Ok(Some((ranges, mine)))
}
