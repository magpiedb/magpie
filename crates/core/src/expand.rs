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

use tantivy::postings::{BlockSegmentPostings, Postings, SegmentPostings, TermInfo};
use tantivy::query::{BitSetDocSet, RegexPhraseQuery};
use tantivy::schema::IndexRecordOption;
use tantivy::{BitSet, DocId, DocSet, InvertedIndexReader, TERMINATED};
use tantivy_fst::Regex;

use crate::contains::{MAX_WORDS, TANTIVY_LIMIT};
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
    // 6: a word of a group of several, in fewer than 100 documents: its list read whole (the matcher)
    "lists read whole",
    // 7: a word of a group of several, in 100 documents or more: a cursor (the matcher)
    "lists as cursors",
    // 8: the steps of the automata of the count: one for each letter of a word list that a walk visits (D324)
    "automaton steps of the count",
    // 9: a segment and field answered by the fast search of a `prefix` of several pieces (A, B, C: pfast.rs, D325)
    "prefix fields answered fast",
    // 10: that search had no room (or no kept words): the scan answered
    "prefix fields that fell back",
    // 11: B: spans found through the matches in an owner's own pieces
    "B spans",
    // 12: C: spans found in the stitches
    "C spans",
    // 13: kept words looked up in another word list (an owner's own text, the stitches)
    "looks of kept words",
];
pub const WALK_COUNT: usize = 14;
const OWN: usize = 0;
const W: usize = 1;
pub(crate) const TODAY: usize = 2;
pub(crate) const FAST: usize = 9;
pub(crate) const FELL_BACK: usize = 10;
pub(crate) const B_SPANS: usize = 11;
pub(crate) const C_SPANS: usize = 12;
pub(crate) const LOOKS: usize = 13;
const AGAIN: usize = 3;
const NO_ROOM: usize = 4;
const ANSWERED: usize = 5;
const WHOLE: usize = 6;
const CURSORS: usize = 7;
const STEPS: usize = 8;

/// A word in fewer documents is read whole into the sorted list of its group (Tantivy: `SPARSE_TERM_DOC_THRESHOLD`).
const SPARSE: u32 = 100;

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
    /// A `prefix` (false: a `contains`).
    pub(crate) prefix: bool,
    /// Positions from the first requirement to the last.
    pub(crate) len: u32,
}

impl Pattern {
    /// `words` and `inside` as `contains::query`, which made `q` from them.
    pub(crate) fn new(words: &[(usize, String)], inside: bool, q: &RegexPhraseQuery) -> tantivy::Result<Pattern> {
        let first = words.iter().map(|w| w.0).min().unwrap_or(0);
        let last = words.iter().map(|w| w.0).max().unwrap_or(0);
        let mut reqs: Vec<(u32, String)> = words.iter().map(|(p, w)| ((p - first) as u32, crate::contains::pattern(w, inside && *p == first, *p == last))).collect();
        reqs.sort_by_key(|r| r.0); // stable, as Tantivy's
        let regexes = q.regexes()?.to_vec();
        if regexes.len() != reqs.len() {
            return Err(tantivy::TantivyError::InternalError("the requirements of a pattern and of its query differ".into()));
        }
        let mut seen: Vec<&str> = Vec::new();
        let group = reqs
            .iter()
            .map(|(_, p)| match seen.iter().position(|s| *s == p) {
                Some(i) => i,
                None => {
                    seen.push(p);
                    seen.len() - 1
                }
            })
            .collect();
        let len = reqs.iter().map(|r| r.0).max().unwrap_or(0) + 1;
        Ok(Pattern { regexes, offsets: reqs.iter().map(|r| r.0).collect(), group, groups: seen.len(), prefix: !inside, len })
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
    /// When asked (`walk`'s `keys`): for each pattern, the bytes of every word it takes (own and W, each once), one
    /// after the other, and the end of each.
    pub(crate) keys: Option<Vec<(Vec<u8>, Vec<u32>)>>,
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

/// Tantivy's word limit of several pieces (`RegexPhraseWeight::phrase_scorer`, 0.27), counted on the WHOLE text of
/// one text field of one segment (D320): its own word list `own` and its words field `w` together. For each
/// requirement, in order: the DIFFERENT words of the two lists that its pattern takes (a word in both is one word);
/// none: `Empty`; else added to the sum, never taken out because an earlier requirement had them too (a pattern that
/// comes again is not walked again: its count is the same, D323); a sum over `MAX_WORDS`: Tantivy's error, which
/// `contains::limit_error` gives the public message. The count of one requirement stops at the first word over the
/// limit (the error's number is a lower bound; the public message has none).
///
/// `keep`: the own words met are kept (`Plan`), each reserved before it is kept; with no room the count goes on
/// and gives `Legal(None)`.
pub(crate) fn walk(p: &Pattern, own: &InvertedIndexReader, w: &InvertedIndexReader, keep: Option<Budget<'_>>, keys: bool, walks: &Walks) -> tantivy::Result<Walk> {
    let mut sum = 0u64;
    // One count for each different pattern: bounded by the query (at most `query::MAX_PHRASE_POSITIONS` requirements),
    // like Tantivy's own state for each requirement: the mandatory count of D321, not the reserved optional work.
    let mut counted: Vec<Option<u64>> = vec![None; p.groups];
    type Kept = (Vec<Vec<TermInfo>>, Option<Vec<(Vec<u8>, Vec<u32>)>>, Lease);
    let mut kept: Option<Kept> = None;
    if let Some(b) = keep {
        let mut lease = b.lease();
        let (mut lists, mut words): (Vec<Vec<TermInfo>>, Vec<(Vec<u8>, Vec<u32>)>) = (Vec::new(), Vec::new());
        if b.room(&mut lease, &mut lists, p.groups) && (!keys || b.room(&mut lease, &mut words, p.groups)) {
            lists.resize_with(p.groups, Vec::new);
            words.resize_with(if keys { p.groups } else { 0 }, Default::default);
            kept = Some((lists, keys.then_some(words), lease));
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
                let room = u64::from(MAX_WORDS) - sum;
                walks.add(OWN, 1);
                walks.add(W, 1);
                // The two lists are sorted: walk both with the pattern, a word that both have once. Each walk visits
                // each letter of its list at most once (D324): its steps are counted and capped.
                let (sa, sb) = (std::cell::Cell::new(0u64), std::cell::Cell::new(0u64));
                let (ca, cb) = (cap(walks, own.terms().num_terms()), cap(walks, w.terms().num_terms()));
                let (mut a, mut b) = (
                    own.terms().search(Counted { re: regex, steps: &sa, cap: ca }).into_stream()?,
                    w.terms().search(Counted { re: regex, steps: &sb, cap: cb }).into_stream()?,
                );
                let (mut more_a, mut more_b) = (a.advance(), b.advance());
                let mut n = 0u64;
                while (more_a || more_b) && n <= room {
                    n += 1;
                    let take_own = match (more_a, more_b) {
                        (true, true) => match a.key().cmp(b.key()) {
                            std::cmp::Ordering::Less => true,
                            std::cmp::Ordering::Greater => false,
                            std::cmp::Ordering::Equal => {
                                more_b = b.advance();
                                true
                            }
                        },
                        (true, false) => true,
                        _ => false,
                    };
                    let mut full = false;
                    if let Some((lists, words, lease)) = &mut kept {
                        let bud = keep.expect("kept words have a budget");
                        if let Some(words) = words {
                            let key = if take_own { a.key() } else { b.key() };
                            let (bytes, ends) = &mut words[g];
                            match bud.room(lease, bytes, key.len()) && bud.room(lease, ends, 1) {
                                true => {
                                    bytes.extend_from_slice(key);
                                    ends.push(bytes.len() as u32);
                                }
                                false => full = true,
                            }
                        }
                        // `testing::walk_room`: no room after that many kept own words of the field.
                        let hook = walks.2.load(Relaxed);
                        let over = hook > 0 && lists.iter().map(Vec::len).sum::<usize>() as u64 >= hook;
                        if take_own && !full {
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
                        more_b = b.advance();
                        continue;
                    }
                    if full {
                        kept = None; // its bytes go back now; the count goes on
                        walks.add(NO_ROOM, 1);
                    }
                    more_a = a.advance();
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
        if sum > u64::from(MAX_WORDS) {
            return Err(tantivy::TantivyError::InvalidArgument(format!("{TANTIVY_LIMIT} {sum}")));
        }
    }
    Ok(Walk::Legal(kept.map(|(own, keys, lease)| Plan { own, keys, _lease: lease })))
}

/// The union of the lists of the words of one group in one field of one segment (see the module doc).
struct Union {
    /// One word: its list with positions.
    one: Option<SegmentPostings>,
    /// Several words: the documents of all of them.
    docs: Option<BitSet>,
    /// The words in fewer than `SPARSE` documents: (document, position), sorted, each once; `at`: the first pair of a
    /// document not passed yet.
    sparse: Vec<(DocId, u32)>,
    at: usize,
    /// The other words: their lists.
    dense: Vec<SegmentPostings>,
}

impl Union {
    fn len(&self) -> u64 {
        match (&self.one, &self.docs) {
            (Some(l), _) => u64::from(l.doc_freq()),
            (None, Some(d)) => d.len() as u64,
            _ => 0,
        }
    }
}

/// The bytes of a bit set for documents up to `max` (Tantivy: one `u64` for 64 of them).
pub(crate) fn bitset_bytes(max: u32) -> usize {
    (max as usize).div_ceil(64) * 8
}

/// Makes the union of `infos` (one or more words of one field). None: no room.
fn union(inv: &InvertedIndexReader, max_doc: u32, infos: &[TermInfo], budget: Budget<'_>, lease: &mut Lease, walks: &Walks) -> tantivy::Result<Option<Union>> {
    let mut u = Union { one: None, docs: None, sparse: Vec::new(), at: 0, dense: Vec::new() };
    if let [info] = infos {
        if !budget.grow(lease, crate::fast::CURSOR_BYTES) {
            return Ok(None);
        }
        u.one = Some(inv.read_postings_from_terminfo(info, IndexRecordOption::WithFreqsAndPositions)?);
        return Ok(Some(u));
    }
    if !budget.grow(lease, bitset_bytes(max_doc)) {
        return Ok(None);
    }
    let mut docs = BitSet::with_max_value(max_doc);
    let mut block: Option<BlockSegmentPostings> = None;
    let mut pos = Vec::new();
    for info in infos {
        if info.doc_freq < SPARSE {
            walks.add(WHOLE, 1);
            let mut l = inv.read_postings_from_terminfo(info, IndexRecordOption::WithFreqsAndPositions)?;
            while l.doc() != TERMINATED {
                let d = l.doc();
                docs.insert(d);
                pos.clear();
                if !budget.room(lease, &mut pos, l.term_freq() as usize) || !budget.room(lease, &mut u.sparse, l.term_freq() as usize) {
                    return Ok(None);
                }
                l.positions(&mut pos);
                u.sparse.extend(pos.iter().map(|p| (d, *p)));
                l.advance();
            }
            continue;
        }
        if !budget.room(lease, &mut u.dense, 1) || !budget.grow(lease, crate::fast::CURSOR_BYTES) {
            return Ok(None);
        }
        walks.add(CURSORS, 1);
        // The documents first, by blocks (no positions), then the list with positions as a cursor.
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
            ds.iter().for_each(|d| {
                docs.insert(*d);
            });
            b.advance();
        }
        u.dense.push(inv.read_postings_from_terminfo(info, IndexRecordOption::WithFreqsAndPositions)?);
    }
    u.sparse.sort_unstable();
    u.sparse.dedup();
    u.docs = Some(docs);
    Ok(Some(u))
}

/// Every document of a field that `keep` takes and in which, at some start `s`, every requirement `i` (offset
/// `offsets[i]`, group `group[i]`) has at `s + offset` one of the words `infos[group]` (term infos of `inv`), with
/// its starts (sorted; only the first when `first_only`). `found` returns false to stop. A group with no word: no
/// match. Ok(false): no room (in `lease`, of `budget`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn matches(
    inv: &InvertedIndexReader,
    max_doc: u32,
    offsets: &[u32],
    group: &[usize],
    infos: &[&[TermInfo]],
    first_only: bool,
    keep: impl Fn(DocId) -> bool,
    budget: Budget<'_>,
    lease: &mut Lease,
    walks: &Walks,
    mut found: impl FnMut(DocId, &[u32]) -> bool,
) -> tantivy::Result<bool> {
    if infos.iter().any(|i| i.is_empty()) {
        return Ok(true);
    }
    let mut unions = Vec::new();
    if !budget.room(lease, &mut unions, infos.len()) {
        return Ok(false);
    }
    for i in infos {
        match union(inv, max_doc, i, budget, lease, walks)? {
            Some(u) => unions.push(u),
            None => return Ok(false),
        }
    }
    let mut places: Vec<Vec<u32>> = Vec::new();
    if !budget.room(lease, &mut places, unions.len()) {
        return Ok(false);
    }
    places.resize_with(unions.len(), Vec::new);
    let mut starts: Vec<u32> = Vec::new();
    // The candidates: the documents of a group of one word with the shortest list, or else of the smallest bit set
    // (a copy, reserved), tested against every other group.
    let lead = (0..unions.len()).filter(|g| unions[*g].one.is_some()).min_by_key(|g| unions[*g].len());
    let mut from_bits = match lead {
        Some(_) => None,
        None => {
            let g = (0..unions.len()).min_by_key(|g| unions[*g].len()).expect("a phrase has requirements");
            if !budget.grow(lease, bitset_bytes(max_doc)) {
                return Ok(false);
            }
            Some(BitSetDocSet::from(unions[g].docs.clone().expect("a group of several words has its bit set")))
        }
    };
    let mut target = match (lead, &mut from_bits) {
        (Some(g), _) => unions[g].one.as_ref().expect("a lead of one word").doc(),
        (None, Some(b)) => b.doc(),
        _ => unreachable!(),
    };
    let next = |unions: &mut Vec<Union>, from_bits: &mut Option<BitSetDocSet>, at_least: Option<DocId>| match (lead, from_bits, at_least) {
        (Some(g), _, None) => unions[g].one.as_mut().expect("a lead of one word").advance(),
        (Some(g), _, Some(d)) => {
            let l = unions[g].one.as_mut().expect("a lead of one word");
            if l.doc() < d { l.seek(d) } else { l.doc() }
        }
        (None, Some(b), None) => b.advance(),
        (None, Some(b), Some(d)) => b.seek(d),
        (None, None, _) => TERMINATED,
    };
    'docs: while target != TERMINATED {
        // Every group of one word at `target`, or the next candidate at or after the document one of them is at.
        for g in 0..unions.len() {
            if let Some(l) = &mut unions[g].one {
                let d = if l.doc() < target { l.seek(target) } else { l.doc() };
                if d > target {
                    target = if d == TERMINATED { TERMINATED } else { next(&mut unions, &mut from_bits, Some(d)) };
                    continue 'docs;
                }
            }
        }
        if !unions.iter().all(|u| u.docs.as_ref().is_none_or(|b| b.contains(target))) || !keep(target) {
            target = next(&mut unions, &mut from_bits, None);
            continue;
        }
        // The positions of each group in the document.
        for (u, out) in unions.iter_mut().zip(places.iter_mut()) {
            out.clear();
            if let Some(l) = &mut u.one {
                if !budget.room(lease, out, l.term_freq() as usize) {
                    return Ok(false);
                }
                l.positions(out);
                continue;
            }
            while u.at < u.sparse.len() && u.sparse[u.at].0 < target {
                u.at += 1;
            }
            let n = u.sparse[u.at..].iter().take_while(|x| x.0 == target).count();
            if !budget.room(lease, out, n) {
                return Ok(false);
            }
            out.extend(u.sparse[u.at..u.at + n].iter().map(|x| x.1));
            let mut sources = usize::from(n > 0);
            for l in u.dense.iter_mut() {
                let d = if l.doc() < target { l.seek(target) } else { l.doc() };
                if d == target {
                    if !budget.room(lease, out, l.term_freq() as usize) {
                        return Ok(false);
                    }
                    l.append_positions_with_offset(0, out);
                    sources += 1;
                }
            }
            if sources > 1 {
                out.sort_unstable();
                out.dedup();
            }
        }
        // The requirement with the fewest places leads the compare of positions.
        let first = (0..offsets.len()).min_by_key(|i| places[group[*i]].len()).expect("a phrase has requirements");
        let o0 = offsets[first];
        starts.clear();
        if !budget.room(lease, &mut starts, places[group[first]].len()) {
            return Ok(false);
        }
        for q in &places[group[first]] {
            let Some(s) = q.checked_sub(o0) else { continue };
            if offsets.iter().zip(group).all(|(o, g)| s.checked_add(*o).is_some_and(|x| places[*g].binary_search(&x).is_ok())) {
                starts.push(s);
                if first_only {
                    break;
                }
            }
        }
        starts.sort_unstable();
        if !starts.is_empty() && !found(target, &starts) {
            return Ok(true);
        }
        target = next(&mut unions, &mut from_bits, None);
    }
    Ok(true)
}

/// The documents of field `inv` that match the requirements from the kept own words of `plan`: today's answer of the
/// own text, with no walk of the word list. Deleted documents too, as Tantivy's lists keep them until a merge (the
/// collectors drop them): an AND asks its later conditions where this one has a document, deleted or not, as the
/// store with pieces off does (D320). None: no room.
pub(crate) fn own_docs(seg: &tantivy::SegmentReader, inv: &InvertedIndexReader, p: &Pattern, plan: &Plan, budget: Budget<'_>, walks: &Walks) -> tantivy::Result<Option<(BitSet, Lease)>> {
    let mut lease = budget.lease();
    if !budget.grow(&mut lease, bitset_bytes(seg.max_doc())) {
        return Ok(None);
    }
    let mut out = BitSet::with_max_value(seg.max_doc());
    let mut infos: Vec<&[TermInfo]> = Vec::new();
    if !budget.room(&mut lease, &mut infos, plan.own.len()) {
        return Ok(None);
    }
    infos.extend(plan.own.iter().map(Vec::as_slice));
    let all = matches(inv, seg.max_doc(), &p.offsets, &p.group, &infos, true, |_| true, budget, &mut lease, walks, |d, _| {
        out.insert(d);
        true
    })?;
    if !all {
        return Ok(None);
    }
    walks.add(ANSWERED, 1);
    // The answer keeps its reservation: the scorer that holds it holds the lease (`scan::Kept`).
    Ok(Some((out, lease)))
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
