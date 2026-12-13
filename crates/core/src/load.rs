//! Gate 3d (ANU-72; docs/DESIGN-PIECES.md "Gate 3d", D246 to D249, D280, D281): a trace that was not in the writer's
//! cache learns its tables again from its committed documents, at the first write of a commit to it that has a text that
//! repeats, when the store can pay for it (`Purse`, D-C-3). Four phases, and nothing is given to the writer before the
//! last: a load that is refused leaves nothing behind, and the trace then does not share, as before gate 3d (whole
//! texts, row 2).
//!
//! A. Admission, from columns only, in two passes. The first keeps nothing but a count for each hour: it counts the
//!    spans, the own pieces, the recipe numbers and the bytes the load will hold (D249: the strings and tags of each
//!    fact, every list with its room, the table of each hour made with room for exactly its entries), and refuses
//!    at the first span that takes a count over its limit. The second makes the facts, in a list with room for
//!    exactly them, and their running summary, checked before each span.
//! B. Identities, from the stored own values, one document at a time: an entry for each own piece with the identity a
//!    write of now gives the same (masked) bytes in the hour of ITS document, GLUED from the gap bits, and the hash
//!    of each own-only text.
//! C. Recipes, from their runs in the columns (read again, never kept): POINTED for a number that another document
//!    points to (not for one of the document's own, D159), and the hash of each text with a recipe. An owner after
//!    its pointer in the order of the index was learned in B.
//! D. The caller publishes the facts and the tables together (`store::publish`) and charges what they hold.
//!
//! Memory (D249): what a load holds at once is at most `Loaded::peak`, and that is at most the byte limit, but for
//! one stored document at a time in phase B (its fields, its values, the identities of its pieces), the strings of
//! one span while the first pass counts them, and what the reader holds of its own (blocks, column handles).
//!
//! The load never makes an hour PLAIN (D280): `Hour::Plain` means "rebuilt, or dirty and to be rebuilt", and a whole
//! text in an hour says nothing about the pieces next to it. Every hour with an own piece gets a table (an hour with none
//! has none: the plan makes an empty one, which is right, because the load saw every live document of the trace).

use std::collections::HashMap;

use tantivy::columnar::{Column, ColumnType, ColumnValues};
use tantivy::schema::IndexRecordOption;
use tantivy::{DocId, DocSet, Searcher, TERMINATED};

mod preflight;

use std::sync::Arc;

use crate::cut::{run_of, PieceHasher};
use crate::piece_memory::{self as pm, Account, Lease, Phase, Why};
pub(crate) use crate::piece_memory::table_bytes;
use crate::plan::{hour_bytes, hours_bytes, Tables};
use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::trace::{FactColumns, Running, SpanFact};

/// What a load may take (D248). `fail_after`: a test hook (`testing::LOAD_LIMITS`): refuse as a doubt once this many
/// stored documents were read and learned (0: never).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Spans + own pieces / 8: the weight of the trace in the cache (`FactCache`) may not pass this.
    pub cache: usize,
    pub table: usize,
    /// Recipe numbers (runs counted out, not into memory).
    pub recipe: u64,
    /// The bytes the load holds at once (D249).
    pub bytes: u64,
    /// Own text read and hashed.
    pub text: u64,
    pub fail_after: u64,
}

/// The default limits of D248 but the two of the store (`trace_cache_spans`, the table limit).
pub(crate) const LOAD_RECIPE: u64 = 4 << 20;
pub(crate) const LOAD_BYTES: u64 = 32 << 20;
pub(crate) const LOAD_TEXT: u64 = 64 << 20;

/// At most the bytes of the box of the summary and places of a big trace (`store::Big`; its table of places is
/// counted apart). `store.rs` checks it when it is built.
pub(crate) const BIG_BYTES: usize = 1024;

#[derive(Debug, PartialEq)]
pub(crate) enum Refused {
    /// A limit of D248.
    Limit,
    /// A doubt: an own count that is not the count of the values, a number with two live owners, a pointer with no
    /// entry in its hour, an own run that is not one run, or an error of a read.
    Doubt,
}

pub(crate) struct Loaded {
    /// The facts, in the order of the index, in a list with room for exactly them (the cache takes it as it is).
    pub slots: Vec<Option<SpanFact>>,
    /// Their running summary.
    pub sum: Running,
    pub tables: Tables,
    /// The most that any check of the load asked for (D249): what it held at once, and will hold when the summary
    /// of the last commit is made from `sum` (`store::publish`); since gate 6 also the most its lease reserved (what
    /// the reader allocates too: D-g6l-1). A limit of this many bytes admits it again.
    pub peak: usize,
    /// The count of the step of publication: what the load holds when it returns, and what its summary takes while
    /// it is made. Publication must hold no more (the tests compare with this, not with `peak`: a check of the second
    /// pass asks for room for a moment that publication does not use).
    #[cfg_attr(not(test), allow(dead_code))] // read by the unit tests only: a build without them must not warn
    pub publish: usize,
    /// The bytes reserved for it in the reload sublimit (gate 6): with the bytes of the tables, which are W's own
    /// since the tables were made, at least `publish` when `load_in` returns it. Publication keeps it while it makes
    /// the summary of the facts, then gives it back: the facts are the cache's then, outside W (`store::publish`,
    /// D349).
    pub lease: Option<Lease>,
    /// The number of the load (`probe`): its publication is marked as its last phase.
    pub gen: u64,
}

/// What loads did: [stored documents read, own text bytes hashed, recipe numbers visited, own pieces learned], and
/// the live documents that a first pass looked at.
#[derive(Default)]
pub(crate) struct Work {
    pub docs: u64,
    pub hashed: u64,
    pub recipe: u64,
    pub learned: u64,
    pub visited: u64,
    /// Segments that hold the trace, and the bytes of the blocks of the doc store that were unpacked.
    pub segments: u64,
    pub unpacked: u64,
}

impl Work {
    /// What the load cost, in bytes of text that the index takes in with the same work (D-C-3: counted, so that the
    /// same writes make the same store on every machine).
    pub fn cost(&self) -> u64 {
        self.segments * 1024 + self.unpacked / 64 + self.hashed / 32 + self.visited * 64
    }
}

/// What the loads of a store may cost (D-C-3), in bytes of text. A load takes the work of writing tens of kilobytes of
/// text, and the tables that it brings back are worth it only when the trace goes on to repeat as much. With more
/// traces open than the tables of W, every write found its trace without tables: each one loaded (300,000 loads for
/// 810,000 spans), for a pointer or two, and pushed the next one out. So the loads live on a part of the work of the
/// store: each byte of text that the store takes adds `1 / SHARE` byte, and a load takes what it costs, less the text
/// that it was made for (which its pointers replace). A load that costs more than there is makes a debt, and the next one
/// waits until it is paid. So however many traces are open and however large they are, the loads are at most that part
/// of the work of the index.
pub(crate) struct Purse {
    /// Never more than `FULL`: a store that had nothing to load for a day does not load for a minute after it.
    bytes: i64,
    /// A test hook (`testing::CUT_ALL`): every load is paid for.
    free: bool,
}

/// A load may take a quarter of the work of the index.
const SHARE: u64 = 4;
/// A store begins with this much: after a restart, the first traces that come back load at once.
const FULL: i64 = 4 << 20;

impl Purse {
    pub fn new(free: bool) -> Purse {
        Purse { bytes: FULL, free }
    }
    /// The store takes `text` bytes.
    pub fn add(&mut self, text: u64) {
        self.bytes = self.bytes.saturating_add_unsigned(text / SHARE).min(FULL);
    }
    /// Can it pay for a load, for a text of `cut` bytes?
    pub fn pays(&self, cut: u64) -> bool {
        self.free || self.bytes.saturating_add_unsigned(cut) > 0
    }
    /// A load for a text of `cut` bytes cost `cost`.
    pub fn pay(&mut self, cut: u64, cost: u64) {
        self.bytes = self.bytes.saturating_sub_unsigned(cost.saturating_sub(cut));
    }
}

/// A segment that holds the trace: its fact columns and the piece columns (`p_*`, `o_*`, `r_*` of the input and
/// the output).
struct Seg {
    ord: u32,
    facts: FactColumns,
    p: [Column<u64>; 2],
    o: [Column<u64>; 2],
    r: [Column<u64>; 2],
}

/// A live document with own pieces or a recipe (phases B and C).
struct Doc {
    /// Its place in the list of segments that hold the trace.
    seg: u32,
    doc: DocId,
    hour: i64,
    /// For the input and the output: the own run (first, count), and if it has a recipe.
    own: [(u64, u32); 2],
    recipe: [bool; 2],
}

/// The end bytes of a text with a recipe and own pieces, until phase C hashes it.
struct End {
    doc: u32,
    w: u8,
    end: Box<str>,
}

/// An entry of the counts of an hour in the first pass: (own pieces, texts with own pieces).
const COUNT_ITEM: usize = size_of::<(i64, (usize, usize))>();

/// The own run of the input and of the output (first, count), from the values of `p_*`: the own numbers of a text
/// follow each other, held in column values of at most 256. None: not one run.
fn own_of(p: &[Column<u64>; 2], doc: DocId) -> Option<[(u64, u32); 2]> {
    let mut own = [(0u64, 0u32); 2];
    for w in 0..2 {
        for v in p[w].values_for_doc(doc) {
            let run = run_of(v);
            match own[w] {
                (_, 0) => own[w] = (run.start, (run.end - run.start) as u32),
                (first, n) if first + n as u64 == run.start => own[w].1 += (run.end - run.start) as u32,
                _ => return None,
            }
        }
    }
    Some(own)
}

/// `f` for each live document of the trace in the segment `ord`, in the order of the index, until it refuses.
fn each_live(s: &Searcher, fs: &Fields, ord: u32, trace_id: &str, mut f: impl FnMut(DocId) -> tantivy::Result<Option<Refused>>) -> tantivy::Result<Option<Refused>> {
    let seg = s.segment_reader(ord);
    let inv = seg.inverted_index(fs.trace_id)?;
    let Some(info) = inv.terms().get(trace_id.as_bytes())? else { return Ok(None) };
    let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
    let mut doc = postings.doc();
    while doc != TERMINATED {
        if !seg.is_deleted(doc) {
            if let Some(r) = f(doc)? {
                return Ok(Some(r));
            }
        }
        doc = postings.advance();
    }
    Ok(None)
}

/// Loads the trace `trace_id` from the searcher of the last commit, under an account of `lim.bytes` of its own (the
/// unit tests). Err: an error of a read (the caller refuses the load as a doubt). Ok(Err): refused.
#[cfg(test)]
pub(crate) fn load(s: &Searcher, fs: &Fields, hasher: &PieceHasher, trace_id: &str, lim: &Limits, work: &mut Work) -> tantivy::Result<Result<Loaded, Refused>> {
    let room = Account::new("test-reload", Phase::Load, usize::try_from(lim.bytes).unwrap_or(usize::MAX));
    load_in(s, fs, hasher, trace_id, lim, &room, work)
}

/// `load` with the bytes reserved in `room` (gate 6, D-g6l-1: the writer's reload sublimit inside W,
/// `plan::Budget::reload`). Every allocation of the load is reserved in `room` BEFORE it is made, also what the
/// reader allocates of its own: the columns it opens (a bound from their headers, `preflight::column`), the strings
/// it looks up, the block of the doc store it unpacks (its size from the block's prefix, `preflight::DocStore::block`)
/// and the document it walks (no allocation: `preflight::walk_doc`). The lease grows as the load needs it, never by
/// a fixed take (D350): a store whose W is smaller than the sublimit still loads what fits. When `room`, or W above
/// it, has no room for the next step, the load is refused there (`Refused::Limit`) and gives everything back.
///
/// The tables are W's own from their birth (D348, `Stage::give`): their bytes leave `room` for its parent with no
/// admission (`Lease::leave_sub`), and each map is made under the writer's phase with its part. A published load
/// returns the rest of its lease (`Loaded::lease`: with the tables, at least `Loaded::publish` bytes): the caller
/// holds it while it makes the summary of the facts (`store::publish`).
///
/// The thread is in the phase `Load` for the whole load (`piece_memory::enter`), and the marks of `probe` say which
/// load: one tag for every test allocator.
pub(crate) fn load_in(s: &Searcher, fs: &Fields, hasher: &PieceHasher, trace_id: &str, lim: &Limits, room: &Arc<Account>, work: &mut Work) -> tantivy::Result<Result<Loaded, Refused>> {
    let _in = pm::enter(Phase::Load);
    let mut st = Stage { lease: room.empty(), top: 0, held: 0, given: 0, readers: 0, marks: probe::Loading::start(0) };
    let got = phases(s, fs, hasher, trace_id, lim, &mut st, work);
    // Here every buffer of the load is gone but what it returns (the facts, the running summary, the tables).
    Ok(got?.map(|mut l| {
        st.fit_to(l.publish + st.readers);
        l.lease = Some(std::mem::replace(&mut st.lease, room.empty()));
        l
    }))
}

/// The lease of a load and what it holds for the whole load (`held`: the list of segments, their columns, the
/// cold word lists of the readers). `room(more)` grows the lease to `held + more` before a step allocates; `fit`
/// gives back a transient. The counts of the load (`held`, every `more`) are of ALL it holds; the lease holds them
/// less `given`.
struct Stage {
    lease: Lease,
    /// The most the load held (its lease and what it gave to W).
    top: usize,
    held: usize,
    /// The bytes of the tables: W's own since they were made (`give`), no longer in this lease.
    given: usize,
    /// Of `held`: the word lists of `trace_id` that the readers opened cold. The readers keep them; the lease keeps
    /// them until the publication is over (they are the reader's then, not the cache's).
    readers: usize,
    marks: probe::Loading,
}

impl Stage {
    /// The load holds `total` bytes in all: its lease grows to `total - given`. False: no room (in the sublimit, in
    /// W, or the whole load with its tables would pass the sublimit), and the lease holds what it held.
    #[must_use]
    fn grow_to(&mut self, total: usize) -> bool {
        let want = total.saturating_sub(self.given);
        let ok = total <= self.lease.account().limit() && (want <= self.lease.bytes() || self.lease.grow(want - self.lease.bytes(), Why::Load).is_ok());
        self.top = self.top.max(self.lease.bytes() + self.given);
        probe::set_reserved(self.lease.bytes());
        ok
    }

    #[must_use]
    fn room(&mut self, more: usize) -> bool {
        self.grow_to(self.held.saturating_add(more))
    }

    #[must_use]
    fn hold(&mut self, n: usize) -> bool {
        let ok = self.grow_to(self.held.saturating_add(n));
        if ok {
            self.held += n;
        }
        ok
    }

    fn fit(&mut self, more: usize) {
        self.fit_to(self.held.saturating_add(more));
    }

    /// Gives back what the lease holds over `total - given`.
    fn fit_to(&mut self, total: usize) {
        let want = total.saturating_sub(self.given);
        if want < self.lease.bytes() {
            self.lease.shrink(self.lease.bytes() - want);
        }
        probe::set_reserved(self.lease.bytes());
    }

    /// The handoff (D348): `bytes` that the lease holds (the tables, counted in the projection of the first pass)
    /// leave the reload sublimit for W itself. W held them already: nothing is asked, nothing can be refused
    /// (`Lease::leave_sub`). The counts of the load go on with them (`given`).
    fn give(&mut self, bytes: usize) -> Lease {
        let part = self.lease.split(bytes).leave_sub();
        self.given += bytes;
        probe::set_reserved(self.lease.bytes());
        part
    }
}

/// What the first call of `SegmentReader::inverted_index` for a field allocates and the reader keeps (tantivy
/// `core/segment_reader.rs` 276-287: an `Arc<InvertedIndexReader>` of 176 bytes, an `Arc` of the FST map of 80, a
/// slot in the reader's map, which can grow), rounded up. Since store 14 it also reads the first 8 bytes of the
/// field's postings, a packed file: one block (`preflight::packed_read`, M1 of the review of `b3fa5b3`).
const INVERTED: usize = 1 << 10;

/// The columns of `FactColumns::open` (trace.rs), by type: the preflight bounds what opening them allocates. A
/// change of `FactColumns::open` changes this list (the allocator test of gate 6 then fails: `tests/gate6_load.rs`).
fn fact_columns() -> impl Iterator<Item = (&'static str, ColumnType)> {
    let str_ = [f::SPAN_ID, f::KIND, f::NAME, f::MODEL, f::USER_ID, f::SESSION_ID, f::SERVICE, f::ENVIRONMENT, f::TAGS].map(|n| (n, ColumnType::Str));
    let bool_ = [f::IS_ROOT, f::HAS_ERROR, f::HAS_INPUT, f::HAS_OUTPUT].map(|n| (n, ColumnType::Bool));
    let i64_ = [f::STARTED_AT, f::ENDED_AT].map(|n| (n, ColumnType::I64));
    let u64_ = [f::INPUT_TOKENS, f::OUTPUT_TOKENS, f::COST_NANOS, f::FIRST_TOKEN_MS].into_iter().chain(crate::trace::MORE).map(|n| (n, ColumnType::U64));
    str_.into_iter().chain(bool_).chain(i64_).chain(u64_).chain(f::PIECE_COLUMNS.map(|n| (n, ColumnType::U64)))
}

/// The bytes that opening the columns of a load in `seg` allocates (`preflight::column`), and the most one look-up
/// of a column by name takes for a moment. `None`: a column whose layout the preflight does not know.
fn columns_bound(seg: &tantivy::SegmentReader, dict: usize) -> tantivy::Result<Option<(usize, usize)>> {
    let ff = seg.fast_fields();
    let (mut held, mut lookup) = (0usize, 0usize);
    for (name, ty) in fact_columns() {
        lookup = lookup.max(preflight::lookup(name.len(), dict));
        if let Some(h) = ff.dynamic_column_handle(name, ty)? {
            match preflight::column(&h) {
                Some(n) => held += n,
                None => return Ok(None),
            }
        }
    }
    Ok(Some((held, lookup)))
}

/// A load's doc store reader for one segment (phase B): Tantivy's `StoreReader` with a cache of one block, and the
/// layout of its file (`preflight::DocStore`) to know each block's size before it is unpacked.
struct Reader {
    seg: u32,
    store: tantivy::store::StoreReader,
    layout: preflight::DocStore,
    /// What it holds besides the cached block, and the cached block (its start and bytes).
    held: usize,
    cached: Option<(usize, usize)>,
}

fn phases(s: &Searcher, fs: &Fields, hasher: &PieceHasher, trace_id: &str, lim: &Limits, st: &mut Stage, work: &mut Work) -> tantivy::Result<Result<Loaded, Refused>> {
    // The segments that hold the trace, and their columns. First the count (the word list of `trace_id` of each
    // reader: opened cold here and kept by the reader), then the list with room for exactly them.
    let readers = s.segment_readers();
    let cold = readers.len() * (INVERTED + preflight::packed_read(8)) + preflight::packed_load();
    if !st.hold(cold) {
        return Ok(Err(Refused::Limit));
    }
    st.readers = cold;
    let mut count = 0usize;
    for seg in readers {
        count += usize::from(seg.inverted_index(fs.trace_id)?.terms().get(trace_id.as_bytes())?.is_some());
    }
    let Some(dict) = preflight::columns_dictionary(s.schema()) else { return Ok(Err(Refused::Limit)) };
    if !st.hold(count * size_of::<Seg>()) {
        return Ok(Err(Refused::Limit));
    }
    work.segments += count as u64;
    let mut segs = Vec::with_capacity(count);
    for (ord, seg) in readers.iter().enumerate() {
        let Some(info) = seg.inverted_index(fs.trace_id)?.terms().get(trace_id.as_bytes())? else { continue };
        // The list of the trace's documents in the postings (both passes read it): a packed file since store 14, its
        // length known before the read (M1 of the review of `b3fa5b3`).
        if !st.hold(preflight::packed_read(info.postings_range.len())) {
            return Ok(Err(Refused::Limit));
        }
        // The look-ups of the preflight take a moment of room; then the bound of the columns is held, and the open
        // looks each column up again.
        if !st.room(preflight::lookup(32, dict)) {
            return Ok(Err(Refused::Limit));
        }
        let Some((bound, lookup)) = columns_bound(seg, dict)? else { return Ok(Err(Refused::Limit)) };
        if !st.hold(bound) || !st.room(lookup) {
            return Ok(Err(Refused::Limit));
        }
        let ff = seg.fast_fields();
        let col = |i: usize| ff.u64(f::PIECE_COLUMNS[i]);
        segs.push(Seg { ord: ord as u32, facts: FactColumns::open(seg)?, p: [col(0)?, col(1)?], o: [col(2)?, col(3)?], r: [col(4)?, col(5)?] });
        st.fit(0);
    }
    // A string looked up in a column's dictionary takes a moment of room (passes 1 and 2).
    let look = preflight::STR_LOOKUP;
    probe::set_phase(2);
    // A, the first pass: counts, and nothing kept but the counts of each hour. `need`: the bytes of the facts (the
    // list and each fact), of the lists of phases B and C, of the tables, and of the places of a big trace.
    let (mut spans, mut own, mut recipe, mut docs, mut ends, mut heap, mut need) = (0usize, 0u64, 0u64, 0usize, 0usize, 0usize, BIG_BYTES);
    // The most that any check below asked for (`Loaded::peak`).
    let mut most = 0usize;
    let mut hours: HashMap<i64, (usize, usize)> = HashMap::new();
    if !st.room(look) {
        return Ok(Err(Refused::Limit));
    }
    // Room for one string of `MAX_TERM` bytes (reserved in `look`, above): a longer one grows it, and the load is
    // refused.
    let mut buf = String::with_capacity(preflight::MAX_TERM);
    for sg in &segs {
        let refused = each_live(s, fs, sg.ord, trace_id, |doc| {
            work.visited += 1;
            let Some(o) = own_of(&sg.p, doc) else { return Ok(Some(Refused::Doubt)) };
            let n = (o[0].1 + o[1].1) as usize;
            let mut with_recipe = [false; 2];
            for (w, has) in with_recipe.iter_mut().enumerate() {
                for v in sg.r[w].values_for_doc(doc) {
                    let run = run_of(v);
                    recipe += run.end - run.start;
                    *has = true;
                }
            }
            let fact = sg.facts.fact_bytes(doc, &mut buf)? + size_of::<[(u64, u32); 2]>();
            // A string over `MAX_TERM` (a rare input, ANU-81, D-g6l-7): its look-up took more than `look` allowed.
            if buf.capacity() > preflight::MAX_TERM {
                return Ok(Some(Refused::Limit));
            }
            let hour = sg.facts.started_at(doc).div_euclid(HOUR_MS);
            let texts = o.iter().filter(|(_, c)| *c > 0).count();
            let with_end = (0..2).filter(|w| o[*w].1 > 0 && with_recipe[*w]).count();
            let has_pieces = n > 0 || with_recipe.iter().any(|x| *x);
            spans += 1;
            own += n as u64;
            heap += fact;
            docs += usize::from(has_pieces);
            ends += with_end;
            // (An hour with no own piece has no table: `hour_bytes` of nothing is nothing.)
            let had = hours.get(&hour).copied();
            let new_hour = had.is_none() && n > 0;
            let (e, t) = had.unwrap_or_default();
            need += size_of::<Option<SpanFact>>() + fact + if has_pieces { size_of::<Doc>() } else { 0 } + with_end * size_of::<End>();
            need += hour_bytes(e + n, t + texts) - hour_bytes(e, t);
            need += table_bytes(spans, size_of::<usize>()) - table_bytes(spans - 1, size_of::<usize>());
            if new_hour {
                need += hours_bytes(hours.len() + 1) - hours_bytes(hours.len());
            }
            // The counts of the hours, and their growth if this hour is new and they are full.
            let grow = if new_hour && hours.len() == hours.capacity() { table_bytes(2 * hours.capacity() + 1, COUNT_ITEM) } else { 0 };
            let counts = table_bytes(hours.capacity(), COUNT_ITEM) + grow;
            most = most.max(need + counts);
            // Gate 6: the projection is reserved as it grows (D-g6l-2): a load whose facts and tables will not fit
            // is refused here, before the second pass makes them.
            if spans + (own / 8) as usize > lim.cache || own > lim.table as u64 || recipe > lim.recipe || (need + counts) as u64 > lim.bytes || !st.room(need + counts + look) {
                return Ok(Some(Refused::Limit));
            }
            if n > 0 {
                hours.insert(hour, (e + n, t + texts));
            }
            Ok(None)
        })?;
        if let Some(r) = refused {
            return Ok(Err(r));
        }
    }
    drop(buf);
    probe::set_phase(3);
    // A, the second pass: the facts and their running summary.
    let fixed = need + table_bytes(hours.capacity(), COUNT_ITEM);
    if !st.room(fixed + look) {
        return Ok(Err(Refused::Limit));
    }
    let mut slots: Vec<Option<SpanFact>> = Vec::with_capacity(spans);
    let mut list: Vec<Doc> = Vec::with_capacity(docs);
    let (mut sum, mut made) = (Running::default(), 0usize);
    for (k, sg) in segs.iter().enumerate() {
        let refused = each_live(s, fs, sg.ord, trace_id, |doc| {
            let Some(o) = own_of(&sg.p, doc) else { return Ok(Some(Refused::Doubt)) };
            if slots.len() == spans {
                return Ok(Some(Refused::Doubt)); // more live documents than the first pass saw: one searcher, never
            }
            let mut fact = sg.facts.fact(doc)?;
            fact.pieces = Some(Box::new(o));
            made += fact.heap_bytes();
            // More bytes than the first pass counted for the facts so far: the room reserved for them is not
            // theirs (`fact_bytes` and `fact` disagree). A doubt, before the summary takes more.
            if made > heap {
                return Ok(Some(Refused::Doubt));
            }
            let at_most = fixed + sum.heap_bytes() + sum.add_bound(&fact);
            most = most.max(at_most);
            if at_most as u64 > lim.bytes || !st.room(at_most + look) {
                return Ok(Some(Refused::Limit));
            }
            sum.add(&fact);
            let with_recipe = [0, 1].map(|w| !sg.r[w].index.value_row_ids(doc).is_empty());
            if o.iter().any(|(_, c)| *c > 0) || with_recipe.iter().any(|x| *x) {
                list.push(Doc { seg: k as u32, doc, hour: fact.started_at.div_euclid(HOUR_MS), own: o, recipe: with_recipe });
            }
            slots.push(Some(fact));
            Ok(None)
        })?;
        if let Some(r) = refused {
            return Ok(Err(r));
        }
    }
    // The facts are what the first pass counted, byte for byte (`FactColumns::fact_bytes`).
    if slots.len() != spans || list.len() != docs || made != heap {
        return Ok(Err(Refused::Doubt));
    }
    // Copies of one span on a pick (a `write` retried, D140): the summary of publication would hold whole copies
    // of the span that no count here bounds (the re-review of F79). Refused before it is made: the trace does not
    // share in this commit, and the commit makes its summary as for any trace that is not in the cache.
    if sum.tied() {
        return Ok(Err(Refused::Limit));
    }
    // The tables, with room for exactly what the first pass counted: W's own from here on (D348). Their bytes are
    // in the lease (`fixed` holds `need`, which counted each map by the rule its map is charged by:
    // `plan::hour_bytes`, `hours_bytes`); they leave the sublimit, and the maps are made under the writer's phase.
    let own = st.give(Tables::load_bytes(hours.values().copied()));
    let mut tables = {
        let _w = pm::enter(Phase::Writer);
        Tables::of_load(lim.table, hours.iter().map(|(&hour, &(e, t))| (hour, e, t)), own)
    };
    drop(hours);
    probe::set_phase(4);
    // B. Identities: each stored document with own pieces, through a reader of the doc store of its segment with a
    // cache of one block (the list is in the order of the segments and of the index: each block is unpacked once).
    // Before each read: the room for the block it unpacks (when it is not the one in the cache), zstd's context, and
    // the identities of the document's texts. The document is walked in place: nothing of it is copied but the end
    // bytes of a text with a recipe (counted, as before).
    let kept = fixed + sum.heap_bytes();
    if !st.room(kept) {
        return Ok(Err(Refused::Limit));
    }
    let mut with_ends: Vec<End> = Vec::with_capacity(ends);
    let (mut text, mut end_bytes, fields) = (0u64, 0usize, [fs.input, fs.output]);
    let mut reader: Option<Reader> = None;
    for (k, d) in list.iter().enumerate() {
        if d.own.iter().all(|(_, n)| *n == 0) {
            continue;
        }
        let sg = &segs[d.seg as usize];
        if reader.as_ref().is_none_or(|r| r.seg != d.seg) {
            drop(reader.take());
            st.fit(kept + end_bytes);
            if !st.room(kept + end_bytes + preflight::DOC_STORE_OPEN) {
                return Ok(Err(Refused::Limit));
            }
            let seg = s.segment_reader(sg.ord);
            let Some(layout) = preflight::DocStore::open(s, seg) else { return Ok(Err(Refused::Limit)) };
            let held = layout.held() + preflight::store_reader(layout.layers());
            if !st.room(kept + end_bytes + preflight::DOC_STORE_OPEN + held) {
                return Ok(Err(Refused::Limit));
            }
            reader = Some(Reader { seg: d.seg, store: seg.get_store_reader(1)?, layout, held, cached: None });
        }
        let r = reader.as_mut().expect("opened above");
        let Some(block) = r.layout.block(d.doc) else { return Ok(Err(Refused::Limit)) };
        let cached = r.cached.map_or(0, |(_, n)| n);
        let unpack = if r.cached.is_some_and(|(start, _)| start == block.start) { 0 } else { block.unpacked + if block.zstd { preflight::DCTX } else { 0 } };
        let ids_room = (d.own[0].1 as usize + d.own[1].1 as usize) * size_of::<crate::cut::PieceId>();
        let ext = preflight::DOC_STORE_OPEN + r.held;
        if !st.room(kept + end_bytes + ext + cached + unpack + preflight::doc_read(r.layout.layers()) + ids_room) {
            return Ok(Err(Refused::Limit));
        }
        let bytes = r.store.get_document_bytes(d.doc)?;
        r.cached = Some((block.start, block.unpacked));
        work.unpacked += unpack as u64;
        work.docs += 1;
        // Both texts in one walk: each own value of the field in order (empty values are the gaps of a recipe and
        // are not own pieces), its identity with the hour of THIS document, GLUED from the gap bit of `o_*`
        // (position << 1 | gap): the next own piece follows with no gap. More values than the columns say: a doubt,
        // and nothing more is learned (the tables have room for exactly the counted entries).
        let mut ids: [Vec<crate::cut::PieceId>; 2] = [0, 1].map(|w| Vec::with_capacity(d.own[w].1 as usize));
        let mut gaps = [0, 1].map(|w| sg.o[w].values_for_doc(d.doc));
        let mut ends_of: [Option<&[u8]>; 2] = [None, None];
        let mut bad = false;
        let walked = preflight::walk_doc(bytes.as_slice(), |field, v| {
            for w in 0..2 {
                if field == fields[w].field_id() && !v.is_empty() && d.own[w].1 > 0 {
                    let (first, n) = d.own[w];
                    let i = ids[w].len();
                    let Some(gap) = gaps[w].next() else {
                        bad = true;
                        return;
                    };
                    if i >= n as usize {
                        bad = true;
                        return;
                    }
                    text += v.len() as u64;
                    work.hashed += v.len() as u64;
                    let id = hasher.piece(d.hour, v);
                    if !tables.learn(d.hour, first + i as u64, id, i + 1 < n as usize && gap & 1 == 0) {
                        bad = true;
                        return;
                    }
                    ids[w].push(id);
                } else if field == fs.r_end[w].field_id() && ends_of[w].is_none() {
                    ends_of[w] = Some(v);
                }
            }
        });
        if walked.is_none() {
            return Ok(Err(Refused::Doubt));
        }
        for w in (0..2).filter(|w| d.own[*w].1 > 0) {
            let (first, n) = d.own[w];
            if bad || ids[w].len() != n as usize || gaps[w].next().is_some() {
                return Ok(Err(Refused::Doubt));
            }
            work.learned += n as u64;
            let Ok(end) = std::str::from_utf8(ends_of[w].unwrap_or(b"")) else { return Ok(Err(Refused::Doubt)) };
            if !d.recipe[w] {
                if !tables.learn_text(d.hour, first, hasher.text(&ids[w], end.as_bytes())) {
                    return Ok(Err(Refused::Doubt)); // more texts than the first pass counted for the hour: never
                }
            } else {
                end_bytes += end.len();
                most = most.max(kept + end_bytes);
                if (kept + end_bytes) as u64 > lim.bytes || !st.room(kept + end_bytes + ext + cached.max(block.unpacked) + ids_room) {
                    return Ok(Err(Refused::Limit));
                }
                with_ends.push(End { doc: k as u32, w: w as u8, end: end.into() });
            }
        }
        drop(ids);
        drop(bytes);
        st.fit(kept + end_bytes + ext + block.unpacked);
        if text > lim.text {
            return Ok(Err(Refused::Limit));
        }
        if lim.fail_after > 0 && work.docs >= lim.fail_after {
            return Ok(Err(Refused::Doubt)); // the test hook: a refusal after entries were made
        }
    }
    drop(reader);
    if !tables.sort() {
        return Ok(Err(Refused::Doubt)); // two live owners of one number
    }
    st.fit(kept + end_bytes);
    probe::set_phase(5);
    // C. Recipes: POINTED, then the hashes of the texts with a recipe and own pieces. Nothing is allocated.
    for d in &list {
        let sg = &segs[d.seg as usize];
        let mine = |n: u64| d.own.iter().any(|&(first, c)| n >= first && n < first + c as u64);
        for w in (0..2).filter(|w| d.recipe[*w]) {
            for n in sg.r[w].values_for_doc(d.doc).flat_map(run_of) {
                work.recipe += 1;
                if mine(n) {
                    if tables.id(d.hour, n).is_none() {
                        return Ok(Err(Refused::Doubt));
                    }
                } else if !tables.point(d.hour, n) {
                    return Ok(Err(Refused::Doubt)); // a pointer with no live owner in its hour
                }
            }
        }
    }
    for e in with_ends {
        let d = &list[e.doc as usize];
        let col = &segs[d.seg as usize].r[e.w as usize];
        let runs = col.index.value_row_ids(d.doc).map(|row| run_of(col.values.get_val(row)));
        let n: u64 = runs.clone().map(|r| r.end - r.start).sum();
        let ids = runs.flatten().map(|n| tables.id(d.hour, n).expect("every number of a recipe has its entry (above)"));
        let hash = hasher.text_of(n as usize, ids, e.end.as_bytes());
        if !tables.learn_text(d.hour, d.own[e.w as usize].0, hash) {
            return Ok(Err(Refused::Doubt));
        }
    }
    tables.loaded();
    // D. What the summary of the last commit takes while it is made (`store::publish`), after the end bytes went.
    // Reserved now, while the columns are still held: publication has the room before anything of the load is
    // given back (D-g6l-3).
    let publish = fixed + sum.heap_bytes() + sum.summary_bound();
    if publish as u64 > lim.bytes || !st.room(publish) {
        return Ok(Err(Refused::Limit));
    }
    let peak = most.max(publish).max(st.top);
    Ok(Ok(Loaded { slots, sum, tables, peak, publish, lease: None, gen: st.marks.gen() }))
}

/// Gate 6 step 3: what a test binary with an allocator of its own (`tests/gate6_load.rs`) needs to see of a load. Not
/// an API (`magpiedb::load_probe`, hidden). The thread that runs a load says so (`current`: the number of the load
/// and its phase), and how many bytes the load has reserved at this moment (`reserved`): the allocator of the test
/// tags every allocation made inside a load and checks, at each one, that the load holds no more than it reserved.
/// Two thread-local cells, set at the start and the end of a load: nothing else changes.
#[doc(hidden)]
pub mod probe {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// Loads started in this process (the number of the next one).
    static LOADS: AtomicU64 = AtomicU64::new(1);

    thread_local! {
        /// The number of the load this thread runs << 8 | its phase; 0: no load.
        static NOW: Cell<u64> = const { Cell::new(0) };
        /// The bytes the load of this thread has reserved now.
        static RESERVED: Cell<usize> = const { Cell::new(0) };
        /// The phase in which the last load of this thread ended.
        static LAST: Cell<u64> = const { Cell::new(0) };
    }

    /// The load this thread runs (its number << 8 | its phase), or 0. Allocates nothing (an allocator calls it).
    pub fn current() -> u64 {
        NOW.try_with(Cell::get).unwrap_or(0)
    }

    /// The bytes that the load of this thread has reserved now. Allocates nothing.
    pub fn reserved() -> usize {
        RESERVED.try_with(Cell::get).unwrap_or(0)
    }

    pub(crate) fn set_reserved(bytes: usize) {
        let _ = RESERVED.try_with(|c| c.set(bytes));
    }

    pub(crate) fn set_phase(phase: u8) {
        let _ = NOW.try_with(|c| c.set(c.get() & !0xff | phase as u64));
    }

    /// The marks of one load on this thread: set at its start, cleared when dropped (any return).
    pub(crate) struct Loading(u64);

    impl Loading {
        pub(crate) fn start(reserved: usize) -> Loading {
            let n = LOADS.fetch_add(1, Relaxed);
            let _ = NOW.try_with(|c| c.set(n << 8 | 1));
            set_reserved(reserved);
            Loading(n)
        }

        /// The number of the load.
        pub(crate) fn gen(&self) -> u64 {
            self.0
        }
    }

    /// The publication of the load `gen` (`store::publish`): its marks again, as phase 6, with `reserved` bytes.
    pub(crate) fn publishing(gen: u64, reserved: usize) -> Loading {
        let _ = NOW.try_with(|c| c.set(gen << 8 | 6));
        set_reserved(reserved);
        Loading(gen)
    }

    impl Drop for Loading {
        fn drop(&mut self) {
            let _ = NOW.try_with(|c| LAST.with(|l| l.set(c.replace(0) & 0xff)));
            set_reserved(0);
        }
    }

    /// What `reload` saw.
    #[derive(Debug, Clone)]
    pub struct Report {
        /// "loaded", "limit", "doubt" or "error".
        pub outcome: &'static str,
        /// Stored documents read, and live documents a first pass looked at.
        pub docs: u64,
        pub visited: u64,
        /// The budget it was given, and the most it reserved.
        pub budget: usize,
        pub reserved_peak: usize,
        /// The phase in which it ended (`load.rs`: 1 open, 2 first pass, 3 second pass, 4 identities, 5 recipes).
        pub phase: u64,
    }

    /// A load of `trace_id` in an account of `budget` bytes on THIS thread, against the last commit that `store` reads.
    /// The account is the only limit: the limits of D248 are open (also its byte limit, so that a refusal is the
    /// account's). The store should be read-only: a writer could change what it reads. The loaded tables are dropped
    /// (nothing is published).
    pub fn reload(store: &crate::Store, trace_id: &str, budget: usize) -> Report {
        let lim = super::Limits { cache: usize::MAX, table: crate::plan::TABLE_LIMIT, recipe: u64::MAX, bytes: u64::MAX, text: u64::MAX, fail_after: 0 };
        let mut work = super::Work::default();
        // As in a writer: an account W (no limit here) and the reload sublimit of `budget` bytes inside it, each of
        // its own phase.
        let w = super::Account::new("probe-writer", super::Phase::Writer, usize::MAX);
        let room = w.sub_as("probe-reload", super::Phase::Load, budget);
        let got = super::load_in(&store.searcher(), &store.fields, &crate::cut::PieceHasher::default(), trace_id, &lim, &room, &mut work);
        let outcome = match &got {
            Ok(Ok(_)) => "loaded",
            Ok(Err(super::Refused::Limit)) => "limit",
            Ok(Err(super::Refused::Doubt)) => "doubt",
            Err(_) => "error",
        };
        drop(got);
        assert_eq!((w.reserved(), room.reserved()), (0, 0), "a load gives back all it reserved once its tables are dropped");
        // The most the load held in all: its lease in the sublimit and its tables in W.
        Report { outcome, docs: work.docs, visited: work.visited, budget, reserved_peak: w.high(), phase: LAST.with(Cell::get) }
    }
}

/// The allocator of the unit tests: it counts the bytes that each thread holds, and the most it held since a mark
/// (D249: the memory of a load is measured, not only projected). Per thread: other tests run at the same time. A
/// `realloc` is an `alloc`, a copy and a `dealloc` (the default of `GlobalAlloc`): both blocks count for a moment, as
/// they may in the system's allocator.
#[cfg(test)]
pub(crate) mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<isize> = const { Cell::new(0) };
        static PEAK: Cell<isize> = const { Cell::new(0) };
    }

    fn add(n: isize) {
        let _ = NOW.try_with(|c| {
            let v = c.get() + n;
            c.set(v);
            let _ = PEAK.try_with(|p| p.set(p.get().max(v)));
        });
    }

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(l) };
            if !p.is_null() {
                add(l.size() as isize);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(l) };
            if !p.is_null() {
                add(l.size() as isize);
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) };
            add(-(l.size() as isize));
        }
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    /// The bytes this thread holds now (allocated here and not yet freed here), and makes it the peak.
    pub fn mark() -> isize {
        let now = NOW.with(Cell::get);
        PEAK.with(|p| p.set(now));
        now
    }

    /// (held now, the most held since the last `mark`), both minus `from`.
    pub fn since(from: isize) -> (isize, isize) {
        (NOW.with(Cell::get) - from, PEAK.with(Cell::get) - from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Durability, Options, Span, Store};

    /// D-C-3: however often a load is asked for and whatever it costs, the loads take at most `1 / SHARE` of the text of
    /// the store, `FULL` at the start, and one load. And they do take it: the store loads as much as it can pay for.
    #[test]
    fn the_loads_take_a_part_of_the_work() {
        for cost in [30_000u64, 300_000, 30_000_000] {
            let (mut purse, mut text, mut spent, mut loads) = (Purse::new(false), 0u64, 0u64, 0u64);
            for _ in 0..200_000 {
                text += 4_000;
                purse.add(4_000);
                if purse.pays(2_000) {
                    purse.pay(2_000, cost);
                    (spent, loads) = (spent + cost - 2_000, loads + 1);
                }
                assert!(spent <= FULL as u64 + text / SHARE + cost, "{loads} loads of {cost} cost {spent} for {text} bytes of text");
            }
            assert!(spent > text / SHARE, "{loads} loads of {cost} cost {spent} for {text} bytes of text");
        }
        // A load that costs no more than the text it is for takes nothing.
        let mut purse = Purse::new(false);
        purse.pay(50_000, 40_000);
        assert_eq!(purse.bytes, FULL);
        // A long time with nothing to load does not save more than the start.
        (0..1_000).for_each(|_| purse.add(1 << 20));
        assert_eq!(purse.bytes, FULL);
        // A debt waits, but for a text that is larger than the debt.
        purse.pay(0, FULL as u64 + 10_000);
        assert!(!purse.pays(10_000) && purse.pays(10_001));
    }

    /// What a load holds for its whole life (`Stage::held`) is the sum of its four holds, all of the open step: the
    /// cold word lists of the readers, the list of its segments, and for each segment with the trace the read of its
    /// list of documents (a packed file) and the bound of its columns. Counted again here from the readers.
    ///
    /// Why a count and not the allocator: a planted bug that opened the columns with no hold of their bound was NOT
    /// seen by the allocator check of `tests/gate6_load.rs` on the joined code (it was, before the holds of the
    /// packed reads). At every allocation the lease also holds the room of a look-up (128 KiB of it for zstd's
    /// context, C memory that no allocator of Rust sees) or the list of documents not yet read: more than the few KB
    /// of the columns of a small segment.
    #[test]
    fn a_load_holds_what_its_open_reserved() -> crate::Result<()> {
        let dir = std::env::temp_dir().join(format!("magpie-load-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Store::open(&dir, Options { pieces: true, commit_interval: None, durability: Durability::None, ..Default::default() })?;
        // The trace `t` in three commits, with other traces around it.
        for c in 0..3i64 {
            let spans = (0..200i64).map(|i| {
                let trace = if i % 4 == 0 { "t".to_string() } else { format!("u{}", i % 9) };
                let mut s = Span::new(trace, format!("s{c}-{i:04}"), "model_generation", c * 1_000 + i);
                s.input = format!("the words of span {i} of commit {c}");
                s
            });
            st.write(spans)?;
            st.commit()?;
        }
        st.close()?;
        let st = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
        let s = st.searcher();
        let lim = Limits { cache: usize::MAX, table: crate::plan::TABLE_LIMIT, recipe: u64::MAX, bytes: u64::MAX, text: u64::MAX, fail_after: 0 };
        let room = Account::new("test-held", Phase::Load, usize::MAX);
        let held = {
            let _in = pm::enter(Phase::Load);
            let mut stage = Stage { lease: room.empty(), top: 0, held: 0, given: 0, readers: 0, marks: probe::Loading::start(0) };
            let got = phases(&s, &st.fields, &PieceHasher::default(), "t", &lim, &mut stage, &mut Work::default())?;
            assert!(got.is_ok(), "the trace loads with no limit");
            stage.held
        };
        assert_eq!(room.reserved(), 0, "the load gave back all it reserved");
        let dict = preflight::columns_dictionary(s.schema()).expect("the dictionary of the columns");
        let readers = s.segment_readers();
        let cold = readers.len() * (INVERTED + preflight::packed_read(8)) + preflight::packed_load();
        let (mut with, mut lists, mut columns) = (0usize, 0usize, 0usize);
        for seg in readers {
            let Some(info) = seg.inverted_index(st.fields.trace_id)?.terms().get(b"t")? else { continue };
            with += 1;
            lists += preflight::packed_read(info.postings_range.len());
            columns += columns_bound(seg, dict)?.expect("a layout that the preflight knows").0;
        }
        assert!(with > 0 && columns > 0 && lists > 0, "the trace is in {with} segments (columns {columns}, lists {lists})");
        eprintln!("a load of a trace in {with} of {} segments holds {held} bytes: the cold word lists {cold}, the list of segments {}, its lists of documents {lists}, its columns {columns}", readers.len(), with * size_of::<Seg>());
        assert_eq!(held, cold + with * size_of::<Seg>() + lists + columns, "a load holds the cold word lists ({cold}), the list of its {with} segments, their lists of documents ({lists}) and the bound of their columns ({columns})");
        drop(st);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
