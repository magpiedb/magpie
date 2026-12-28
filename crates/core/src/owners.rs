//! The resolver of owners (ANU-72 build step 3, change 3b-1; docs/DESIGN-PIECES.md 5.1 to 5.3): the whole texts of
//! a stored span whose input or output points to pieces that other spans of its trace and hour own.
//!
//! A text with a pointer has a recipe (`r_in`, `r_out`): the numbers of all its pieces in order. A number of the
//! span's own (`p_in`, `p_out`: as runs, in the order of the values that are not empty) is a value of its own
//! document; any other number is a piece of another live span of the same trace that starts in the same hour (1.4).
//! A text with no recipe, or whose recipe is its own run (a cut text with no pointer: the cut of build step 2
//! writes the recipe for every cut text), is read as before (`Parts::text`, `Parts::text_start`): nothing here is
//! made for it, and a store with no pieces reads what it read.
//!
//! Two ways (5.1). `get_trace` (`read_trace`) has every owner in its answer: it copies a piece out of the finished text
//! that has it, and reads no document twice. Every other read (`Texts`: `get_span`, the export, the previews, the
//! writer's `stored_texts`, the rebuild, the scan search) looks for the owners. For one trace and hour the map of its own
//! runs is made once (columns only: `p_in`, `p_out` of each live document of the trace that starts in the hour), the
//! segment of the reader first and another one only while a piece is not found (on S3 each is a request, F205); the
//! requests of a document are grouped by owner: an owner is read once for it, also when the cache is smaller than one
//! piece. A piece with no live owner is an ERROR in both, never a shorter text (the store is damaged).
//!
//! A PACKED span (ANU-157, docs/pack-design.md 7.2; the test format only) has no text in its document: its two
//! numbers (`pk_pack`, `pk_row`) name a row of a pack of the snapshot, and `whole`, `texts_of`, `start`, `text` and
//! `read_trace` take both texts from there (packs.rs). A resolver gets the packs of the snapshot that it reads when it
//! is made: a packed span with no such pack is an error, never an empty text.

use std::borrow::Cow;
use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use tantivy::columnar::Column;
use tantivy::schema::IndexRecordOption;
use tantivy::store::{SharedBlocks, StoreReader};
use tantivy::index::SegmentId;
use tantivy::{DocAddress, DocId, DocSet, Searcher, SegmentReader, TantivyDocument, TERMINATED};

use crate::packs::{Frames, Set, CALL_FRAMES};
use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::store::testing;
use crate::stored::{first, text, Parts, Stored};
use crate::trace::KEPT_PREVIEW_CHARS;
use crate::{cut, Error, Result, Span};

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

/// The own runs of a trace and hour, by number, in the segments that were `looked` at (their places in the list).
#[derive(Default)]
struct Map {
    runs: Vec<Run>,
    looked: Vec<usize>,
}

impl Map {
    fn find(&self, n: u64) -> Option<Run> {
        let run = self.runs[self.runs.partition_point(|run| run.first <= n).checked_sub(1)?];
        (n < run.first + run.count).then_some(run)
    }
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

/// A place that asks for a piece of an owner document: the owner, the text in `Plan`s, the place in its recipe.
type Ask = ((u32, DocId), usize, usize);

/// The own runs of a stored span: the numbers of each run, the text that has the pieces, the place of the first of them
/// among the values of that text. By number.
struct Mine(Vec<(std::ops::Range<u64>, usize, usize)>);

impl Mine {
    /// An error: a text that has not one value for each of its own pieces.
    fn of(r: &Recipes, doc: DocId, d: &Parts<'_>) -> Result<Mine> {
        let mut runs = Vec::new();
        for (w, column) in r.p.iter().enumerate() {
            let mut base = 0;
            for v in column.values_for_doc(doc) {
                let run = cut::run_of(v);
                let n = (run.end - run.start) as usize;
                runs.push((run, w, base));
                base += n;
            }
            // A text with no own piece is plain (one value, written whole: it has no piece number, the review of 3b-1)
            // or of pointers only (no value).
            if base > 0 && base != d.vals[w].len() {
                return Err(damaged(format!("span {:?} of trace {:?} owns {base} pieces of its {} and has {} values", d.span_id(), d.trace_id(), TEXT[w], d.vals[w].len())));
            }
        }
        runs.sort_unstable_by_key(|run| run.0.start);
        Ok(Mine(runs))
    }

    /// How many pieces of its own text `which` has.
    fn count(&self, which: usize) -> usize {
        self.0.iter().filter(|run| run.1 == which).map(|run| (run.0.end - run.0.start) as usize).sum()
    }

    fn has(&self, which: usize) -> bool {
        self.0.iter().any(|run| run.1 == which)
    }

    /// The text that has piece `n`, and its place among the values there.
    fn find(&self, n: u64) -> Option<(usize, usize)> {
        let (run, which, base) = &self.0[self.0.partition_point(|run| run.0.start <= n).checked_sub(1)?];
        run.contains(&n).then(|| (*which, base + (n - run.start) as usize))
    }
}

const TEXT: [&str; 2] = ["input", "output"];

/// A text that is put together and has a value but no own piece is damaged: the value would be lost from it.
fn no_number(d: &Parts<'_>, which: usize) -> Error {
    damaged(format!("span {:?} of trace {:?}: its {} has a recipe and no own piece, and {} values", d.span_id(), d.trace_id(), TEXT[which], d.vals[which].len()))
}

fn lost(n: u64, which: usize, span: &str, trace: &str) -> Error {
    damaged(format!("piece {n} of the {} of span {span:?} of trace {trace:?} has no live owner in its trace and hour", TEXT[which]))
}

/// Where the owners of a read are looked for.
pub(crate) enum Owners<'a> {
    /// The commit that the read reads, with the unpacked blocks that the readers of its stored documents keep.
    Commit(&'a Searcher),
    /// The export: a list of its own, and its own blocks.
    Segments(Vec<SegmentReader>, Arc<SharedBlocks>),
}

impl Owners<'_> {
    fn segs(&self) -> &[SegmentReader] {
        match self {
            Owners::Commit(s) => s.segment_readers(),
            Owners::Segments(segs, _) => segs,
        }
    }
}

/// The resolver of the reads of one call (or of one export, one rebuild, one scan batch): the segments where the
/// owners are, the maps of the trace hours it met, a cache of pieces with a byte limit, and its counts.
pub(crate) struct Texts<'a> {
    fs: Fields,
    owners: Owners<'a>,
    limit: usize,
    counts: Counts,
    recipes: HashMap<SegmentId, Option<Arc<Recipes>>>,
    /// Of `Owners::Segments`: the readers that are open.
    stores: HashMap<SegmentId, StoreReader>,
    maps: HashMap<(String, i64), Map>,
    map_bytes: usize,
    /// number -> (bytes, the tick of its last use); `used`: tick -> number, the oldest first.
    cache: HashMap<u64, (Arc<str>, u64)>,
    used: BTreeMap<u64, u64>,
    cache_bytes: usize,
    tick: u64,
    /// The packs of the snapshot that this resolver reads (packs.rs), the two columns of each segment that has a packed
    /// document, and the frames that are kept between the rows.
    packs: Arc<Set>,
    pk: HashMap<SegmentId, Option<[Column<u64>; 2]>>,
    frames: Frames,
}

impl<'a> Texts<'a> {
    /// `packs`: the packs of the snapshot whose segments are read, taken together with its searcher
    /// (`Store::spans`). `Set::none()` only where no snapshot of a store is read.
    pub(crate) fn new(fs: Fields, owners: Owners<'a>, limit: usize, counts: Counts, packs: Arc<Set>) -> Texts<'a> {
        let limit = testing::OWNER_CACHE.get().unwrap_or(limit);
        Texts { fs, owners, limit, counts, recipes: HashMap::new(), stores: HashMap::new(), maps: HashMap::new(), map_bytes: 0, cache: HashMap::new(), used: BTreeMap::new(), cache_bytes: 0, tick: 0, packs, pk: HashMap::new(), frames: Frames::new(CALL_FRAMES) }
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
    fn packed_texts(&mut self, d: &Parts<'_>, (pack, row): (u64, u64), chars: Option<usize>) -> Result<[String; 2]> {
        let (trace, span) = (d.trace_id(), d.span_id());
        if d.has_text {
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
        if let Owners::Segments(segs, _) = &mut self.owners {
            segs.retain(|s| s.segment_id() != id);
        }
        self.stores.remove(&id);
        (self.maps, self.map_bytes) = (HashMap::new(), 0); // the maps name segments by their place in the list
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

    /// `d`, the stored document `doc` of `seg`, with its two texts whole: as it is when no text of it has a
    /// pointer; else a document with every stored value of `d` in its order but for the fields of pieces, and each
    /// text as one value in the place of its first value (`with_texts`). An owner is read once for the document.
    pub(crate) fn whole(&mut self, seg: &SegmentReader, doc: DocId, d: TantivyDocument) -> Result<TantivyDocument> {
        if let Some(at) = self.packed(seg, doc)? {
            let texts = self.packed_texts(&Parts::of(&self.fs, &d)?, at, None)?;
            return Ok(with_texts(&self.fs, &d, texts.each_ref().map(String::as_str)));
        }
        if self.pointed(seg, doc)? == [false; 2] {
            return Ok(d);
        }
        let parts = Parts::of(&self.fs, &d)?;
        let texts = self.texts_of(seg, doc, &parts)?;
        let whole = |w: usize| texts[w].as_deref().map_or_else(|| self.fs.text(&d, w), Cow::Borrowed);
        Ok(with_texts(&self.fs, &d, [&whole(0), &whole(1)]))
    }

    /// The input and the output of the stored document `doc` of `seg`, whole, each for a text with a pointer; None: the
    /// document alone gives the text (`Parts::text`).
    ///
    /// A packed span: both, from its row.
    pub(crate) fn texts_of(&mut self, seg: &SegmentReader, doc: DocId, d: &Parts<'_>) -> Result<[Option<String>; 2]> {
        if let Some(at) = self.packed(seg, doc)? {
            return Ok(self.packed_texts(d, at, None)?.map(Some));
        }
        let pointed = self.pointed(seg, doc)?;
        let which: Vec<usize> = (0..2).filter(|w| pointed[*w]).collect();
        if which.is_empty() {
            return Ok([None, None]);
        }
        let mut built = self.build(seg, doc, d, &which, None)?.into_iter();
        Ok(pointed.map(|p| p.then(|| built.next().expect("one text for each"))))
    }

    /// The stored span at a place of `s` as the copy order compares it (`Parts::exact_span`).
    pub(crate) fn exact(&mut self, s: &Searcher, a: DocAddress) -> Result<Span> {
        let store = s.store_reader(a.segment_ord);
        let stored = Stored::read(store, a.doc_id)?;
        let d = Parts::of(&self.fs, &stored)?;
        let texts = self.texts_of(s.segment_reader(a.segment_ord), a.doc_id, &d)?;
        d.exact_span(texts)
    }

    /// The whole text `which` of the stored document `doc` of `seg`, as one `String`: for the reference scan of the
    /// tests only (scan_reference.rs). The scan of the product reads a text as a stream (owner_stream.rs).
    #[cfg(any(test, feature = "test-pieces-by-hand"))]
    pub(crate) fn text<'d>(&mut self, seg: &SegmentReader, doc: DocId, d: &'d TantivyDocument, which: usize) -> Result<Cow<'d, str>> {
        if let Some(at) = self.packed(seg, doc)? {
            let [input, output] = self.packed_texts(&Parts::of(&self.fs, d)?, at, None)?;
            return Ok(Cow::Owned(if which == 0 { input } else { output }));
        }
        match self.pointed(seg, doc)?[which] {
            false => Ok(self.fs.text(d, which)),
            true => Ok(self.build(seg, doc, &Parts::of(&self.fs, d)?, &[which], None)?.remove(0).into()),
        }
    }

    /// The first `n` characters of text `which` (5.3). Up to `KEPT_PREVIEW_CHARS` characters: from the stored
    /// preview when there is one (a pointer starts inside the first 200 characters), else from the values of the
    /// document (no pointer starts inside them), with no owner read. More: the owners of the pieces that hold them.
    pub(crate) fn start(&mut self, seg: &SegmentReader, doc: DocId, d: &Parts<'_>, which: usize, n: usize) -> Result<String> {
        // A packed span has no preview in its document and none in its pack (docs/pack-design.md 7.3): its row is read.
        if let Some(at) = self.packed(seg, doc)? {
            let [input, output] = self.packed_texts(d, at, Some(n))?;
            return Ok(if which == 0 { input } else { output });
        }
        if n <= KEPT_PREVIEW_CHARS {
            if let Some(pv) = d.previews[which] {
                return Ok(first(pv, n)?.to_owned());
            }
        }
        match self.pointed(seg, doc)?[which] {
            false => d.text_start(which, n),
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
    fn build(&mut self, seg: &SegmentReader, doc: DocId, d: &Parts<'_>, which: &[usize], chars: Option<usize>) -> Result<Vec<String>> {
        let r = self.recipes(seg)?.expect("a text with a pointer has a recipe");
        let mine = Mine::of(&r, doc, d)?;
        if let Some(w) = which.iter().find(|w| !mine.has(**w) && !d.vals[**w].is_empty()) {
            return Err(no_number(d, *w));
        }
        let own = |n: u64| mine.find(n).map(|(w, i)| d.vals[w][i]);
        let (trace, hour) = (d.trace_id(), d.started_at().div_euclid(HOUR_MS));
        // For each text: its recipe, the places of the pieces of other spans, the owner of each, the pieces got.
        let mut plans: Vec<Plan> = which
            .iter()
            .map(|&w| {
                let recipe = r.recipe(doc, w);
                let pointers: Vec<usize> = (0..recipe.len()).filter(|i| own(recipe[*i]).is_none()).collect();
                Plan { which: w, slots: vec![None; recipe.len()], owner_of: vec![None; recipe.len()], recipe, pointers }
            })
            .collect();
        if plans.iter().any(|p| !p.pointers.is_empty()) {
            let map = self.map(seg, &trace, hour, plans.iter().flat_map(|p| p.pointers.iter().map(|i| p.recipe[*i])).collect())?;
            for p in &mut plans {
                for &i in &p.pointers {
                    p.owner_of[i] = Some(map.find(p.recipe[i]).ok_or_else(|| lost(p.recipe[i], p.which, &d.span_id(), &trace))?);
                }
            }
        }
        count(&self.counts, 1, plans.iter().map(|p| p.pointers.len()).sum());
        // The places that ask for a piece, by owner: an owner is read once, and only its places are looked at.
        let mut asks: Vec<Ask> = Vec::new();
        for (k, p) in plans.iter().enumerate() {
            asks.extend(p.pointers.iter().filter_map(|&i| p.owner_of[i].map(|run| ((run.seg, run.doc), k, i))));
        }
        asks.sort_unstable();
        // Owners asked for, by text: the different owner documents of the pointer pieces that the read needs.
        let mut asked: Vec<usize> = vec![0; plans.len()];
        if chars.is_none() {
            for of_owner in asks.chunk_by(|a, b| a.0 == b.0) {
                let mut missing = false;
                for (j, &(_, k, i)) in of_owner.iter().enumerate() {
                    asked[k] += usize::from(j == 0 || of_owner[j - 1].1 != k);
                    let p = &mut plans[k];
                    p.slots[i] = self.cached(p.recipe[i]);
                    missing |= p.slots[i].is_none();
                }
                if missing {
                    self.read_owner(of_owner, &mut plans)?;
                }
            }
        }
        let mut out = Vec::with_capacity(plans.len());
        for k in 0..plans.len() {
            let end = text(d.ends[plans[k].which])?;
            // A whole text has every piece now: its string gets exactly its bytes (D611).
            let room = match chars {
                None => plans[k].recipe.iter().zip(&plans[k].slots).map(|(n, slot)| own(*n).map_or_else(|| slot.as_deref().map_or(0, str::len), <[u8]>::len)).sum::<usize>() + end.len(),
                Some(_) => 0,
            };
            let (mut out_text, mut have) = (String::with_capacity(room), 0usize); // characters, when they are counted
            let mut read: BTreeSet<(u32, DocId)> = BTreeSet::new();
            for i in 0..plans[k].recipe.len() {
                if chars.is_some_and(|c| have >= c) {
                    break;
                }
                let n = plans[k].recipe[i];
                let piece: &str = match own(n) {
                    Some(v) => text(v)?,
                    None => {
                        if chars.is_some() {
                            let run = plans[k].owner_of[i].expect("looked up above");
                            read.insert((run.seg, run.doc));
                            if plans[k].slots[i].is_none() {
                                plans[k].slots[i] = self.cached(n);
                            }
                            if plans[k].slots[i].is_none() {
                                let from = asks.partition_point(|ask| ask.0 < (run.seg, run.doc));
                                let of_owner = asks[from..].chunk_by(|a, b| a.0 == b.0).next().expect("the place that asks");
                                self.read_owner(of_owner, &mut plans)?;
                            }
                        }
                        plans[k].slots[i].as_deref().expect("read above")
                    }
                };
                out_text.push_str(piece);
                if chars.is_some() {
                    have += piece.chars().count();
                }
            }
            if chars.is_none_or(|c| have < c) {
                out_text.push_str(end);
            }
            if let Some((cut, _)) = chars.and_then(|c| out_text.char_indices().nth(c)) {
                out_text.truncate(cut);
            }
            count(&self.counts, 2, asked[k] + read.len());
            count(&self.counts, 4, out_text.len());
            count(&self.counts, 5, 1);
            out.push(out_text);
        }
        Ok(out)
    }

    /// Reads one owner document and puts each piece of it that `asks` (all of this owner) asks for into its place, and
    /// into the cache.
    fn read_owner(&mut self, asks: &[Ask], plans: &mut [Plan]) -> Result<()> {
        let (seg, doc) = asks[0].0;
        let store = match &self.owners {
            Owners::Commit(s) => s.store_reader(seg),
            Owners::Segments(segs, blocks) => match self.stores.entry(segs[seg as usize].segment_id()) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => e.insert(segs[seg as usize].get_store_reader_shared(blocks)?),
            },
        };
        let stored = Stored::read(store, doc)?;
        let vals = Parts::of(&self.fs, &stored)?.vals;
        count(&self.counts, 3, 1);
        testing::doc_read(seg, doc);
        testing::OWNER_PLACES.set(testing::OWNER_PLACES.get() + asks.len() as u64);
        for &(_, k, i) in asks {
            let p = &mut plans[k];
            if p.slots[i].is_some() {
                continue;
            }
            let run = p.owner_of[i].expect("a place that asks has an owner");
            let (n, which) = (p.recipe[i], run.which as usize);
            let place = run.base as u64 + (n - run.first);
            let Some(v) = vals[which].get(place as usize) else {
                return Err(damaged(format!("piece {n} is the own piece {place} of the {} of an owner that has {} pieces there", TEXT[which], vals[which].len())));
            };
            // (A text that repeats a piece of this owner: the cache gives it, or it is copied again.)
            let v: Arc<str> = Arc::from(text(v)?);
            self.keep(n, v.clone());
            p.slots[i] = Some(v);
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

    /// The own runs of the live spans of a trace that start in an hour, from the columns of the segments whose spans can
    /// start in it, until each number of `wanted` has its run: `seg`, the segment of the reader, comes first. A segment is
    /// looked at once for a trace and hour in a resolver.
    fn map(&mut self, seg: &SegmentReader, trace: &str, hour: i64, mut wanted: Vec<u64>) -> Result<&Map> {
        let key = (trace.to_string(), hour);
        let bytes = |m: &Map| m.runs.capacity() * std::mem::size_of::<Run>() + trace.len() + 64;
        let mut map = self.maps.remove(&key).unwrap_or_default();
        self.map_bytes = self.map_bytes.saturating_sub(bytes(&map));
        let segs = self.owners.segs();
        let own = segs.iter().position(|s| s.segment_id() == seg.segment_id());
        let mut visits = 0;
        wanted.retain(|n| map.find(*n).is_none());
        for i in own.into_iter().chain(0..segs.len()) {
            if wanted.is_empty() {
                break;
            }
            if map.looked.contains(&i) {
                continue;
            }
            map.looked.push(i);
            let before = map.runs.len();
            visits += runs_of(&self.fs, &segs[i], i as u32, trace, hour, &mut map.runs)?;
            if map.runs.len() > before {
                map.runs.sort_unstable_by_key(|r| r.first);
                wanted.retain(|n| map.find(*n).is_none());
            }
        }
        count(&self.counts, 0, visits);
        if self.map_bytes + bytes(&map) > self.limit {
            // ponytail: forget every map; an order of use if exports of many big trace hours show it
            (self.maps, self.map_bytes) = (HashMap::new(), 0);
        }
        self.map_bytes += bytes(&map);
        Ok(self.maps.entry(key).insert_entry(map).into_mut())
    }
}

/// Puts the own runs of the live spans of a trace that start in an hour, in one segment, at the end of `runs`. Gives how
/// many spans it looked at.
fn runs_of(fs: &Fields, seg: &SegmentReader, at: u32, trace: &str, hour: i64, runs: &mut Vec<Run>) -> Result<usize> {
    let ff = seg.fast_fields();
    let time = ff.i64(f::STARTED_AT)?;
    let (from, to) = (hour.checked_mul(HOUR_MS), hour.checked_add(1).and_then(|h| h.checked_mul(HOUR_MS)));
    if time.values.num_vals() == 0 || from.is_some_and(|from| time.max_value() < from) || to.is_some_and(|to| time.min_value() >= to) {
        return Ok(0);
    }
    let inv = seg.inverted_index(fs.trace_id)?;
    let Some(info) = inv.terms().get(trace.as_bytes())? else { return Ok(0) };
    let p = [ff.u64(f::PIECE_COLUMNS[0])?, ff.u64(f::PIECE_COLUMNS[1])?];
    let mut list = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
    let (mut doc, mut visits) = (list.doc(), 0);
    while doc != TERMINATED {
        // A dead document is no owner: I1 gives a live one, and after a purge a dead one cannot be read.
        if !seg.is_deleted(doc) && time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour) {
            visits += 1;
            for (which, column) in p.iter().enumerate() {
                let mut base = 0u32;
                for v in column.values_for_doc(doc) {
                    let r = cut::run_of(v);
                    runs.push(Run { first: r.start, count: r.end - r.start, seg: at, doc, which: which as u8, base });
                    base += (r.end - r.start) as u32;
                }
            }
        }
        doc = list.advance();
    }
    Ok(visits)
}

/// Where the pieces of one own run are in the answer of `read_trace`.
#[derive(Clone, Copy)]
struct Placed {
    count: u64,
    /// The span in the answer, and its text.
    span: usize,
    which: usize,
    /// The place of the first piece in `Answer::at`.
    base: usize,
}

/// The spans of a trace while `get_trace` makes them. The pieces that a pointer needs are taken out of the texts that are
/// here already: no piece is kept apart, and no block of the doc store longer than its turn (D611, F159).
struct Answer<'a> {
    counts: &'a Counts,
    spans: Vec<Span>,
    /// The own runs of the spans that are here, by (hour, first number): a piece belongs to its trace AND hour.
    runs: BTreeMap<(i64, u64), Placed>,
    /// The start and the length of each of their pieces in its text.
    at: Vec<(usize, usize)>,
}

/// An own piece that its text does not name: no writer makes one, and no text can have it.
const NOWHERE: (usize, usize) = (usize::MAX, 0);

/// A text that `Answer::put_together` made.
struct Made {
    text: String,
    /// The own pieces of the text: (place among its values, start, length).
    own: Vec<(usize, usize, usize)>,
    /// Pieces of other spans in it.
    pointers: usize,
}

/// A span of the answer that waits for an owner, with the damages of its document that are told in its turn: one before a
/// missing owner, one after it. (Which damage a trace answers with does not depend on what waits.)
struct Waiting {
    span: usize,
    mine: Mine,
    base: [usize; 2],
    no_number: Option<Error>,
    events: Option<Error>,
}

impl Answer<'_> {
    /// The texts of a span that are `pointed`, whole. `vals`: value `i` of its text `w`. Err: (the text, the number of a
    /// piece that no span here has).
    fn texts<'t>(&'t self, (r, doc): (&Recipes, DocId), pointed: [bool; 2], hour: i64, mine: &Mine, vals: impl Fn(usize, usize) -> &'t str, ends: [&'t str; 2]) -> std::result::Result<[Option<Made>; 2], (usize, u64)> {
        let make = |w: usize| pointed[w].then(|| self.put_together(r.r[w].values_for_doc(doc), w, hour, mine, &vals, ends[w]).map_err(|n| (w, n))).transpose();
        let made = [make(0)?, make(1)?];
        for m in made.iter().flatten() {
            [(1, m.pointers), (4, m.text.len()), (5, 1)].into_iter().for_each(|(i, n)| count(self.counts, i, n));
        }
        Ok(made)
    }

    /// The text `which` of a span with this recipe: its own pieces from `vals`, the others from the spans that are here,
    /// then `end`. Err: the number of a piece that no span here has.
    fn put_together<'t>(&'t self, recipe: impl Iterator<Item = u64>, which: usize, hour: i64, mine: &Mine, vals: impl Fn(usize, usize) -> &'t str, end: &'t str) -> std::result::Result<Made, u64> {
        let (mut parts, mut len, mut own, mut pointers) = (Vec::<&str>::new(), 0, Vec::new(), 0);
        for numbers in recipe.map(cut::run_of) {
            let mut n = numbers.start;
            while n < numbers.end {
                if let Some((w, i)) = mine.find(n) {
                    let v = vals(w, i);
                    if w == which {
                        own.push((i, len, v.len()));
                    }
                    len += v.len();
                    parts.push(v);
                    n += 1;
                    continue;
                }
                let ((h, first), run) = self.runs.range(..=(hour, n)).next_back().ok_or(n)?;
                if *h != hour || n >= first + run.count {
                    return Err(n);
                }
                // As many pieces of the run as follow each other in both texts: one part, where they lie side by side.
                let take = (first + run.count).min(numbers.end) - n;
                let from = run.base + (n - first) as usize;
                let pieces = &self.at[from..from + take as usize];
                if pieces.contains(&NOWHERE) {
                    return Err(n);
                }
                let text = [&self.spans[run.span].input, &self.spans[run.span].output][run.which].as_str();
                for side_by_side in pieces.chunk_by(|a, b| a.0 + a.1 == b.0) {
                    let (start, last) = (side_by_side[0].0, side_by_side[side_by_side.len() - 1]);
                    parts.push(&text[start..last.0 + last.1]);
                    len += last.0 + last.1 - start;
                }
                pointers += take as usize;
                n += take;
            }
        }
        // Exactly its bytes: a string that grew keeps up to as much room again in the answer (D611).
        let mut text = String::with_capacity(len + end.len());
        text.extend(parts);
        text.push_str(end);
        Ok(Made { text, own, pointers })
    }

    /// Notes where the own pieces of the last span are: in the texts that were `made`, else one after the other. Gives the
    /// place of the first piece of each text in `at`.
    fn place(&mut self, hour: i64, mine: &Mine, d: &Parts<'_>, made: &[Option<Made>; 2]) -> [usize; 2] {
        let base = [0, 1].map(|w| {
            let base = self.at.len();
            let mut start = 0;
            self.at.extend(d.vals[w].iter().filter(|_| mine.has(w)).map(|v| {
                start += v.len();
                (start - v.len(), v.len())
            }));
            made[w].iter().for_each(|m| self.move_pieces(base, mine.count(w), m));
            base
        });
        for (run, which, i) in &mine.0 {
            self.runs.insert((hour, run.start), Placed { count: run.end - run.start, span: self.spans.len() - 1, which: *which, base: base[*which] + i });
        }
        base
    }

    /// The `count` own pieces of a text are where `made` put them.
    fn move_pieces(&mut self, base: usize, count: usize, made: &Made) {
        self.at[base..base + count].fill(NOWHERE);
        made.own.iter().for_each(|(i, start, len)| self.at[base + i] = (*start, *len));
    }
}

/// The spans of a trace, whole, in the order of `addrs` (that of the doc store): `get_trace`. Every owner is a document of
/// the trace (1.4), so no other document is read, and each is read once.
///
/// A span whose owners all came before it is made at once. One that waits for an owner has only its own pieces in the
/// answer until every document was read.
///
/// A packed span (docs/pack-design.md 7.2) owns no piece and needs none: its texts come from its row. The live spans
/// of the trace are read first, as above, then the packed ones by pack and row: each frame of the trace is unpacked
/// once, whatever the order of the documents.
pub(crate) fn read_trace(s: &Searcher, fs: &Fields, counts: &Counts, addrs: &[DocAddress], packs: &Arc<Set>) -> Result<Vec<Span>> {
    let mut texts = Texts::new(*fs, Owners::Commit(s), 0, counts.clone(), packs.clone());
    let mut packed: Vec<((u64, u64), usize)> = Vec::new();
    for (i, a) in addrs.iter().enumerate() {
        if let Some(at) = texts.packed(s.segment_reader(a.segment_ord), a.doc_id)? {
            packed.push((at, i));
        }
    }
    if packed.is_empty() {
        return read_live_trace(s, fs, counts, addrs);
    }
    let mut of_pack = vec![false; addrs.len()];
    packed.iter().for_each(|(_, i)| of_pack[*i] = true);
    let live: Vec<DocAddress> = addrs.iter().zip(&of_pack).filter(|(_, p)| !**p).map(|(a, _)| *a).collect();
    let mut live = read_live_trace(s, fs, counts, &live)?.into_iter();
    let mut spans: Vec<Option<Span>> = of_pack.iter().map(|p| if *p { None } else { live.next() }).collect();
    packed.sort_unstable();
    for (at, i) in packed {
        let a = &addrs[i];
        let stored = Stored::read(s.store_reader(a.segment_ord), a.doc_id)?;
        let d = Parts::of(fs, &stored)?;
        spans[i] = Some(d.span(texts.packed_texts(&d, at, None)?.map(Some))?);
    }
    Ok(spans.into_iter().map(|span| span.expect("a span for each place")).collect())
}

/// `read_trace` of documents that are not packed.
fn read_live_trace(s: &Searcher, fs: &Fields, counts: &Counts, addrs: &[DocAddress]) -> Result<Vec<Span>> {
    let read = |a: &DocAddress| Stored::read(s.store_reader(a.segment_ord), a.doc_id);
    let mut segs: Vec<(u32, Option<Recipes>)> = Vec::new();
    for a in addrs {
        if segs.last().is_none_or(|seg| seg.0 != a.segment_ord) {
            segs.push((a.segment_ord, Recipes::open(s.segment_reader(a.segment_ord))?));
        }
    }
    let recipes = |a: &DocAddress| segs[segs.partition_point(|seg| seg.0 < a.segment_ord)].1.as_ref();
    let pointed = |a: &DocAddress| recipes(a).map_or([false; 2], |r| [r.pointed(a.doc_id, 0), r.pointed(a.doc_id, 1)]);
    if !addrs.iter().any(|a| pointed(a) != [false; 2]) {
        return addrs.iter().map(|a| Parts::of(fs, &read(a)?)?.span([None, None])).collect();
    }
    let mut answer = Answer { counts, spans: Vec::with_capacity(addrs.len()), runs: BTreeMap::new(), at: Vec::new() };
    let mut waiting: Vec<Waiting> = Vec::new();
    for a in addrs {
        let stored = read(a)?;
        let d = Parts::of(fs, &stored)?;
        let Some(r) = recipes(a) else {
            answer.spans.push(d.span([None, None])?);
            continue;
        };
        let (mine, pointed, hour) = (Mine::of(r, a.doc_id, &d)?, pointed(a), d.started_at().div_euclid(HOUR_MS));
        let no_number = (0..2).find(|w| pointed[*w] && !mine.has(*w) && !d.vals[*w].is_empty()).map(|w| no_number(&d, w));
        let vals = [d.texts(0)?, d.texts(1)?];
        let made = match &no_number {
            None => answer.texts((r, a.doc_id), pointed, hour, &mine, |w, i| vals[w][i], [text(d.ends[0])?, text(d.ends[1])?]).ok(),
            Some(_) => None,
        };
        let waits = made.is_none();
        let mut made = made.unwrap_or_default();
        let texts = made.each_mut().map(|m| m.as_mut().map(|m| std::mem::take(&mut m.text)));
        let (span, events) = match d.span(texts) {
            Err(e) if pointed != [false; 2] => {
                // Its own pieces are there for the others.
                let mut own = Span::new(d.trace_id(), d.span_id(), "", d.started_at());
                (own.input, own.output, made) = (d.text(0)?, d.text(1)?, [None, None]);
                (own, Some(e))
            }
            span => (span?, None),
        };
        answer.spans.push(span);
        let base = answer.place(hour, &mine, &d, &made);
        if waits || events.is_some() {
            waiting.push(Waiting { span: answer.spans.len() - 1, mine, base, no_number, events });
        }
    }
    testing::TRACE_WAITED.set(testing::TRACE_WAITED.get() + waiting.len() as u64);
    for w in waiting {
        w.no_number.map_or(Ok(()), Err)?;
        let (a, span) = (&addrs[w.span], &answer.spans[w.span]);
        let old = [span.input.as_str(), span.output.as_str()];
        let val = |which: usize, i: usize| {
            let (start, len) = answer.at[w.base[which] + i];
            &old[which][start..start + len]
        };
        // Its own pieces lie one after the other in the text that waited, the end bytes after them.
        let ends = [0, 1].map(|which| &old[which][(0..w.mine.count(which)).map(|i| val(which, i).len()).sum()..]);
        let r = recipes(a).expect("a text with a pointer has a recipe");
        let hour = span.started_at.div_euclid(HOUR_MS);
        let made = answer.texts((r, a.doc_id), pointed(a), hour, &w.mine, val, ends).map_err(|(which, n)| lost(n, which, &span.span_id, &span.trace_id))?;
        w.events.map_or(Ok(()), Err)?;
        for (which, m) in made.into_iter().enumerate() {
            let Some(m) = m else { continue };
            answer.move_pieces(w.base[which], w.mine.count(which), &m);
            let span = &mut answer.spans[w.span];
            *[&mut span.input, &mut span.output][which] = m.text;
        }
    }
    Ok(answer.spans)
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
