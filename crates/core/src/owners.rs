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
//!
//! A PACKED span (ANU-157, docs/pack-design.md 7.2; the test format only) has no text in its document: its two
//! numbers (`pk_pack`, `pk_row`) name a row of a pack of the snapshot, and `whole`, `start` and `text` take both texts
//! from there (packs.rs). A resolver gets the packs of the snapshot that it reads when it is made: a packed span with
//! no such pack is an error, never an empty text.

use std::borrow::Cow;
use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use tantivy::columnar::Column;
use tantivy::schema::document::{DeserializeError, DocumentDeserialize, DocumentDeserializer};
use tantivy::schema::{Field, IndexRecordOption, OwnedValue, Value as _};
use tantivy::store::StoreReader;
use tantivy::index::SegmentId;
use tantivy::{DocId, DocSet, SegmentReader, TantivyDocument, TERMINATED};

use crate::packs::{Frames, Set, CALL_FRAMES};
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

thread_local! {
    /// input, output, attributes, events: the fields `OwnTexts` looks for, set from the store right before each read.
    /// Not one value for the process: an upgrade reads a store of an older format, where a field can have another
    /// number, and the text of an output then came back as the input (ANU-118).
    static TEXT_FIELDS: std::cell::Cell<Option<[Field; 4]>> = const { std::cell::Cell::new(None) };
}

impl DocumentDeserialize for OwnTexts {
    fn deserialize<'de, D: DocumentDeserializer<'de>>(mut d: D) -> std::result::Result<OwnTexts, DeserializeError> {
        let fields = TEXT_FIELDS.get();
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
    /// `get_trace`: the numbers of the pieces that a document of the trace needs and does not own (`need`), and how many
    /// places of the texts not put together yet ask for each.
    needed: HashMap<u64, usize>,
    /// `get_trace`: those pieces, from the documents it read, by (hour, number), each until the last text that needs it
    /// is put together. The owners are looked up here, never in the doc store.
    known: Option<HashMap<(i64, u64), Arc<str>>>,
    /// The packs of the snapshot that this resolver reads (packs.rs), the two columns of each segment that has a packed
    /// document, and the frames that are kept between the rows.
    packs: Arc<Set>,
    pk: HashMap<SegmentId, Option<[Column<u64>; 2]>>,
    frames: Frames,
}

impl<'a> Texts<'a> {
    /// `packs`: the packs of the snapshot whose segments are read, taken together with its searcher
    /// (`Store::spans`). `Set::none()` only where no snapshot of a store is read.
    pub(crate) fn new(fs: Fields, segs: Cow<'a, [SegmentReader]>, limit: usize, counts: Counts, packs: Arc<Set>) -> Texts<'a> {
        let limit = testing::OWNER_CACHE.get().unwrap_or(limit);
        Texts { fs, segs, limit, counts, recipes: HashMap::new(), stores: HashMap::new(), maps: HashMap::new(), map_bytes: 0, cache: HashMap::new(), used: BTreeMap::new(), cache_bytes: 0, tick: 0, needed: HashMap::new(), known: None, packs, pk: HashMap::new(), frames: Frames::new(CALL_FRAMES) }
    }

    /// For `get_trace`: owners only among the documents given to `keep_own`, after `need` saw every document.
    pub(crate) fn of_trace(fs: Fields, counts: Counts, packs: Arc<Set>) -> Texts<'static> {
        let mut t = Texts::new(fs, Cow::Owned(Vec::new()), 0, counts, packs);
        t.known = Some(HashMap::new());
        t
    }

    /// With these kept frames: another limit, or those that another resolver of the same call and snapshot kept
    /// (`into_frames`).
    pub(crate) fn with_frames(mut self, frames: Frames) -> Texts<'a> {
        self.frames = frames;
        self
    }

    pub(crate) fn into_frames(self) -> Frames {
        self.frames
    }

    /// The order in which a reader of many spans asks for them, so that it opens each block and each frame as few times
    /// as it can (gate 4): the live ones first, in the order of the doc store (`at`: the place there); then the
    /// packed ones, by pack and row, because the rows of a frame follow each other.
    pub(crate) fn place<P>(&mut self, seg: &SegmentReader, doc: DocId, at: P) -> Result<(Option<(u64, u64)>, P)> {
        Ok((self.packed(seg, doc)?, at))
    }

    /// The pack and the row of a packed document (docs/pack-design.md section 4). None: its texts are in the index.
    /// A schema with no packs asks nothing; a segment with no packed document is asked once.
    pub(crate) fn packed(&mut self, seg: &SegmentReader, doc: DocId) -> Result<Option<(u64, u64)>> {
        if self.fs.pk.is_none() {
            return Ok(None);
        }
        let id = seg.segment_id();
        if !self.pk.contains_key(&id) {
            let ff = seg.fast_fields();
            let columns = [ff.u64(f::PK_PACK)?, ff.u64(f::PK_ROW)?];
            self.pk.insert(id, columns.iter().any(|c| c.values.num_vals() > 0).then_some(columns));
        }
        let Some([pack, row]) = &self.pk[&id] else { return Ok(None) };
        match (pack.first(doc), row.first(doc)) {
            (None, None) => Ok(None),
            (Some(pack), Some(row)) => Ok(Some((pack, row))),
            _ => Err(damaged(format!("document {doc} of segment {} has one of the two numbers of a packed span and not the other", id.short_uuid_string()))),
        }
    }

    /// A text of the document is not all in the document: it has a pointer, or the span is packed. Such a document
    /// is read with `whole`.
    pub(crate) fn apart(&mut self, seg: &SegmentReader, doc: DocId) -> Result<bool> {
        Ok(self.packed(seg, doc)?.is_some() || self.pointed(seg, doc)?.contains(&true))
    }

    /// The two texts of a packed document, from its row. `d`: the stored document, which must have no text of its own
    /// (rule I4): a document with both would have two texts, and only one can be the answer.
    /// `chars`: only the first so many characters of each.
    fn packed_texts(&mut self, d: &TantivyDocument, (pack, row): (u64, u64), chars: Option<usize>) -> Result<[String; 2]> {
        let fs = self.fs;
        let (trace, span) = (id_of(d, fs.trace_id), id_of(d, fs.span_id));
        if d.get_first(fs.input).is_some() || d.get_first(fs.output).is_some() {
            return Err(damaged(format!("span {span:?} of trace {trace:?} is packed (pack {pack}, row {row}) and its document has a text too")));
        }
        self.row_texts((pack, row), chars, &trace, &span)
    }

    /// The two texts of a row of a pack, whole or the first `chars` characters of each. No document is read: the
    /// caller has the numbers from `packed`, and names the span for an error.
    pub(crate) fn row_texts(&mut self, (pack, row): (u64, u64), chars: Option<usize>, trace: &str, span: &str) -> Result<[String; 2]> {
        self.packs.texts(pack, row, chars, &mut self.frames).map_err(|e| match e {
            Error::Io(e) => Error::Io(std::io::Error::new(e.kind(), format!("{e} (asked for span {span:?} of trace {trace:?})"))),
            other => other,
        })
    }

    /// The export has passed every hour of this segment: it is no owner any more.
    pub(crate) fn forget_segment(&mut self, id: SegmentId) {
        self.segs.to_mut().retain(|s| s.segment_id() != id);
        self.stores.remove(&id);
        (self.maps, self.map_bytes) = (HashMap::new(), 0); // the maps name segments by their place in `segs`
    }

    /// Between two spans of a page: the unpacked blocks of owners (one for each segment that a span asked) stay a few.
    pub(crate) fn keep_few_stores(&mut self) {
        if self.stores.len() > 4 {
            self.stores.clear();
        }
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

    /// `get_trace`, for each document of the trace before it reads the first one: notes the pieces that its texts with
    /// a pointer need and that it does not own itself, in either text (D611; `build` finds the others in the document).
    /// True: a text of it has a pointer.
    pub(crate) fn need(&mut self, seg: &SegmentReader, doc: DocId) -> Result<bool> {
        if self.packed(seg, doc)?.is_some() {
            return Ok(true); // read with `whole`: it needs no piece of another document
        }
        let pointed = self.pointed(seg, doc)?;
        if pointed == [false; 2] {
            return Ok(false);
        }
        let r = self.recipes(seg)?.expect("a text with a pointer has a recipe");
        let own: Vec<std::ops::Range<u64>> = r.p.iter().flat_map(|p| p.values_for_doc(doc)).map(cut::run_of).collect();
        for w in (0..2).filter(|w| pointed[*w]) {
            let numbers = r.r[w].values_for_doc(doc).flat_map(cut::run_of);
            numbers.filter(|n| !own.iter().any(|run| run.contains(n))).for_each(|n| *self.needed.entry(n).or_default() += 1);
        }
        Ok(true)
    }

    /// `get_trace`: keeps the own pieces of a document that it read that other documents need.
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
            // A text with no own piece is plain (one value, written whole) or of pointers only: no piece to keep.
            if own[w].is_empty() {
                continue;
            }
            if own[w].len() != vals[w].len() {
                return Err(damaged(format!("span {:?} of trace {:?} owns {} pieces of its {} and has {} values", id_of(d, self.fs.span_id), id_of(d, self.fs.trace_id), own[w].len(), ["input", "output"][w], vals[w].len())));
            }
            for (n, v) in own[w].iter().zip(&vals[w]).filter(|(n, _)| self.needed.contains_key(n)) {
                known.insert((hour, *n), Arc::from(*v));
                testing::TRACE_KEPT.set(testing::TRACE_KEPT.get() + 1);
            }
        }
        Ok(())
    }

    /// `d`, the stored document `doc` of `seg`, with its two texts whole: as it is when no text of it has a
    /// pointer; else a document with every stored value of `d` in its order but for the fields of pieces, and each
    /// text as one value in the place of its first value (`with_texts`). An owner is read once for the document.
    pub(crate) fn whole(&mut self, seg: &SegmentReader, doc: DocId, d: TantivyDocument) -> Result<TantivyDocument> {
        if let Some(at) = self.packed(seg, doc)? {
            let texts = self.packed_texts(&d, at, None)?;
            return Ok(with_texts(&self.fs, &d, texts.each_ref().map(String::as_str)));
        }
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
        Ok(with_texts(&self.fs, &d, texts.each_ref().map(String::as_str)))
    }

    /// The whole text `which` of the stored document `doc` of `seg`, as one `String`: for the reference scan of the
    /// tests only (scan_reference.rs). The scan of the product reads a text as a stream (owner_stream.rs).
    #[cfg(any(test, feature = "test-pieces-by-hand"))]
    pub(crate) fn text<'d>(&mut self, seg: &SegmentReader, doc: DocId, d: &'d TantivyDocument, which: usize) -> Result<Cow<'d, str>> {
        if let Some(at) = self.packed(seg, doc)? {
            let [input, output] = self.packed_texts(d, at, None)?;
            return Ok(Cow::Owned(if which == 0 { input } else { output }));
        }
        match self.pointed(seg, doc)?[which] {
            false => Ok(self.fs.text(d, which)),
            true => Ok(self.build(seg, doc, d, &[which], None)?.remove(0).into()),
        }
    }

    /// The first `n` characters of text `which` (5.3). Up to `KEPT_PREVIEW_CHARS` characters: from the stored
    /// preview when there is one (a pointer starts inside the first 200 characters), else from the values of the
    /// document (no pointer starts inside them), with no owner read. More: the owners of the pieces that hold them.
    pub(crate) fn start(&mut self, seg: &SegmentReader, doc: DocId, d: &TantivyDocument, which: usize, n: usize) -> Result<String> {
        // A packed span has no preview in its document and none in its pack (docs/pack-design.md 7.3): its row is read.
        if let Some(at) = self.packed(seg, doc)? {
            let [input, output] = self.packed_texts(d, at, Some(n))?;
            return Ok(if which == 0 { input } else { output });
        }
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
            // A text with no own piece: a plain text of the document (one value, written whole: it has no piece
            // number, the review of 3b-1), or a text of pointers only (no value). A text that is put together here
            // and has a value but no own piece is damaged: the value would be lost from it.
            if own[w].is_empty() {
                if which.contains(&w) && !vals[w].is_empty() {
                    return Err(damaged(format!("span {span:?} of trace {trace:?}: its {} has a recipe and no own piece, and {} values", ["input", "output"][w], vals[w].len())));
                }
                continue;
            }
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
            let end = d.get_first(fs.r_end[plans[k].which]).and_then(|v| v.as_str());
            // A whole text has every piece now: its string gets exactly its bytes (D611).
            let room = match chars {
                None => plans[k].recipe.iter().zip(&plans[k].slots).map(|(n, slot)| mine.get(n).copied().or(slot.as_deref()).map_or(0, str::len)).sum::<usize>() + end.map_or(0, str::len),
                Some(_) => 0,
            };
            let (mut text, mut have) = (String::with_capacity(room), 0usize); // characters, when they are counted
            for i in 0..plans[k].recipe.len() {
                if chars.is_some_and(|c| have >= c) {
                    break;
                }
                let n = plans[k].recipe[i];
                let piece: &str = match mine.get(&n) {
                    Some(v) => v,
                    None => {
                        if plans[k].slots[i].is_none() {
                            let run = plans[k].owner_of[i].expect("looked up above");
                            asked[k].insert((run.seg, run.doc));
                            plans[k].slots[i] = self.cached(n);
                            if plans[k].slots[i].is_none() {
                                self.read_owner((run.seg, run.doc), &mut plans[k..k + 1])?;
                            }
                        }
                        plans[k].slots[i].as_deref().expect("read above")
                    }
                };
                text.push_str(piece);
                if chars.is_some() {
                    have += piece.chars().count();
                }
            }
            if chars.is_none_or(|c| have < c) {
                text.push_str(end.unwrap_or_default());
            }
            if let Some((cut, _)) = chars.and_then(|c| text.char_indices().nth(c)) {
                text.truncate(cut);
            }
            count(&self.counts, 2, asked[k].len());
            count(&self.counts, 4, text.len());
            count(&self.counts, 5, 1);
            out.push(text);
        }
        if let Some(known) = &mut self.known {
            // Every place that asked for a piece has it now. The last one lets it go: so the pieces that are kept and
            // the texts of the answer are together never more than the whole answer (D611).
            for n in plans.iter().flat_map(|p| p.pointers.iter().map(|i| p.recipe[*i])) {
                if let Entry::Occupied(mut left) = self.needed.entry(n) {
                    *left.get_mut() -= 1;
                    if *left.get() == 0 {
                        left.remove();
                        known.remove(&(hour, n));
                    }
                }
            }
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
        TEXT_FIELDS.set(Some([self.fs.input, self.fs.output, self.fs.attributes, self.fs.events]));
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
pub(crate) fn with_texts(fs: &Fields, d: &TantivyDocument, texts: [&str; 2]) -> TantivyDocument {
    let mut out = TantivyDocument::default();
    let mut done = [false; 2];
    let mut put = |out: &mut TantivyDocument, w: usize| {
        if !std::mem::replace(&mut done[w], true) && !texts[w].is_empty() {
            out.add_text([fs.input, fs.output][w], texts[w]);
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

#[cfg(test)]
mod tests {
    use crate::store::testing::{self, HandPiece, HandText};
    use crate::{Durability, Options, SearchQuery, Span, Store};

    /// What the reads of change 3b-1 do on a store laid out by hand in the shape of `real-lmcache`, and on its control
    /// store with whole texts: stored documents read, column visits, owner documents asked for and read (cache
    /// misses), and the blocks and bytes that the reads unpack (Tantivy's block rule, `disk::unpacked`, blocks of 1
    /// MB). Counts, never times. The shape only (never a text of the data set): 767 traces of 63 spans on average,
    /// 94% of the cut text pointers, pieces of about 1 KB (`results/pieces-1f-real-lmcache.json`). Here: 8 traces of
    /// 60 spans in one hour each; the input of span i points to the input piece and the output piece of every span
    /// before it and has one piece of its own (a chat that sends its whole history), its output is one own piece.
    /// Each piece is 1,000 bytes of made-up words.
    ///
    /// `OWNERS_OUT=<file> cargo test --release -p magpiedb --lib owners::tests::counts_of_the_shape_of_real_lmcache -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn counts_of_the_shape_of_real_lmcache() {
        const TRACES: u64 = 8;
        const SPANS: u64 = 60;
        let piece = |tag: &str| -> String {
            let mut t: String = (0..200).map(|w| format!("{tag}w{w} ")).collect();
            t.truncate(999);
            t + " "
        };
        let dirs = ["hand", "control"].map(|k| std::env::temp_dir().join(format!("magpie-owners-measure-{k}-{}", std::process::id())));
        let opts = Options { commit_interval: None, durability: Durability::None, pieces: false, ..Default::default() };
        let stores: Vec<Store> = dirs
            .iter()
            .map(|d| {
                let _ = std::fs::remove_dir_all(d);
                Store::open(d, opts.clone()).unwrap()
            })
            .collect();
        let number = |t: u64, i: u64, which: u64| 1 + t * 1_000 + i * 2 + which; // the own piece of span i of trace t
        for t in 0..TRACES {
            let mut spans = Vec::new();
            for i in 0..SPANS {
                let mut s = Span::new(format!("t{t}"), format!("s{i:02}"), "model_generation", t as i64 * 3_600_000 + i as i64);
                s.ended_at = Some(s.started_at + 1);
                let mut layout = HandText { first: number(t, i, 0), pieces: Vec::new() };
                for j in 0..i {
                    for which in 0..2 {
                        let p = piece(&format!("t{t}s{j}{}", ["i", "o"][which as usize]));
                        s.input.push_str(&p);
                        layout.pieces.push(HandPiece::Pointer(number(t, j, which), p.len()));
                    }
                }
                let own = piece(&format!("t{t}s{i}i"));
                s.input.push_str(&own);
                layout.pieces.push(HandPiece::Own(own.len()));
                s.output = piece(&format!("t{t}s{i}o"));
                let out = HandText { first: number(t, i, 1), pieces: vec![HandPiece::Own(s.output.len())] };
                testing::BY_HAND.with_borrow_mut(|m| m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(layout), Some(out)]));
                spans.push(s);
            }
            stores[0].write(spans.clone()).unwrap();
            testing::BY_HAND.with_borrow_mut(|m| m.clear());
            stores[1].write(spans).unwrap();
            for st in &stores {
                st.commit().unwrap();
            }
        }
        let mut out = serde_json::Map::new();
        for (st, kind) in stores.iter().zip(["laid out by hand, with pointers", "control, whole texts"]) {
            let s = st.searcher();
            let mut calls = serde_json::Map::new();
            let mut measure = |name: &str, call: &dyn Fn()| {
                let before = testing::owner_counts(st);
                testing::DOC_READS.set(Some(Vec::new()));
                call();
                let reads = testing::DOC_READS.take().unwrap();
                let after = testing::owner_counts(st);
                let addrs: Vec<tantivy::DocAddress> = reads.iter().map(|(seg, doc)| tantivy::DocAddress::new(*seg, *doc)).collect();
                let blocks = crate::disk::unpacked(&s, &addrs, &[1 << 20]);
                let names = testing::OWNER_NAMES;
                let mut row = serde_json::Map::new();
                row.insert("stored_documents_read".into(), reads.len().into());
                for (i, n) in names.iter().enumerate() {
                    row.insert(n.to_string(), (after[i] - before[i]).into());
                }
                row.insert("blocks_unpacked".into(), blocks[0]["blocks_unpacked"].clone());
                row.insert("MB_unpacked".into(), (blocks[0]["bytes_unpacked"].as_u64().unwrap() as f64 / 1e6).into());
                calls.insert(name.to_string(), row.into());
            };
            for i in [1, 30, 59] {
                measure(&format!("get_span of span {i} of a trace (its input points to {} pieces of {i} spans)", 2 * i), &|| drop(st.get_span("t3", &format!("s{i:02}")).unwrap()));
            }
            for n in [200, 201] {
                measure(&format!("search_query, the page of the 50 newest spans with previews of {n} characters"), &|| drop(st.search_query(&SearchQuery { limit: 50, preview_chars: Some(n), ..Default::default() }).unwrap()));
            }
            let before = testing::owner_counts(st);
            let trace = st.get_trace("t3").unwrap();
            let after = testing::owner_counts(st);
            calls.insert("get_trace of one trace of 60 spans (no doc store read but its 60 documents)".into(), serde_json::json!({"spans": trace.len(), "column visits": after[0] - before[0], "cache misses: owner documents read": after[3] - before[3], "bytes put together": after[4] - before[4]}));
            calls.insert("disk_bytes".into(), st.disk_bytes().unwrap().into());
            out.insert(kind.to_string(), calls.into());
        }
        let result = serde_json::json!({
            "what": "Counts of the reads of change 3b-1 (ANU-72) on a store laid out by hand in the shape of real-lmcache and on its control store with whole texts. No times. crates/core/src/owners.rs, test counts_of_the_shape_of_real_lmcache.",
            "shape": "8 traces of 60 spans, one hour each; the input of span i = pointers to the input piece and the output piece of each span before it, then one own piece of 1,000 bytes; its output = one own piece of 1,000 bytes. Made-up words. The shape of real-lmcache (results/pieces-1f-real-lmcache.json: 767 traces, 48,034 spans, 94% of cut text pointers), not its text.",
            "options": "zstd 9, doc store blocks of 1 MB (the defaults, D74), Durability::None, a commit after each trace",
            "limits": "One machine. A store made by hand, not by the pointer writer of 3b-2 (no stitches at glued pairs of pointers, no rule 2 of the cut). blocks_unpacked: Tantivy's block rule on the live documents read, each block once per call; MB = 10^6 bytes before compression.",
            "reads": out,
        });
        let text = serde_json::to_string_pretty(&result).unwrap();
        println!("{text}");
        if let Ok(path) = std::env::var("OWNERS_OUT") {
            std::fs::write(path, text + "\n").unwrap();
        }
        drop(stores);
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
