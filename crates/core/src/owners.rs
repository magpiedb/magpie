//! The resolver of owners (ANU-72 build step 3, change 3b-1; docs/DESIGN-PIECES.md 5.1 to 5.3): the whole texts of
//! a stored span whose input or output points to pieces that other spans of its trace and hour own.
//!
//! A text with a pointer has a recipe (`r_in`, `r_out`): the numbers of all its pieces in order. A number of the
//! span's own (`p_in`, `p_out`: as runs, in the order of the values that are not empty) is a value of its own
//! document; any other number is a piece of another live span of the same trace that starts in the same hour (1.4).
//! A text with no recipe, or whose recipe is its own run (a cut text with no pointer: the cut of build step 2
//! writes the recipe for every cut text), is read as before (`Fields::text`, `Fields::text_start`): nothing here is
//! made for it, and a store with no pieces reads what it read.
//!
//! One piece of code for every read (5.1): `get_span`, `get_trace` (in two steps, from the documents it read),
//! the export (with its own list of segments), the previews, the writer's `stored_texts`, the rebuild and the scan
//! search. For one trace and hour the map of its own runs is made once (columns only: `p_in`, `p_out` of each live
//! document of the trace that starts in the hour); the requests of one text are grouped by owner document: an
//! owner is read once for a text, also when the cache is smaller than one piece. A piece with no live owner is an
//! ERROR, never a shorter text (the store is damaged).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use tantivy::columnar::Column;
use tantivy::schema::document::{DeserializeError, DocumentDeserialize, DocumentDeserializer};
use tantivy::schema::{Field, IndexRecordOption, OwnedValue, Value as _};
use tantivy::store::StoreReader;
use tantivy::index::SegmentId;
use tantivy::{DocId, DocSet, SegmentReader, TantivyDocument, TERMINATED};

use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::store::testing;
use crate::trace::KEPT_PREVIEW_CHARS;
use crate::{cut, Error, Result};

/// The byte limit of the cache of pieces (5.1): `get_span`, a long preview, the writer's `stored_texts`, one batch
/// of the scan search.
pub(crate) const CALL_CACHE: usize = 4 << 20;
/// The export (one cache for the whole export).
pub(crate) const EXPORT_CACHE: usize = 64 << 20;
/// A rebuild (one cache for the rebuilds of one commit).
pub(crate) const REBUILD_CACHE: usize = 32 << 20;

/// The counts of the resolver (5.1), each apart: `testing::owner_counts`, `OWNER_NAMES`.
pub(crate) type Counts = Arc<[AtomicU64; 6]>;

pub(crate) fn counts() -> Counts {
    Arc::default()
}

fn count(c: &Counts, i: usize, n: usize) {
    c[i].fetch_add(n as u64, Relaxed);
    testing::OWNERS_DONE[i].fetch_add(n as u64, Relaxed);
}

fn damaged(what: String) -> Error {
    Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("the store is damaged: {what}")))
}

/// The own runs (`p_in`, `p_out`) and the recipes (`r_in`, `r_out`) of the span documents of one segment.
pub(crate) struct Recipes {
    p: [Column<u64>; 2],
    r: [Column<u64>; 2],
    /// A document of the segment has a recipe / owns a piece.
    any_r: bool,
}

impl Recipes {
    /// None: no document of the segment has a piece of its own or a recipe (every segment of a store with no
    /// pieces).
    pub(crate) fn open(seg: &SegmentReader) -> Result<Option<Recipes>> {
        let ff = seg.fast_fields();
        let r = [ff.u64(f::PIECE_COLUMNS[4])?, ff.u64(f::PIECE_COLUMNS[5])?];
        let p = [ff.u64(f::PIECE_COLUMNS[0])?, ff.u64(f::PIECE_COLUMNS[1])?];
        let any_r = r.iter().any(|c| c.values.num_vals() > 0);
        if !any_r && p.iter().all(|c| c.values.num_vals() == 0) {
            return Ok(None);
        }
        Ok(Some(Recipes { p, r, any_r }))
    }

    /// Text `which` of `doc` has a recipe (a value in `r_in` / `r_out`): a candidate of the scan search with its
    /// switch on (gate 2: every cut text, as the cut of build step 2 writes the recipe of each).
    pub(crate) fn has_recipe(&self, doc: DocId, which: usize) -> bool {
        self.any_r && self.r[which].values_for_doc(doc).next().is_some()
    }

    /// Text `which` of `doc` has a pointer: a recipe that is not its own run.
    pub(crate) fn pointed(&self, doc: DocId, which: usize) -> bool {
        self.has_recipe(doc, which) && !self.r[which].values_for_doc(doc).eq(self.p[which].values_for_doc(doc))
    }

    fn own(&self, doc: DocId) -> [Vec<u64>; 2] {
        std::array::from_fn(|w| self.p[w].values_for_doc(doc).flat_map(cut::run_of).collect())
    }

    fn recipe(&self, doc: DocId, which: usize) -> Vec<u64> {
        self.r[which].values_for_doc(doc).flat_map(cut::run_of).collect()
    }
}

/// One own run of a live span of a trace and hour: the numbers `first .. first + count` are the own pieces
/// `base ..` of its text `which`.
#[derive(Clone, Copy)]
struct Run {
    first: u64,
    count: u64,
    seg: u32,
    doc: DocId,
    which: u8,
    base: u32,
}

/// One text in work: its recipe, the places in it of the pieces of other spans, the owner of each such piece (its
/// run in the map of the trace and hour), and the pieces got so far.
struct Plan {
    which: usize,
    recipe: Vec<u64>,
    pointers: Vec<usize>,
    owner_of: Vec<Option<Run>>,
    slots: Vec<Option<Arc<str>>>,
}

/// The values of the two texts of a stored span that are not empty, and nothing else of it: a reader of chosen
/// values, as `export::ParentOf`. The texts come before the attributes and the events (`Fields::to_doc`, and the
/// documents of a rebuild and of the writer by hand keep that order): the read stops there.
struct OwnTexts([Vec<String>; 2]);

/// input, output, attributes, events: the same in every store (the schema of this build).
static TEXT_FIELDS: OnceLock<[Field; 4]> = OnceLock::new();

impl DocumentDeserialize for OwnTexts {
    fn deserialize<'de, D: DocumentDeserializer<'de>>(mut d: D) -> std::result::Result<OwnTexts, DeserializeError> {
        let fields = TEXT_FIELDS.get().copied();
        let mut out = [Vec::new(), Vec::new()];
        while let Some((field, value)) = d.next_field::<OwnedValue>()? {
            let Some(fs) = fields else { break };
            if field == fs[2] || field == fs[3] {
                break;
            }
            if let (Some(w), OwnedValue::Str(s)) = ((0..2).find(|&w| field == fs[w]), value) {
                if !s.is_empty() {
                    out[w].push(s);
                }
            }
        }
        Ok(OwnTexts(out))
    }
}

/// The resolver of the reads of one call (or of one export, one rebuild, one scan batch): the segments where the
/// owners are, the maps of the trace hours it met, a cache of pieces with a byte limit, and its counts.
pub(crate) struct Texts<'a> {
    fs: Fields,
    /// Where owners are looked for: the segments of the commit that the read reads (the export: its own list).
    segs: Cow<'a, [SegmentReader]>,
    limit: usize,
    counts: Counts,
    recipes: HashMap<SegmentId, Option<Arc<Recipes>>>,
    stores: HashMap<SegmentId, StoreReader>,
    maps: HashMap<(String, i64), Arc<Vec<Run>>>,
    map_bytes: usize,
    /// number -> (bytes, the tick of its last use); `used`: tick -> number, the oldest first.
    cache: HashMap<u64, (Arc<str>, u64)>,
    used: BTreeMap<u64, u64>,
    cache_bytes: usize,
    tick: u64,
    /// `get_trace`: the own pieces of the documents it read, by (hour, number). The owners are looked up here,
    /// never in the doc store.
    known: Option<HashMap<(i64, u64), Arc<str>>>,
}

impl<'a> Texts<'a> {
    pub(crate) fn new(fs: Fields, segs: Cow<'a, [SegmentReader]>, limit: usize, counts: Counts) -> Texts<'a> {
        TEXT_FIELDS.get_or_init(|| [fs.input, fs.output, fs.attributes, fs.events]);
        let limit = testing::OWNER_CACHE.get().unwrap_or(limit);
        Texts { fs, segs, limit, counts, recipes: HashMap::new(), stores: HashMap::new(), maps: HashMap::new(), map_bytes: 0, cache: HashMap::new(), used: BTreeMap::new(), cache_bytes: 0, tick: 0, known: None }
    }

    /// For `get_trace`: owners only among the documents given to `keep_own`.
    pub(crate) fn of_trace(fs: Fields, counts: Counts) -> Texts<'static> {
        let mut t = Texts::new(fs, Cow::Owned(Vec::new()), 0, counts);
        t.known = Some(HashMap::new());
        t
    }

    /// The export has passed every hour of this segment: it is no owner any more.
    pub(crate) fn forget_segment(&mut self, id: SegmentId) {
        self.segs.to_mut().retain(|s| s.segment_id() != id);
        self.stores.remove(&id);
        (self.maps, self.map_bytes) = (HashMap::new(), 0); // the maps name segments by their place in `segs`
    }

    pub(crate) fn recipes(&mut self, seg: &SegmentReader) -> Result<Option<Arc<Recipes>>> {
        if let Some(r) = self.recipes.get(&seg.segment_id()) {
            return Ok(r.clone());
        }
        let r = Recipes::open(seg)?.map(Arc::new);
        self.recipes.insert(seg.segment_id(), r.clone());
        Ok(r)
    }

    /// Which texts of `doc` have a pointer: [input, output].
    pub(crate) fn pointed(&mut self, seg: &SegmentReader, doc: DocId) -> Result<[bool; 2]> {
        Ok(match self.recipes(seg)? {
            Some(r) if r.any_r => [r.pointed(doc, 0), r.pointed(doc, 1)],
            _ => [false; 2],
        })
    }

    /// `get_trace`: keeps the own pieces of a document that it read, for the texts of the others.
    pub(crate) fn keep_own(&mut self, seg: &SegmentReader, doc: DocId, d: &TantivyDocument) -> Result<()> {
        let Some(r) = self.recipes(seg)? else { return Ok(()) };
        let own = r.own(doc);
        if own.iter().all(Vec::is_empty) {
            return Ok(());
        }
        let hour = start_of(&self.fs, d).div_euclid(HOUR_MS);
        let vals = own_values(&self.fs, d);
        let known = self.known.as_mut().expect("a resolver of get_trace");
        for w in 0..2 {
            if own[w].len() != vals[w].len() {
                return Err(damaged(format!("span {:?} of trace {:?} owns {} pieces of its {} and has {} values", id_of(d, self.fs.span_id), id_of(d, self.fs.trace_id), own[w].len(), ["input", "output"][w], vals[w].len())));
            }
            for (n, v) in own[w].iter().zip(&vals[w]) {
                known.insert((hour, *n), Arc::from(*v));
            }
        }
        Ok(())
    }

    /// `d`, the stored document `doc` of `seg`, with its two texts whole: as it is when no text of it has a
    /// pointer; else a document with every stored value of `d` in its order but for the fields of pieces, and each
    /// text as one value in the place of its first value (`with_texts`). An owner is read once for the document.
    pub(crate) fn whole(&mut self, seg: &SegmentReader, doc: DocId, d: TantivyDocument) -> Result<TantivyDocument> {
        let pointed = self.pointed(seg, doc)?;
        if pointed == [false; 2] {
            return Ok(d);
        }
        let which: Vec<usize> = (0..2).filter(|w| pointed[*w]).collect();
        let mut built = self.build(seg, doc, &d, &which, None)?.into_iter();
        let texts: [String; 2] = std::array::from_fn(|w| match pointed[w] {
            true => built.next().expect("one text for each"),
            false => self.fs.text(&d, w).into_owned(),
        });
        Ok(with_texts(&self.fs, &d, &texts))
    }

    /// The whole text `which` of the stored document `doc` of `seg`.
    pub(crate) fn text<'d>(&mut self, seg: &SegmentReader, doc: DocId, d: &'d TantivyDocument, which: usize) -> Result<Cow<'d, str>> {
        match self.pointed(seg, doc)?[which] {
            false => Ok(self.fs.text(d, which)),
            true => Ok(self.build(seg, doc, d, &[which], None)?.remove(0).into()),
        }
    }

    /// The first `n` characters of text `which` (5.3). Up to `KEPT_PREVIEW_CHARS` characters: from the stored
    /// preview when there is one (a pointer starts inside the first 200 characters), else from the values of the
    /// document (no pointer starts inside them), with no owner read. More: the owners of the pieces that hold them.
    pub(crate) fn start(&mut self, seg: &SegmentReader, doc: DocId, d: &TantivyDocument, which: usize, n: usize) -> Result<String> {
        if n <= KEPT_PREVIEW_CHARS {
            if let Some(pv) = d.get_first(self.fs.pv[which]).and_then(|v| v.as_str()) {
                return Ok(pv.chars().take(n).collect());
            }
        }
        match self.pointed(seg, doc)?[which] {
            false => Ok(self.fs.text_start(d, which, n)),
            // (Up to 200 characters with no stored preview: no pointer starts inside them, and the walk stops
            // before it reaches one; else the owners give them, and the counts of the reads say so.)
            true => Ok(self.build(seg, doc, d, &[which], Some(n))?.remove(0)),
        }
    }

    /// The texts `which` of a document with a pointer in each, put together by their recipes: the own pieces from
    /// `d`, the others from their owners; the end bytes last. `chars`: only the first so many characters (one text).
    /// For whole texts, every owner that the cache does not give is read first, once for the document, in the
    /// order of the doc store; for the first characters, an owner is read when the walk reaches a piece of it, and
    /// gives every piece of it that the text asks for.
    fn build(&mut self, seg: &SegmentReader, doc: DocId, d: &TantivyDocument, which: &[usize], chars: Option<usize>) -> Result<Vec<String>> {
        let fs = self.fs;
        let r = self.recipes(seg)?.expect("a text with a pointer has a recipe");
        let own = r.own(doc);
        let vals = own_values(&fs, d);
        let (trace, span) = (id_of(d, fs.trace_id), id_of(d, fs.span_id));
        let hour = start_of(&fs, d).div_euclid(HOUR_MS);
        let mut mine: HashMap<u64, &str> = HashMap::new();
        for w in 0..2 {
            if own[w].len() != vals[w].len() {
                return Err(damaged(format!("span {span:?} of trace {trace:?} owns {} pieces of its {} and has {} values", own[w].len(), ["input", "output"][w], vals[w].len())));
            }
            mine.extend(own[w].iter().copied().zip(vals[w].iter().copied()));
        }
        // For each text: its recipe, the places of the pieces of other spans, the owner of each, the pieces got.
        let mut plans: Vec<Plan> = which
            .iter()
            .map(|&w| {
                let recipe = r.recipe(doc, w);
                let pointers: Vec<usize> = (0..recipe.len()).filter(|i| !mine.contains_key(&recipe[*i])).collect();
                Plan { which: w, slots: vec![None; recipe.len()], owner_of: vec![None; recipe.len()], recipe, pointers }
            })
            .collect();
        let lost = |n: u64, w: usize| damaged(format!("piece {n} of the {} of span {span:?} of trace {trace:?} has no live owner in its trace and hour", ["input", "output"][w]));
        if let Some(known) = &self.known {
            // `get_trace`: the owners are documents it read.
            for p in &mut plans {
                for &i in &p.pointers {
                    p.slots[i] = Some(known.get(&(hour, p.recipe[i])).cloned().ok_or_else(|| lost(p.recipe[i], p.which))?);
                }
            }
        } else if plans.iter().any(|p| !p.pointers.is_empty()) {
            let map = self.map(&trace, hour)?;
            for p in &mut plans {
                for &i in &p.pointers {
                    let n = p.recipe[i];
                    let at = map.partition_point(|run| run.first <= n);
                    p.owner_of[i] = Some(at.checked_sub(1).map(|a| map[a]).filter(|run| n < run.first + run.count).ok_or_else(|| lost(n, p.which))?);
                }
            }
        }
        count(&self.counts, 1, plans.iter().map(|p| p.pointers.len()).sum());
        // Owners asked for, by text: the different owner documents of the pointer pieces that the read needs.
        let mut asked: Vec<BTreeSet<(u32, DocId)>> = vec![BTreeSet::new(); plans.len()];
        if chars.is_none() {
            let mut misses: BTreeSet<(u32, DocId)> = BTreeSet::new();
            for (k, p) in plans.iter_mut().enumerate() {
                for &i in &p.pointers {
                    let Some(run) = p.owner_of[i] else { continue };
                    asked[k].insert((run.seg, run.doc));
                    if p.slots[i].is_none() {
                        match self.cached(p.recipe[i]) {
                            Some(bytes) => p.slots[i] = Some(bytes),
                            None => drop(misses.insert((run.seg, run.doc))),
                        }
                    }
                }
            }
            for owner in misses {
                self.read_owner(owner, &mut plans)?;
            }
        }
        let mut out = Vec::with_capacity(plans.len());
        for k in 0..plans.len() {
            let (mut text, mut have) = (String::new(), 0usize); // characters, when they are counted
            for i in 0..plans[k].recipe.len() {
                if chars.is_some_and(|c| have >= c) {
                    break;
                }
                let n = plans[k].recipe[i];
                let piece: Arc<str> = match mine.get(&n) {
                    Some(v) => Arc::from(*v),
                    None => {
                        if plans[k].slots[i].is_none() {
                            let run = plans[k].owner_of[i].expect("looked up above");
                            asked[k].insert((run.seg, run.doc));
                            plans[k].slots[i] = self.cached(n);
                            if plans[k].slots[i].is_none() {
                                self.read_owner((run.seg, run.doc), &mut plans[k..k + 1])?;
                            }
                        }
                        plans[k].slots[i].clone().expect("read above")
                    }
                };
                text.push_str(&piece);
                if chars.is_some() {
                    have += piece.chars().count();
                }
            }
            if chars.is_none_or(|c| have < c) {
                if let Some(end) = d.get_first(fs.r_end[plans[k].which]).and_then(|v| v.as_str()) {
                    text.push_str(end);
                }
            }
            if let Some((cut, _)) = chars.and_then(|c| text.char_indices().nth(c)) {
                text.truncate(cut);
            }
            count(&self.counts, 2, asked[k].len());
            count(&self.counts, 4, text.len());
            count(&self.counts, 5, 1);
            out.push(text);
        }
        Ok(out)
    }

    /// Reads one owner document and puts each piece of it that the plans ask for into its slots (every slot of that
    /// owner, in one read), and into the cache.
    fn read_owner(&mut self, (seg, doc): (u32, DocId), plans: &mut [Plan]) -> Result<()> {
        let reader = &self.segs[seg as usize];
        let id = reader.segment_id();
        if !self.stores.contains_key(&id) {
            self.stores.insert(id, reader.get_store_reader(1)?);
        }
        let OwnTexts(vals) = self.stores[&id].get::<OwnTexts>(doc)?;
        count(&self.counts, 3, 1);
        testing::doc_read(seg, doc);
        for p in plans.iter_mut() {
            for i in 0..p.recipe.len() {
                let Some(run) = p.owner_of[i].filter(|r| (r.seg, r.doc) == (seg, doc)) else { continue };
                if p.slots[i].is_some() {
                    continue;
                }
                let place = run.base as u64 + (p.recipe[i] - run.first);
                let Some(v) = vals[run.which as usize].get(place as usize) else {
                    return Err(damaged(format!("piece {} is the own piece {place} of the {} of an owner that has {} pieces there", p.recipe[i], ["input", "output"][run.which as usize], vals[run.which as usize].len())));
                };
                let v: Arc<str> = Arc::from(v.as_str());
                self.keep(p.recipe[i], v.clone());
                p.slots[i] = Some(v);
            }
        }
        Ok(())
    }

    fn cached(&mut self, n: u64) -> Option<Arc<str>> {
        let (bytes, at) = self.cache.get_mut(&n)?;
        self.used.remove(at);
        self.tick += 1;
        *at = self.tick;
        self.used.insert(self.tick, n);
        Some(bytes.clone())
    }

    /// Into the cache; the pieces used longest ago go while it holds more than its limit.
    fn keep(&mut self, n: u64, bytes: Arc<str>) {
        if self.cache.contains_key(&n) {
            return;
        }
        self.tick += 1;
        self.cache_bytes += bytes.len();
        self.cache.insert(n, (bytes, self.tick));
        self.used.insert(self.tick, n);
        while self.cache_bytes > self.limit {
            let Some((_, old)) = self.used.pop_first() else { break };
            if let Some((b, _)) = self.cache.remove(&old) {
                self.cache_bytes -= b.len();
            }
        }
    }

    /// The own runs of the live spans of a trace that start in an hour, from the columns of the segments whose
    /// spans can start in it: once for a trace and hour in a resolver.
    fn map(&mut self, trace: &str, hour: i64) -> Result<Arc<Vec<Run>>> {
        if let Some(m) = self.maps.get(&(trace.to_string(), hour)) {
            return Ok(m.clone());
        }
        let (from, to) = (hour.checked_mul(HOUR_MS), hour.checked_add(1).and_then(|h| h.checked_mul(HOUR_MS)));
        let (mut runs, mut visits) = (Vec::new(), 0);
        for (i, seg) in self.segs.iter().enumerate() {
            let ff = seg.fast_fields();
            let time = ff.i64(f::STARTED_AT)?;
            if time.values.num_vals() == 0 || from.is_some_and(|from| time.max_value() < from) || to.is_some_and(|to| time.min_value() >= to) {
                continue;
            }
            let inv = seg.inverted_index(self.fs.trace_id)?;
            let Some(info) = inv.terms().get(trace.as_bytes())? else { continue };
            let p = [ff.u64(f::PIECE_COLUMNS[0])?, ff.u64(f::PIECE_COLUMNS[1])?];
            let mut list = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = list.doc();
            while doc != TERMINATED {
                // A dead document is no owner: I1 gives a live one, and after a purge a dead one cannot be read.
                if !seg.is_deleted(doc) && time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour) {
                    visits += 1;
                    for (which, column) in p.iter().enumerate() {
                        let mut base = 0u32;
                        for v in column.values_for_doc(doc) {
                            let r = cut::run_of(v);
                            runs.push(Run { first: r.start, count: r.end - r.start, seg: i as u32, doc, which: which as u8, base });
                            base += (r.end - r.start) as u32;
                        }
                    }
                }
                doc = list.advance();
            }
        }
        count(&self.counts, 0, visits);
        runs.sort_unstable_by_key(|r| r.first);
        let bytes = runs.capacity() * std::mem::size_of::<Run>() + trace.len() + 64;
        if self.map_bytes + bytes > self.limit {
            // ponytail: forget every map; an order of use if exports of many big trace hours show it
            (self.maps, self.map_bytes) = (HashMap::new(), 0);
        }
        let map = Arc::new(runs);
        self.map_bytes += bytes;
        self.maps.insert((trace.to_string(), hour), map.clone());
        Ok(map)
    }
}

fn id_of(d: &TantivyDocument, field: Field) -> String {
    d.get_first(field).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

fn start_of(fs: &Fields, d: &TantivyDocument) -> i64 {
    d.get_first(fs.started_at).and_then(|v| v.as_i64()).unwrap_or_default()
}

/// The values of the two texts of a stored document that are not empty: its own pieces, in order (an empty value
/// is a gap).
fn own_values<'d>(fs: &Fields, d: &'d TantivyDocument) -> [Vec<&'d str>; 2] {
    std::array::from_fn(|w| d.get_all([fs.input, fs.output][w]).filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).collect())
}

/// `d` with these two texts: every stored value in its order, but for the fields of pieces that are stored (the
/// values of the texts, the end bytes, the stored previews); each text as one value in the place of the first
/// value of it, or where `Fields::to_doc` puts it (the input before the output, both before the attributes and the
/// events); an empty text has no value.
fn with_texts(fs: &Fields, d: &TantivyDocument, texts: &[String; 2]) -> TantivyDocument {
    let mut out = TantivyDocument::default();
    let mut done = [false; 2];
    let mut put = |out: &mut TantivyDocument, w: usize| {
        if !std::mem::replace(&mut done[w], true) && !texts[w].is_empty() {
            out.add_text([fs.input, fs.output][w], &texts[w]);
        }
    };
    for (field, value) in d.field_values() {
        if field == fs.input || field == fs.r_end[0] {
            put(&mut out, 0);
        } else if field == fs.output || field == fs.r_end[1] {
            put(&mut out, 0);
            put(&mut out, 1);
        } else if fs.pv.contains(&field) {
        } else {
            if field == fs.attributes || field == fs.events {
                put(&mut out, 0);
                put(&mut out, 1);
            }
            out.add_field_value(field, value);
        }
    }
    put(&mut out, 0);
    put(&mut out, 1);
    out
}
