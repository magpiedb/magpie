//! Gate 5 (D320, D321, D323): the words that the requirements of a `contains` or `prefix` of several pieces take in
//! one segment and text field, found in ONE walk of each word list, and a phrase matcher whose requirements are
//! groups of words.
//!
//! THE WALK (`walk`). A `contains` or `prefix` of several pieces is Tantivy's `RegexPhraseQuery`: a pattern for each
//! requirement (`contains::pattern`), each walked over the word list of the field. On a segment with a recipe in the
//! field the store first counts the word limit on the whole text (own words and W, D320); before D323 today's query
//! then walked the own word list a second time to read the lists of the words it had just counted. Now the count
//! KEEPS the own words it meets (their `TermInfo`, in the search budget of the call), and the store answers the own
//! text of the field from them with `matches` (no second walk). A pattern that comes again (two requirements with
//! the same pattern) is walked once: its words are the same; it still counts again in the sum, as in Tantivy.
//! When the kept words do not fit in the budget, the count goes on with no list, and today's query answers (it walks
//! again: counted, `testing::walks`).
//!
//! THE MATCHER (`matches`). Tantivy's rule of a phrase (`PhraseScorer`, slop 0): a document matches at start `s` when
//! every requirement `i` has, at position `s + offset_i`, one of its words. Two requirements at one offset are two
//! conditions (both must hold); the words of one requirement are alternatives (any one). A requirement of one word is
//! its list with positions; of several, the union of their lists: the words in fewer than `SPARSE` documents are read
//! whole into one sorted list of (document, position), the others are cursors, and a bit set has the documents of
//! all of them (Tantivy's `RegexPhraseWeight::get_union_from_term_infos` does the same split). Every buffer is
//! reserved before it grows (6.7 point 1), a cursor by `fast::CURSOR_BYTES` (an estimate, as in gate 4).
//!
//! A store with pieces off has no recipe: none of this runs there (`ScanWeight::answer` gives the segment to today's
//! query first), and its word lists are walked by Tantivy alone, as before.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use tantivy::postings::{BlockSegmentPostings, Postings, TermInfo};
use tantivy::query::RegexPhraseQuery;
use tantivy::schema::IndexRecordOption;
use tantivy::{DocId, DocSet, InvertedIndexReader};
use tantivy_fst::Regex;

use crate::contains::TANTIVY_LIMIT;
use crate::fast::{Ask, Lease, ReaderState};

/// The counts of `testing::walks` (one set for each store).
pub const WALK_NAMES: [&str; WALK_COUNT] = [
    // 0: a stream of one pattern over the own word list of one segment and text field, by the count
    "own walks of the count",
    // 1: the same over the words field W
    "W walks of the count",
    // 2: today's query (Tantivy's `RegexPhraseWeight`) asked for one segment and text field: it walks the own word
    // list once for each requirement (at most: it stops at a requirement with no word)
    "own walks of today's query",
    // 3: a requirement whose pattern came before in the query: counted again, not walked again
    "patterns that came again (not walked)",
    // 4: the kept words did not fit in the budget: today's query answers the own text (a second walk)
    "kept words that did not fit",
    // 5: the own text of a segment and field answered from the kept words
    "own answers from the kept words",
    // 6: the matcher's first step: the document list of a kept word read (no positions) for the candidates
    "document lists read for the candidates",
    // 7: the matcher's second step: the list of a kept word opened with positions for one step of candidates
    "lists opened for the places of candidates",
    // 8: the steps of the automata of the count: one for each letter of a word list that a walk visits (D324)
    "automaton steps of the count",
    // 9: a segment and field with a recipe answered by the fast search of a `contains` or `prefix` of several pieces
    // of at most 9 positions (A, B, C from the cells: pfast.rs, D325 and gate 5 step 3)
    "fields answered fast",
    // 10: that search had no room, or a cell it needs was not made: the scan answered
    "fields that fell back",
    // 11: B: spans found through the matches in an owner's own pieces
    "B spans",
    // 12: C: spans found in the stitches
    "C spans",
    // 13: a stream of one pattern over the word list of the stitches of one segment and text field (C)
    "walks of the stitches",
    // 14: a cell made: the count and the one match pass of one segment and text field in a call
    "cells made",
    // 15: a step of the matcher made again with half its candidates (its pairs did not fit)
    "steps of the matcher made again with fewer candidates",
    // 16: an owner field with no recipe (its spans own pieces) answered from its cell (no walk by today's query)
    "owner fields with no recipe answered from their cell",
    // 17: an owner field over the word limit whose own words were taken with no limit, for B of the fields that
    // point into it (its own answer stays the error)
    "owner fields over the limit matched for B alone",
    // 18: the count read W from the kept list of the words that only W has: no stream over W (D712)
    "counts with the kept words of W (no W walk)",
    // 19: a word of the count looked up in the word list of the stitches, for C (no walk of that list, D713)
    "words looked up in the stitches' list",
];
pub const WALK_COUNT: usize = 20;
const KEPT_W: usize = 18;
const LOOKED: usize = 19;
/// 17: see `WALK_NAMES`.
pub(crate) const BEYOND: usize = 17;
const OWN: usize = 0;
const W: usize = 1;
pub(crate) const TODAY: usize = 2;
pub(crate) const FAST: usize = 9;
pub(crate) const FELL_BACK: usize = 10;
pub(crate) const B_SPANS: usize = 11;
pub(crate) const C_SPANS: usize = 12;
pub(crate) const X_WALKS: usize = 13;
pub(crate) const CELLS: usize = 14;
const HALVED: usize = 15;
pub(crate) const FROM_CELL: usize = 16;
const AGAIN: usize = 3;
const NO_ROOM: usize = 4;
pub(crate) const ANSWERED: usize = 5;
const DOC_LISTS: usize = 6;
const PLACE_LISTS: usize = 7;
pub(crate) const STEPS: usize = 8;

/// The counts of the walks of a store (`ScanState::walks`, `testing::walks`), and the cap of a walk
/// (`testing::walk_cap`).
#[derive(Default)]
pub(crate) struct Walks(pub [AtomicU64; WALK_COUNT], pub AtomicU64, pub AtomicU64);

/// The most bytes of a word in a word list (D324, fixed 2026-12-05): the analyzers drop a word of
/// `tokenizer::MAX_WORD_BYTES` (256) bytes or more BEFORE they lowercase it (`RemoveLongFilter`, then `LowerCaser`),
/// and lowercasing makes a text at most 3/2 as long in UTF-8 (`Ⱥ`, 2 bytes, becomes `ⱥ`, 3: a word of 255 bytes can
/// be 382 in the list; the tokenizer folds `İ` to `i` before; `tests::lowercasing_grows_a_text_at_most_by_half` holds the factor for every character). W
/// holds words of the same analyzer. So a list of `n` words has at most `n * WORD_CAP` letters, and a walk never
/// passes the cap on a normal query (Anurag, 2026-12-05: the cap is an internal guarantee; a stop is a bug).
pub(crate) const WORD_CAP: u64 = (crate::tokenizer::MAX_WORD_BYTES as u64 - 1) * 3 / 2 + 1;

/// A pattern whose steps are counted: one for each letter of the list that the walk visits (`accept`). Over `cap`,
/// it matches nothing more (the walk ends), and the walk is an error: the bound of D324 does not hold.
struct Counted<'a> {
    re: &'a Regex,
    steps: &'a std::cell::Cell<u64>,
    cap: u64,
}

impl tantivy_fst::Automaton for Counted<'_> {
    type State = Option<usize>;

    fn start(&self) -> Option<usize> {
        self.re.start()
    }

    fn is_match(&self, s: &Option<usize>) -> bool {
        self.re.is_match(s)
    }

    fn can_match(&self, s: &Option<usize>) -> bool {
        self.steps.get() <= self.cap && self.re.can_match(s)
    }

    fn accept(&self, s: &Option<usize>, b: u8) -> Option<usize> {
        self.steps.set(self.steps.get() + 1);
        self.re.accept(s, b)
    }
}

/// The cap of one walk over a list of `words` words (`testing::walk_cap` sets another number of letters per word).
fn cap(walks: &Walks, words: usize) -> u64 {
    match walks.1.load(Relaxed) {
        0 => WORD_CAP,
        n => n,
    }
    .saturating_mul(words as u64)
}

impl Walks {
    pub(crate) fn add(&self, i: usize, n: u64) {
        self.0[i].fetch_add(n, Relaxed);
    }
}

/// `testing::walks`: the counts since the last call (they start again at 0), by `WALK_NAMES`.
pub fn walks(store: &crate::Store) -> [u64; WALK_COUNT] {
    std::array::from_fn(|i| store.scan.walks.0[i].swap(0, Relaxed))
}

/// `testing::walk_room`: the kept own words of one field have room for `n` words only (0: the budget alone decides),
/// so the reservation fails in the middle of a list while the budget has room for the rest. Returns the number before.
pub fn walk_room(store: &crate::Store, n: u64) -> u64 {
    store.scan.walks.2.swap(n, Relaxed)
}

/// `testing::walk_cap`: the letters per word of the cap of a walk (0: 256, the bound). Returns the number before.
pub fn walk_cap(store: &crate::Store, letters: u64) -> u64 {
    store.scan.walks.1.swap(letters, Relaxed)
}

/// `testing::letters`: for each segment and text field of the store's searcher, [segment, field (0 input, 1
/// output), the letters of its own word list, the letters of its W, 1 if the field has a recipe (the count walks it)]:
/// the steps of a walk that visits every word (each word's bytes but those it shares with the word before it, D324).
pub fn letters(store: &crate::Store) -> crate::Result<Vec<[u64; 5]>> {
    let count = |inv: &InvertedIndexReader| -> crate::Result<u64> {
        let (mut n, mut prev) = (0u64, Vec::new());
        let mut s = inv.terms().stream()?;
        while s.advance() {
            let k = s.key();
            let shared = k.iter().zip(&prev).take_while(|(a, b)| a == b).count();
            n += (k.len() - shared) as u64;
            prev = k.to_vec();
        }
        Ok(n)
    };
    let mut out = Vec::new();
    for (i, seg) in store.searcher().segment_readers().iter().enumerate() {
        for which in 0..2 {
            let (own, w) = (seg.inverted_index([store.fields.input, store.fields.output][which])?, seg.inverted_index(store.fields.w[which])?);
            let recipe = crate::fast::has_recipe(&store.scan.reader, seg, which, &mut crate::prim::Tank::free())?.unwrap_or(true);
            out.push([i as u64, which as u64, count(&own)?, count(&w)?, u64::from(recipe)]);
        }
    }
    Ok(out)
}

/// The requirements of a `contains` or `prefix` of several pieces, in Tantivy's order: by offset, stable
/// (`RegexPhraseQuery::new_with_offset`), each with its compiled pattern (the query's own, so the same automaton).
#[derive(Clone)]
pub(crate) struct Pattern {
    pub(crate) regexes: Vec<Arc<Regex>>,
    pub(crate) offsets: Vec<u32>,
    /// For each requirement: its pattern among the different ones (`groups` of them).
    pub(crate) group: Vec<usize>,
    pub(crate) groups: usize,
    /// Positions from the first requirement to the last.
    pub(crate) len: u32,
    /// The word limit of the query (`contains::query`): `MAX_WORDS`, or none for the replay of a delete that ran.
    pub(crate) limit: u32,
    /// For each requirement: the letters that every word it takes starts with (its word, when no letters may come
    /// before it and the word is plain letters); empty: any start.
    starts: Vec<String>,
}

impl Pattern {
    /// `words`, `inside` and `limit` as `contains::query`, which made `q` from them.
    pub(crate) fn new(words: &[(usize, String)], inside: bool, q: &RegexPhraseQuery, limit: u32) -> tantivy::Result<Pattern> {
        let first = words.iter().map(|w| w.0).min().unwrap_or(0);
        let last = words.iter().map(|w| w.0).max().unwrap_or(0);
        // The start of a requirement: only of a word that is its own pattern (no sign that a pattern reads).
        let start = |w: &String, pattern: &str| if pattern.starts_with(w.as_str()) && tantivy::query::wildcard_query_to_regex_str(w) == *w { w.clone() } else { String::new() };
        let mut reqs: Vec<(u32, String, String)> = words
            .iter()
            .map(|(p, w)| {
                let pattern = crate::contains::pattern(w, inside && *p == first, *p == last);
                ((p - first) as u32, pattern.clone(), start(w, &pattern))
            })
            .collect();
        reqs.sort_by_key(|r| r.0); // stable, as Tantivy's
        let regexes = q.regexes()?.to_vec();
        if regexes.len() != reqs.len() {
            return Err(tantivy::TantivyError::InternalError("the requirements of a pattern and of its query differ".into()));
        }
        let mut seen: Vec<&str> = Vec::new();
        let group = reqs
            .iter()
            .map(|(_, p, _)| match seen.iter().position(|s| *s == p) {
                Some(i) => i,
                None => {
                    seen.push(p);
                    seen.len() - 1
                }
            })
            .collect();
        let len = reqs.iter().map(|r| r.0).max().unwrap_or(0) + 1;
        Ok(Pattern { regexes, offsets: reqs.iter().map(|r| r.0).collect(), group, groups: seen.len(), len, limit, starts: reqs.iter().map(|r| r.2.clone()).collect() })
    }

    /// A requirement takes words with any start: its count walks a whole word list.
    pub(crate) fn any_start(&self) -> bool {
        self.starts.iter().any(String::is_empty)
    }
}

/// The budget of the kept words and of the matcher: the store's, and the search budget of the call.
#[derive(Clone, Copy)]
pub(crate) struct Budget<'a> {
    pub(crate) state: &'a ReaderState,
    pub(crate) ask: &'a Ask,
}

impl Budget<'_> {
    pub(crate) fn lease(&self) -> Lease {
        crate::fast::call_lease(self.state, self.ask)
    }

    pub(crate) fn grow(&self, lease: &mut Lease, n: usize) -> bool {
        crate::fast::call_grow(self.state, self.ask, lease, n)
    }

    /// Room for `more` entries more in `v`, its new capacity reserved before it grows.
    pub(crate) fn room<T>(&self, lease: &mut Lease, v: &mut Vec<T>, more: usize) -> bool {
        let need = v.len() + more;
        if need <= v.capacity() {
            return true;
        }
        let cap = need.max(v.capacity() * 2).max(16);
        if !self.grow(lease, (cap - v.capacity()) * std::mem::size_of::<T>()) {
            return false;
        }
        v.reserve_exact(cap - v.len());
        let extra = v.capacity().saturating_sub(cap) * std::mem::size_of::<T>();
        extra == 0 || self.grow(lease, extra)
    }
}

/// The own words of a segment and text field that each pattern takes, kept by the count.
pub(crate) struct Plan {
    /// For each pattern (`Pattern::group`): the term infos of its own words, in the order of the word list.
    pub(crate) own: Vec<Vec<TermInfo>>,
    /// The bytes of the lists, given back when the plan goes.
    _lease: Lease,
}

/// What the count of one segment and text field says.
pub(crate) enum Walk {
    /// A requirement takes no word: no span of the field matches, and the later ones were not looked at.
    Empty,
    /// Legal. The kept own words, when asked and when they fit.
    Legal(Option<Plan>),
}

/// The words of the stitches of one segment and text field that each pattern takes, for C, found by the count
/// (D713). Every word of a stitch is a word of the texts of the field: in its own word list or in W. So the words
/// that the count meets are looked up in the stitches' list, and that list is not walked (it was one more walk of
/// a whole list for a piece that is open on its left: a quarter of a `contains` of several pieces, F213).
pub(crate) struct Seams<'a> {
    inv: &'a InvertedIndexReader,
    budget: Budget<'a>,
    /// For each pattern (`Pattern::group`): the term infos of its words, in the order of the stitches' list.
    pub(crate) lists: Vec<Vec<TermInfo>>,
    /// Every word of the count was looked up and kept. False: C walks the list (`takes`), as before.
    pub(crate) whole: bool,
    /// The look-ups left: a quarter of the words of the list. A count that meets more words (a very broad piece)
    /// stops them: the walk of the list is then the smaller work.
    left: u64,
    pub(crate) lease: Lease,
}

impl<'a> Seams<'a> {
    pub(crate) fn new(p: &Pattern, inv: &'a InvertedIndexReader, budget: Budget<'a>) -> Seams<'a> {
        let (mut lease, mut lists) = (budget.lease(), Vec::new());
        let whole = budget.room(&mut lease, &mut lists, p.groups);
        if whole {
            lists.resize_with(p.groups, Vec::new);
        }
        Seams { inv, budget, lists, whole, left: (inv.terms().num_terms() as u64 / 4).max(64), lease }
    }

    /// A word that pattern `g` takes in the text of the field.
    fn look(&mut self, g: usize, word: &[u8], walks: &Walks) -> tantivy::Result<()> {
        if !self.whole {
            return Ok(());
        }
        if self.left == 0 {
            self.whole = false;
            return Ok(());
        }
        self.left -= 1;
        walks.add(LOOKED, 1);
        if let Some(info) = self.inv.terms().get(word)? {
            match self.budget.room(&mut self.lease, &mut self.lists[g], 1) {
                true => self.lists[g].push(info),
                false => self.whole = false,
            }
        }
        Ok(())
    }

    /// The lists in the order of the stitches' list: the count met the own words first, then the words of W.
    fn sort(&mut self) {
        self.lists.iter_mut().for_each(|l| l.sort_unstable_by_key(|i| i.postings_range.start));
    }
}

/// Tantivy's word limit of several pieces (`RegexPhraseWeight::phrase_scorer`, 0.27), counted on the WHOLE text of
/// one text field of one segment (D320): its own word list `own` and its words field `w` together. For each
/// requirement, in order: the DIFFERENT words of the two lists that its pattern takes (a word in both is one word);
/// none: `Empty`; else added to the sum, never taken out because an earlier requirement had them too (a pattern that
/// comes again is not walked again: its count is the same, D323); a sum over the limit of the pattern (`MAX_WORDS`): Tantivy's error, which
/// `contains::limit_error` gives the public message. The count of one requirement stops at the first word over the
/// limit (the error's number is a lower bound; the public message has none).
///
/// `keep`: the own words met are kept (`Plan`), each reserved before it is kept; with no room the count goes on
/// and gives `Legal(None)`.
///
/// `only`: the words that only W has (`fast::Words`, D712). With it W is not walked: a word of W that the own list
/// has too is one word, counted there, so the words of W to count are the ones of this list that the pattern takes
/// (a pattern with a start: the words with that start alone). With one segment the list is nearly empty, and the
/// walk of W was as long as the walk of the own list. `seams`: every word counted is looked up for C (`Seams`).
pub(crate) fn walk(
    p: &Pattern,
    own: &InvertedIndexReader,
    w: &InvertedIndexReader,
    only: Option<&crate::fast::Words>,
    mut seams: Option<&mut Seams<'_>>,
    keep: Option<Budget<'_>>,
    walks: &Walks,
) -> tantivy::Result<Walk> {
    let mut sum = 0u64;
    // One count for each different pattern: bounded by the query (at most `query::MAX_PHRASE_POSITIONS` requirements),
    // like Tantivy's own state for each requirement: the mandatory count of D321, not the reserved optional work.
    let mut counted: Vec<Option<u64>> = vec![None; p.groups];
    type Kept = (Vec<Vec<TermInfo>>, Lease);
    let mut kept: Option<Kept> = None;
    if let Some(b) = keep {
        let mut lease = b.lease();
        let mut lists: Vec<Vec<TermInfo>> = Vec::new();
        if b.room(&mut lease, &mut lists, p.groups) {
            lists.resize_with(p.groups, Vec::new);
            kept = Some((lists, lease));
        } else {
            walks.add(NO_ROOM, 1);
        }
    }
    for (i, regex) in p.regexes.iter().enumerate() {
        let g = p.group[i];
        let n = match counted[g] {
            Some(n) => {
                walks.add(AGAIN, 1);
                n
            }
            None => {
                let room = u64::from(p.limit) - sum;
                walks.add(OWN, 1);
                // An owner field with no recipe has no W: nothing is walked there.
                let has_w = w.terms().num_terms() > 0;
                walks.add(if only.is_some() { KEPT_W } else { W }, u64::from(has_w));
                // The two lists are sorted: walk both with the pattern, a word that both have once. Each walk visits
                // each letter of its list at most once (D324): its steps are counted and capped.
                let (sa, sb) = (std::cell::Cell::new(0u64), std::cell::Cell::new(0u64));
                let (ca, cb) = (cap(walks, own.terms().num_terms()), cap(walks, w.terms().num_terms()));
                let mut a = own.terms().search(Counted { re: regex, steps: &sa, cap: ca }).into_stream()?;
                let mut b = match only {
                    None => Some(w.terms().search(Counted { re: regex, steps: &sb, cap: cb }).into_stream()?),
                    Some(_) => None,
                };
                let (mut more_a, mut more_b) = (a.advance(), b.as_mut().is_some_and(|b| b.advance()));
                let mut n = 0u64;
                while (more_a || more_b) && n <= room {
                    n += 1;
                    let take_own = match (more_a, b.as_mut().filter(|_| more_b)) {
                        (true, Some(b)) => match a.key().cmp(b.key()) {
                            std::cmp::Ordering::Less => true,
                            std::cmp::Ordering::Greater => false,
                            std::cmp::Ordering::Equal => {
                                more_b = b.advance();
                                true
                            }
                        },
                        (true, None) => true,
                        _ => false,
                    };
                    if let Some(seams) = seams.as_deref_mut() {
                        seams.look(g, if take_own { a.key() } else { b.as_ref().expect("a word of W").key() }, walks)?;
                    }
                    let mut full = false;
                    if let Some((lists, lease)) = &mut kept {
                        let bud = keep.expect("kept words have a budget");
                        // `testing::walk_room`: no room after that many kept own words of the field.
                        let hook = walks.2.load(Relaxed);
                        let over = hook > 0 && lists.iter().map(Vec::len).sum::<usize>() as u64 >= hook;
                        if take_own {
                            match !over && bud.room(lease, &mut lists[g], 1) {
                                true => lists[g].push(a.value().clone()),
                                false => full = true,
                            }
                        }
                    }
                    if !take_own {
                        if full {
                            kept = None;
                            walks.add(NO_ROOM, 1);
                        }
                        more_b = b.as_mut().is_some_and(|b| b.advance());
                        continue;
                    }
                    if full {
                        kept = None; // its bytes go back now; the count goes on
                        walks.add(NO_ROOM, 1);
                    }
                    more_a = a.advance();
                }
                // The words that only W has, after the own ones (no word is in both: the sum is the same).
                if let Some(list) = only.filter(|_| has_w) {
                    let start = p.starts[i].as_bytes();
                    for word in list.from(start).take_while(|x| x.starts_with(start)) {
                        if n > room {
                            break;
                        }
                        if crate::fast::accepts(regex, word) {
                            n += 1;
                            if let Some(seams) = seams.as_deref_mut() {
                                seams.look(g, word, walks)?;
                            }
                        }
                    }
                }
                walks.add(STEPS, sa.get() + sb.get());
                if sa.get() > ca || sb.get() > cb {
                    return Err(tantivy::TantivyError::InternalError(format!(
                        "a walk of a word list passed its bound (D324): {} steps over {} words, {} over {}",
                        sa.get(),
                        own.terms().num_terms(),
                        sb.get(),
                        w.terms().num_terms()
                    )));
                }
                n
            }
        };
        counted[g] = Some(n);
        if n == 0 {
            return Ok(Walk::Empty);
        }
        sum += n;
        if sum > u64::from(p.limit) {
            return Err(tantivy::TantivyError::InvalidArgument(format!("{TANTIVY_LIMIT} {sum}")));
        }
    }
    if let Some(seams) = seams {
        seams.sort();
    }
    Ok(Walk::Legal(kept.map(|(own, lease)| Plan { own, _lease: lease })))
}

/// The bytes of a bit set for documents up to `max` (Tantivy: one `u64` for 64 of them).
pub(crate) fn bitset_bytes(max: u32) -> usize {
    (max as usize).div_ceil(64) * 8
}

/// The words of the list `inv` that pattern `i` of `p` takes: their term infos, added to `out` (each reserved before
/// it is kept). One counted and capped walk (D324). For the stitches of a field that the count found legal (C: all
/// their words are words of its text, so never more than the limit), and for the own list of an owner field over
/// the limit (B alone, D456: there the room of the call is the bound). Ok(false): no room.
pub(crate) fn takes(p: &Pattern, i: usize, inv: &InvertedIndexReader, budget: Budget<'_>, lease: &mut Lease, walks: &Walks, out: &mut Vec<TermInfo>) -> tantivy::Result<bool> {
    let steps = std::cell::Cell::new(0u64);
    let cap = cap(walks, inv.terms().num_terms());
    let mut s = inv.terms().search(Counted { re: &p.regexes[i], steps: &steps, cap }).into_stream()?;
    let mut fits = true;
    while s.advance() {
        if !budget.room(lease, out, 1) {
            fits = false;
            break;
        }
        out.push(s.value().clone());
    }
    walks.add(STEPS, steps.get());
    if steps.get() > cap {
        return Err(tantivy::TantivyError::InternalError(format!("a walk of a word list passed its bound (D324): {} steps over {} words", steps.get(), inv.terms().num_terms())));
    }
    Ok(fits)
}

/// The most bytes of the (document, position) pairs and the candidates of one match pass: a pass that needs more
/// works on fewer candidate documents at a time (`matches`). So one pass never takes the search budget of its call
/// (16 MiB) from the other passes of the call (the threads of a count, the cells kept for B). The places and the
/// starts of ONE document are reserved outside the cap (each is at most half the bytes of that document's pairs, 4
/// bytes for 8), so a pass holds at most twice the cap and its bit sets.
pub(crate) const PASS_BYTES: usize = 2 << 20;

/// The most candidate documents of one step of a match pass.
const CHUNK: usize = 1 << 16;

/// The room of one match pass: a lease in the search budget of the call, given back when the pass ends, and the cap
/// of its pairs (`PASS_BYTES`).
struct Pass<'a> {
    budget: Budget<'a>,
    lease: Lease,
    left: usize,
}

impl Pass<'_> {
    /// Room for `more` entries more in `v`, reserved before it grows. `capped`: the bytes count in the cap of the pass.
    /// The capacity doubles while that fits; else it is what is needed.
    fn room<T>(&mut self, v: &mut Vec<T>, more: usize, capped: bool) -> bool {
        let need = v.len() + more;
        if need <= v.capacity() {
            return true;
        }
        let size = std::mem::size_of::<T>();
        for cap in [need.max(v.capacity() * 2).max(16), need] {
            let bytes = (cap - v.capacity()) * size;
            if (capped && bytes > self.left) || !self.budget.grow(&mut self.lease, bytes) {
                continue;
            }
            if capped {
                self.left -= bytes;
            }
            v.reserve_exact(cap - v.len());
            // An allocator may give more than asked: that is counted too.
            let extra = v.capacity().saturating_sub(cap) * size;
            return extra == 0 || self.budget.grow(&mut self.lease, extra);
        }
        false
    }
}

/// The first document at or after `from` in a bit set of `words` (one bit a document).
fn next_bit(words: &[u64], from: DocId) -> Option<DocId> {
    let mut w = (from / 64) as usize;
    if w >= words.len() {
        return None;
    }
    let mut bits = words[w] & (u64::MAX << (from % 64));
    loop {
        if bits != 0 {
            return Some(w as DocId * 64 + bits.trailing_zeros());
        }
        w += 1;
        if w == words.len() {
            return None;
        }
        bits = words[w];
    }
}

/// Every document of a field in which, at some start `s`, every requirement `i` (offset `offsets[i]`, group
/// `group[i]`) has at `s + offset` one of the words `infos[group]` (term infos of `inv`), with its starts (sorted,
/// each once). Deleted documents too. `found` returns false to stop. A group with no word: no match. Ok(false): no
/// room (in the search budget of the call).
///
/// Two steps (gate 5 step 3, D450). THE CANDIDATES: the documents that have a word of EVERY group, from the
/// document lists alone (no positions): one bit set, each group's documents ANDed into it, the group with the fewest
/// entries first. THE PLACES: only for the candidates, at most `CHUNK` of them at a time: each word's list with
/// positions is opened once for a step (never when its next document is past the step), walked by seeks to the
/// candidates, and its (document, position) pairs kept; then the groups' pairs are sorted and each candidate is
/// tested by the rule above. The pairs of a step are capped (`PASS_BYTES`, and the budget): when they do not fit,
/// the step is made again with half the candidates, down to one document; only a single document whose places do not
/// fit ends the pass with no room. One list is open at a time (Tantivy's own matcher holds a cursor for each word).
#[allow(clippy::too_many_arguments)]
pub(crate) fn matches(
    inv: &InvertedIndexReader,
    max_doc: u32,
    offsets: &[u32],
    group: &[usize],
    infos: &[&[TermInfo]],
    budget: Budget<'_>,
    walks: &Walks,
    mut found: impl FnMut(DocId, &[u32]) -> bool,
) -> tantivy::Result<bool> {
    if infos.iter().any(|i| i.is_empty()) || max_doc == 0 {
        return Ok(true);
    }
    let mut pass = Pass { budget, lease: budget.lease(), left: PASS_BYTES };
    let groups = infos.len();
    let n_words: usize = infos.iter().map(|i| i.len()).sum();
    // The tables of a pass: a few words for each group and each kept word.
    let mut order: Vec<usize> = Vec::new();
    let mut base: Vec<usize> = Vec::new();
    let (mut next, mut staged): (Vec<DocId>, Vec<DocId>) = (Vec::new(), Vec::new());
    // The pairs of every group in ONE list (a step that is made again with fewer candidates has the room of the
    // step before), the part of each group in it, and the places of one document in each part.
    let mut pairs: Vec<(DocId, u32)> = Vec::new();
    let mut part: Vec<(usize, usize)> = Vec::new();
    let mut at: Vec<(usize, usize)> = Vec::new();
    let (mut cand, mut tmp): (Vec<u64>, Vec<u64>) = (Vec::new(), Vec::new());
    let bit_words = (max_doc as usize).div_ceil(64);
    if !pass.room(&mut order, groups, false)
        || !pass.room(&mut base, groups, false)
        || !pass.room(&mut part, groups, false)
        || !pass.room(&mut at, groups, false)
        || !pass.room(&mut next, n_words, false)
        || !pass.room(&mut staged, n_words, false)
        || !pass.room(&mut cand, bit_words, false)
        || (groups > 1 && !pass.room(&mut tmp, bit_words, false))
        // one reader of blocks and one list with positions at a time (an estimate, as in gate 4)
        || !pass.budget.grow(&mut pass.lease, 2 * crate::fast::CURSOR_BYTES)
    {
        return Ok(false);
    }
    order.extend(0..groups);
    order.sort_by_key(|g| (infos[*g].iter().map(|i| u64::from(i.doc_freq)).sum::<u64>(), *g));
    let mut sum = 0;
    for i in infos {
        base.push(sum);
        sum += i.len();
    }
    next.resize(n_words, 0);
    staged.resize(n_words, 0);
    part.resize(groups, (0, 0));
    at.resize(groups, (0, 0));
    cand.resize(bit_words, 0);
    tmp.resize(if groups > 1 { bit_words } else { 0 }, 0);
    // The candidates.
    let mut block: Option<BlockSegmentPostings> = None;
    for (k, &g) in order.iter().enumerate() {
        let into = if k == 0 {
            &mut cand
        } else {
            tmp.fill(0);
            &mut tmp
        };
        for info in infos[g] {
            walks.add(DOC_LISTS, 1);
            let b = match &mut block {
                Some(b) => {
                    inv.reset_block_postings_from_terminfo(info, b)?;
                    b
                }
                None => block.insert(inv.read_block_postings_from_terminfo(info, IndexRecordOption::Basic)?),
            };
            loop {
                let ds = b.docs();
                if ds.is_empty() {
                    break;
                }
                for d in ds {
                    into[(*d / 64) as usize] |= 1 << (*d % 64);
                }
                b.advance();
            }
        }
        if k > 0 {
            cand.iter_mut().zip(&tmp).for_each(|(c, t)| *c &= *t);
        }
        if cand.iter().all(|w| *w == 0) {
            return Ok(true);
        }
    }
    drop(block);
    // The places, a step of candidates at a time.
    let (mut chunk, mut pos, mut starts): (Vec<DocId>, Vec<u32>, Vec<u32>) = (Vec::new(), Vec::new(), Vec::new());
    let mut size = CHUNK.min(cand.iter().map(|w| w.count_ones() as usize).sum());
    let mut from: DocId = 0;
    loop {
        chunk.clear();
        if !pass.room(&mut chunk, size, true) {
            if size == 1 {
                return Ok(false);
            }
            size = (size / 2).max(1);
            continue;
        }
        let mut d = from;
        while chunk.len() < size {
            let Some(c) = next_bit(&cand, d) else { break };
            chunk.push(c);
            d = c + 1;
        }
        let Some(&last) = chunk.last() else { return Ok(true) };
        staged.copy_from_slice(&next);
        let mut fits = true;
        pairs.clear();
        'fill: for g in 0..groups {
            let start = pairs.len();
            for (wi, info) in infos[g].iter().enumerate() {
                if next[base[g] + wi] > last {
                    continue;
                }
                walks.add(PLACE_LISTS, 1);
                let mut l = inv.read_postings_from_terminfo(info, IndexRecordOption::WithFreqsAndPositions)?;
                let mut i = 0;
                let mut d = if l.doc() < chunk[0] { l.seek(chunk[0]) } else { l.doc() };
                while d <= last {
                    i += chunk[i..].partition_point(|c| *c < d);
                    if chunk[i] == d {
                        let tf = l.term_freq() as usize;
                        pos.clear();
                        if !pass.room(&mut pos, tf, false) || !pass.room(&mut pairs, tf, true) {
                            fits = false;
                            break 'fill;
                        }
                        l.positions(&mut pos);
                        pairs.extend(pos.iter().map(|p| (d, *p)));
                        d = l.advance();
                    } else {
                        d = l.seek(chunk[i]);
                    }
                }
                staged[base[g] + wi] = d;
            }
            part[g] = (start, pairs.len());
        }
        if !fits {
            if chunk.len() == 1 {
                return Ok(false);
            }
            walks.add(HALVED, 1);
            size = chunk.len() / 2;
            continue;
        }
        std::mem::swap(&mut next, &mut staged);
        for (g, &(a, b)) in part.iter().enumerate() {
            if infos[g].len() > 1 {
                pairs[a..b].sort_unstable();
            }
            at[g] = (a, a);
        }
        for &d in &chunk {
            for (g, &(_, end)) in part.iter().enumerate() {
                let a = at[g].1 + pairs[at[g].1..end].partition_point(|x| x.0 < d);
                at[g] = (a, a + pairs[a..end].partition_point(|x| x.0 == d));
            }
            // The requirement with the fewest places leads the compare of positions.
            let first = (0..offsets.len()).min_by_key(|i| at[group[*i]].1 - at[group[*i]].0).expect("a phrase has requirements");
            let (o0, lead) = (offsets[first], &pairs[at[group[first]].0..at[group[first]].1]);
            starts.clear();
            if !pass.room(&mut starts, lead.len(), false) {
                return Ok(false);
            }
            for q in lead {
                let Some(s) = q.1.checked_sub(o0) else { continue };
                let holds = |(o, g): (&u32, &usize)| s.checked_add(*o).is_some_and(|x| pairs[at[*g].0..at[*g].1].binary_search_by_key(&x, |y| y.1).is_ok());
                if offsets.iter().zip(group).all(holds) {
                    starts.push(s);
                }
            }
            starts.sort_unstable();
            starts.dedup();
            if !starts.is_empty() && !found(d, &starts) {
                return Ok(true);
            }
        }
        if last == u32::MAX {
            return Ok(true);
        }
        from = last + 1;
    }
}

#[cfg(test)]
mod tests {
    /// D324's cap: lowercasing makes a text at most 3/2 as long in UTF-8, for every character (Rust's tables; Tantivy's
    /// `LowerCaser` uses them). A Rust or Unicode upgrade that breaks it fails here before a walk can stop.
    #[test]
    fn lowercasing_grows_a_text_at_most_by_half() {
        let mut worst = (0usize, 1usize, '\0');
        for c in (0..=0x10FFFFu32).filter_map(char::from_u32) {
            let low: usize = c.to_lowercase().map(char::len_utf8).sum();
            if low * worst.1 > worst.0 * c.len_utf8() {
                worst = (low, c.len_utf8(), c);
            }
            assert!(2 * low <= 3 * c.len_utf8(), "{c:?} ({} bytes) lowercases to {low} bytes", c.len_utf8());
        }
        // `str::to_lowercase` maps a final sigma by its context: σ and ς both have 2 bytes.
        assert_eq!("ΑΣ".to_lowercase().len(), "ΑΣ".len());
        let word = format!("{}a", "\u{23a}".repeat(127));
        assert_eq!((word.len(), word.to_lowercase().len()), (255, 382));
        assert!(382 <= super::WORD_CAP, "the cap {} under the longest word", super::WORD_CAP);
        let _ = worst;
    }
}
