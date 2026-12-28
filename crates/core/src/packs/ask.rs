//! The search of a store with packs (ANU-157, gate 6b of docs/pack-design.md section 13; the facts for a builder:
//! docs/agent-pack-store-search.md).
//!
//! `pack/search.rs` (gate 6a) answers a filter for the ROWS of pack files. This file is the glue between it and a
//! snapshot of a store:
//!
//! - `At`: the span index of one snapshot with the packs of the same commit. `Store::build` takes it, with no
//!   default, so a caller cannot build a query for one commit and forget the packs of it.
//! - `PackRows`: a query of the index. Its documents are the PACKED documents whose row meets the filter. The
//!   store joins it with today's query for the documents that are not packed (`joined`). No document is in both.
//! - What the search asks of the documents (`search::Rows`): the dead rows of each pack, the start of a row, the
//!   rows that meet a condition on facts. All three come from the columns of the snapshot.
//!
//! The packs are asked at once, on a bounded number of threads (8.7, change a). The answer is a set of rows for
//! each pack, so it is the same in every order and with every number of threads.
//!
//! A lost or a damaged pack is an ERROR of the call, also under `not` (section 0, rule 5).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use tantivy::query::{BitSetDocSet, BooleanQuery, ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{BitSet, DocId, DocSet, Score, Searcher, SegmentReader, TantivyError, Term, TERMINATED};

use super::{row_column, wrong, Set, Unpacked};
use crate::pack::search::{self, Limits, Question, Rows, Work, MAX_THREADS};
use crate::pack::util::{Bits, Fault, Res};
use crate::query::Filter;
use crate::span::{f, Fields};
use crate::{Error, Result};

/// What the searches of packs did in this process, for tests (`testing::pack_search_counts`): counts, never times.
pub const SEARCH_NAMES: [&str; 8] = [
    "searches that asked packs",
    "packs asked",
    "packs with no live row, not asked",
    "packs with no row inside: no byte read",
    "frames opened",
    "plain bytes of those frames",
    "rows that the lists and the facts answered",
    "rows whose text was looked at",
];
pub(crate) static SEARCHED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// A test sets the number of threads of a search of packs (0: `Limits::default`).
pub(crate) static THREADS: AtomicUsize = AtomicUsize::new(0);
/// A test sets the order in which the packs are asked (0: the order of the commit; else the seed of a shuffle).
pub(crate) static ORDER: AtomicU64 = AtomicU64::new(0);

/// The span index of one snapshot and the packs of the same commit (7.1): what a filter is built for.
#[derive(Clone)]
pub(crate) struct At(Arc<AtIn>);

struct AtIn {
    spans: Searcher,
    packs: Arc<Set>,
    /// The live rows of the packs, read once for all conditions of one call.
    live: Mutex<Option<Arc<Live>>>,
}

/// What the documents of a snapshot say of each pack of its commit. None: no live document names a row of it.
struct Live {
    packs: Vec<Option<LivePack>>,
}

struct LivePack {
    /// The rows that no live document names (section 9).
    dead: Bits,
    /// The start of each row, None for a dead one. Made when a border of a time range cuts a frame of the pack.
    starts: OnceLock<Box<[Option<i64>]>>,
}

fn index_error(e: TantivyError) -> Fault {
    Fault::Io(std::io::Error::other(format!("the span index: {e}")))
}

/// An error of the store as an error of a query of the index. `Error::Io` keeps its kind and its words.
fn through(e: Error) -> TantivyError {
    match e {
        Error::Io(e) => TantivyError::IoError(Arc::new(e)),
        other => crate::scan_stream::error(other),
    }
}

impl At {
    /// `spans` and `packs` must come from ONE snapshot (`Store::spans`, `Store::all`).
    pub(crate) fn new(spans: &Searcher, packs: &Arc<Set>) -> At {
        At(Arc::new(AtIn { spans: spans.clone(), packs: packs.clone(), live: Mutex::new(None) }))
    }

    /// A searcher with no packs: only for a store that has none.
    #[cfg_attr(not(test), allow(dead_code))] // the reference lists of the tests
    pub(crate) fn alone(spans: &Searcher) -> At {
        At::new(spans, &Set::none())
    }

    pub(crate) fn has_packs(&self) -> bool {
        !self.0.packs.is_empty()
    }

    /// Reads the two columns of every live document: which rows of which pack have a document.
    fn live(&self, fs: &Fields) -> Result<Arc<Live>> {
        let mut kept = self.0.live.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(live) = &*kept {
            return Ok(live.clone());
        }
        let set = &self.0.packs;
        let mut rows_of: Vec<Option<Bits>> = set.packs.iter().map(|_| None).collect();
        for seg in self.0.spans.segment_readers() {
            let Some(rows) = row_column(fs, seg)? else { continue };
            let ids = seg.fast_fields().u64(f::PK_PACK)?;
            for doc in 0..seg.max_doc() {
                let Some(row) = rows.first(doc) else { continue };
                if seg.is_deleted(doc) {
                    continue;
                }
                let i = set.place(ids.first(doc))?;
                let open = &set.packs[i];
                let n = open.pack(&set.counts)?.rows();
                let bits = rows_of[i].get_or_insert_with(|| Bits::new(n));
                let row = usize::try_from(row).ok().filter(|r| *r < n).ok_or_else(|| open.damaged(format!("a document names its row {row}, and it has {n} rows")))?;
                if bits.has(row) {
                    return Err(open.damaged(format!("two live documents name its row {row} (rule I4)")));
                }
                bits.set(row);
            }
        }
        let mut packs = Vec::with_capacity(rows_of.len());
        for (i, live) in rows_of.into_iter().enumerate() {
            packs.push(match live {
                None => None,
                Some(live) => {
                    let mut dead = Bits::full(set.packs[i].pack(&set.counts)?.rows());
                    dead.minus(&live);
                    Some(LivePack { dead, starts: OnceLock::new() })
                }
            });
        }
        let live = Arc::new(Live { packs });
        *kept = Some(live.clone());
        Ok(live)
    }
}

impl Set {
    /// The place of the pack that a document names in the list of this commit.
    fn place(&self, id: Option<u64>) -> Result<usize> {
        let Some(id) = id else { return Err(wrong("I4: a document has a row of a pack and names no pack".to_string())) };
        match self.packs.binary_search_by_key(&id, |p| p.named.id) {
            Ok(i) => Ok(i),
            Err(_) => Err(self.get(id).err().unwrap_or_else(|| wrong(format!("pack {id} is not in the list of the commit")))),
        }
    }
}

/// What the search asks of the documents, for one call.
struct Asking<'a> {
    at: &'a At,
    fs: &'a Fields,
    live: &'a Live,
    /// The query of each condition on facts of the filter, by its JSON (`fact_key`).
    facts: &'a HashMap<String, Box<dyn Query>>,
    /// The rows of each pack that meet a condition on facts: one pass over the index answers for all packs.
    got: Mutex<HashMap<String, Arc<Vec<Option<Bits>>>>>,
    /// The first error of the index in a condition on facts, as it came: a refusal must stay a refusal
    /// (`contains::limit_error`).
    failed: Mutex<Option<TantivyError>>,
}

/// The name of a condition on facts in the table of a call. Two filters that are equal have one name.
pub(crate) fn fact_key(facts: &Filter) -> Result<String> {
    serde_json::to_string(facts).map_err(|e| Error::InvalidQuery(format!("a filter could not be written as JSON: {e}")))
}

impl Asking<'_> {
    fn pack(&self, pack: usize) -> Res<&LivePack> {
        self.live.packs.get(pack).and_then(Option::as_ref).ok_or_else(|| Fault::Wrong("the search asked a pack that has no live row".into()))
    }

    fn index<T>(&self, r: tantivy::Result<T>) -> Res<T> {
        r.map_err(|e| {
            let fault = index_error(e.clone());
            self.failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e);
            fault
        })
    }

    /// The starts of the live rows of one pack, from the column of each segment.
    fn starts_of(&self, pack: usize) -> Res<Box<[Option<i64>]>> {
        let set = &self.at.0.packs;
        let id = set.packs[pack].named.id;
        let mut out: Vec<Option<i64>> = vec![None; self.pack(pack)?.dead.0.len() * 64];
        for seg in self.at.0.spans.segment_readers() {
            let Some(rows) = row_column(self.fs, seg).map_err(|e| Fault::Io(std::io::Error::other(e.to_string())))? else { continue };
            let (ids, starts) = (self.index(seg.fast_fields().u64(f::PK_PACK))?, self.index(seg.fast_fields().i64(f::STARTED_AT))?);
            for doc in 0..seg.max_doc() {
                if ids.first(doc) != Some(id) || seg.is_deleted(doc) {
                    continue;
                }
                if let Some(slot) = rows.first(doc).and_then(|r| out.get_mut(usize::try_from(r).ok()?)) {
                    *slot = starts.first(doc);
                }
            }
        }
        Ok(out.into())
    }

    /// The rows of every pack whose live document meets one condition on facts.
    fn facts_of(&self, key: &str) -> Res<Vec<Option<Bits>>> {
        let Some(q) = self.facts.get(key) else { return Err(Fault::Wrong(format!("the search asked a condition on facts that the store did not build: {key}"))) };
        let set = &self.at.0.packs;
        let mut out: Vec<Option<Bits>> = self.live.packs.iter().map(|p| p.as_ref().map(|p| Bits(vec![0; p.dead.0.len()]))).collect();
        let spans = &self.at.0.spans;
        let weight = self.index(q.weight(EnableScoring::disabled_from_searcher(spans)))?;
        for seg in spans.segment_readers() {
            let Some(rows) = row_column(self.fs, seg).map_err(|e| Fault::Io(std::io::Error::other(e.to_string())))? else { continue };
            let ids = self.index(seg.fast_fields().u64(f::PK_PACK))?;
            let mut scorer = self.index(weight.scorer(seg, 1.0))?;
            let mut doc = scorer.doc();
            while doc != TERMINATED {
                if let (Some(row), false) = (rows.first(doc), seg.is_deleted(doc)) {
                    let at = ids.first(doc).and_then(|id| set.packs.binary_search_by_key(&id, |p| p.named.id).ok());
                    // A row that `live` did not take is not in a set: `live` refused every document that is wrong.
                    if let Some(bits) = at.and_then(|i| out[i].as_mut()).filter(|b| (row as usize) < b.0.len() * 64) {
                        bits.set(row as usize);
                    }
                }
                doc = scorer.advance();
            }
        }
        Ok(out)
    }
}

impl Rows for Asking<'_> {
    fn dead(&self, pack: usize) -> Option<&Bits> {
        // A pack with no live row is never asked (`PackRows::ask`).
        self.live.packs.get(pack).and_then(Option::as_ref).map(|p| &p.dead)
    }

    fn start(&self, pack: usize, row: usize) -> Res<i64> {
        let p = self.pack(pack)?;
        let starts = match p.starts.get() {
            Some(s) => s,
            None => {
                let made = self.starts_of(pack)?;
                p.starts.get_or_init(|| made)
            }
        };
        starts.get(row).copied().flatten().ok_or_else(|| Fault::Wrong(format!("the search asked the start of row {row}, and no live document with a start names it")))
    }

    fn fact(&self, pack: usize, facts: &Filter) -> Res<Bits> {
        let key = fact_key(facts).map_err(|e| Fault::Wrong(e.to_string()))?;
        let mut got = self.got.lock().unwrap_or_else(|e| e.into_inner());
        let all = match got.get(&key) {
            Some(all) => all.clone(),
            None => {
                let all = Arc::new(self.facts_of(&key)?);
                got.insert(key, all.clone());
                all
            }
        };
        drop(got);
        all.get(pack).and_then(|b| b.clone()).ok_or_else(|| Fault::Wrong("the search asked a pack that has no live row".into()))
    }
}

/// The rows of each pack that meet the filter. None: no row of the pack.
struct Found {
    rows: Vec<Option<Bits>>,
}

/// The packed documents of one snapshot whose row meets a filter: a query of the span index.
#[derive(Clone)]
pub(crate) struct PackRows {
    at: At,
    fs: Fields,
    question: Arc<Question>,
    facts: Arc<HashMap<String, Box<dyn Query>>>,
    /// The answer, kept for the next run of this query on its snapshot.
    found: Arc<Mutex<Option<Arc<Found>>>>,
}

impl std::fmt::Debug for PackRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PackRows({} packs)", self.at.0.packs.packs.len())
    }
}

impl PackRows {
    /// `facts`: the query of each condition on facts of `filter`, by `fact_key`.
    pub(crate) fn new(at: &At, fs: Fields, filter: &Filter, facts: HashMap<String, Box<dyn Query>>) -> Result<PackRows> {
        let question = Question::new(filter).map_err(|e| match e {
            search::Error::Query(why) => Error::InvalidQuery(why),
            search::Error::Pack(fault) => wrong(fault.to_string()),
        })?;
        Ok(PackRows { at: at.clone(), fs, question: Arc::new(question), facts: Arc::new(facts), found: Arc::default() })
    }

    /// Asks every pack that has a live row, several at once (8.7, change a).
    fn ask(&self) -> tantivy::Result<Arc<Found>> {
        let mut kept = self.found.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = &*kept {
            return Ok(found.clone());
        }
        let live = self.at.live(&self.fs).map_err(through)?;
        let set = &self.at.0.packs;
        let mut order: Vec<usize> = (0..set.packs.len()).filter(|i| live.packs[*i].is_some()).collect();
        SEARCHED[0].fetch_add(1, Relaxed);
        SEARCHED[1].fetch_add(order.len() as u64, Relaxed);
        SEARCHED[2].fetch_add((set.packs.len() - order.len()) as u64, Relaxed);
        shuffle(&mut order, ORDER.load(Relaxed));
        let asking = Asking { at: &self.at, fs: &self.fs, live: &live, facts: &self.facts, got: Mutex::default(), failed: Mutex::new(None) };
        let limits = Limits::default();
        let threads = match THREADS.load(Relaxed) {
            0 => limits.threads,
            n => n,
        }
        .clamp(1, MAX_THREADS)
        .min(order.len().max(1));
        type One = std::result::Result<(Bits, Work), Error>;
        let one = |i: usize| -> One {
            let open = &set.packs[i];
            let pack = open.pack(&set.counts)?;
            let mut work = Work::default();
            match self.question.rows_of(pack, i, &asking, &limits, &mut work) {
                Ok(rows) => Ok((rows, work)),
                Err(search::Error::Query(why)) => Err(Error::InvalidQuery(why)),
                Err(search::Error::Pack(fault)) => Err(open.fault(fault)),
            }
        };
        let mut each: Vec<Option<One>> = set.packs.iter().map(|_| None).collect();
        let (next, got) = (AtomicUsize::new(0), Mutex::new(&mut each));
        // Every pack is asked, also after one failed: the error of the call is the one of the first pack of the
        // commit that failed, the same in every order and in every run.
        let job = || loop {
            let Some(&i) = order.get(next.fetch_add(1, Relaxed)) else { break };
            let r = one(i);
            got.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
        };
        std::thread::scope(|s| {
            for _ in 1..threads {
                // No thread to have (the limit of the system, F25): the threads that are there do the work.
                if std::thread::Builder::new().name("magpie-pack-search".into()).spawn_scoped(s, job).is_err() {
                    break;
                }
            }
            job()
        });
        // An error of the index in a condition on facts, as the index gave it.
        if let Some(e) = asking.failed.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(e);
        }
        let (mut rows, mut sum) = (Vec::with_capacity(each.len()), [0u64; 5]);
        for (i, e) in each.into_iter().enumerate() {
            rows.push(match (e, live.packs[i].is_some()) {
                (None, false) => None,
                (None, true) => return Err(through(set.packs[i].damaged("the search did not ask it"))),
                (Some(Err(e)), _) => return Err(through(e)),
                (Some(Ok((rows, work))), _) => {
                    for (slot, n) in sum.iter_mut().zip([work.left_out, work.frames, work.plain, work.sure, work.looked]) {
                        *slot += n;
                    }
                    (!rows.empty()).then_some(rows)
                }
            });
        }
        for (slot, n) in SEARCHED[3..].iter().zip(sum) {
            slot.fetch_add(n, Relaxed);
        }
        let found = Arc::new(Found { rows });
        *kept = Some(found.clone());
        Ok(found)
    }
}

/// The order of a test: a shuffle by a seed. 0 leaves the order of the commit.
fn shuffle(order: &mut [usize], mut seed: u64) {
    if seed == 0 {
        return;
    }
    for i in (1..order.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

impl Query for PackRows {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(PackWeight { at: self.at.clone(), fs: self.fs, found: self.ask()? }))
    }

    fn query_terms<'a>(&'a self, _: &mut dyn FnMut(&'a Term, bool)) {}
}

struct PackWeight {
    at: At,
    fs: Fields,
    found: Arc<Found>,
}

impl PackWeight {
    /// The documents of one segment whose row is in the answer.
    fn docs(&self, seg: &SegmentReader) -> tantivy::Result<Option<BitSet>> {
        let Some(rows) = row_column(&self.fs, seg).map_err(through)? else { return Ok(None) };
        // The answer is of one snapshot: its dead rows came from the documents of that snapshot alone.
        if !self.at.0.spans.segment_readers().iter().any(|s| s.segment_id() == seg.segment_id() && s.delete_opstamp() == seg.delete_opstamp()) {
            return Err(TantivyError::InternalError(format!(
                "a filter with a text was built for one snapshot of the store and is run on another: segment {} is not in its snapshot",
                seg.segment_id().short_uuid_string()
            )));
        }
        let set = &self.at.0.packs;
        let ids = seg.fast_fields().u64(f::PK_PACK)?;
        let mut docs = BitSet::with_max_value(seg.max_doc());
        for doc in 0..seg.max_doc() {
            let Some(row) = rows.first(doc) else { continue };
            if seg.is_deleted(doc) {
                continue;
            }
            let i = set.place(ids.first(doc)).map_err(through)?;
            if self.found.rows[i].as_ref().is_some_and(|b| (row as usize) < b.0.len() * 64 && b.has(row as usize)) {
                docs.insert(doc);
            }
        }
        Ok(Some(docs))
    }
}

impl Weight for PackWeight {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        Ok(match self.docs(seg)? {
            Some(docs) => Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)),
            None => Box::new(EmptyScorer),
        })
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.docs(seg)?.is_some_and(|docs| docs.contains(doc)) {
            true => Ok(Explanation::new("the row of the document in its pack meets the filter", 1.0)),
            false => Err(TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}

/// The documents of a filter in a store with packs (8.1): `live`, today's query, answers for the documents that
/// are not packed, and `rows` for the packed ones. Never both for one document.
pub(crate) fn joined(live: Box<dyn Query>, rows: PackRows) -> Box<dyn Query> {
    Box::new(BooleanQuery::union(vec![Box::new(Unpacked(live)), Box::new(rows)]))
}

#[cfg(all(test, feature = "test-next-format"))]
mod tests {
    use tantivy::collector::Count;

    use super::At;
    use crate::{Durability, Filter, Options, Span, Store, Text};

    /// The answer of the packs is of ONE snapshot: its dead rows came from the documents of that snapshot. A query
    /// with a text that is run on another snapshot is an error, never an answer of old rows.
    #[test]
    fn a_query_with_a_text_is_refused_on_another_snapshot() {
        let dir = std::env::temp_dir().join(format!("magpie-pack-ask-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
        let span = |id: &str, text: &str| {
            let mut s = Span::new("a", id, "agent_run", 0);
            s.input = text.into();
            s
        };
        store.write(vec![span("s1", "keep this"), span("s2", "keep more")]).unwrap();
        store.commit().unwrap();
        crate::store::testing::publish_packs(&store, &["a".to_string()], None).unwrap();
        let word = Filter { text: Some(Text::Words("keep".into())), ..Default::default() };
        let (old, old_packs) = store.spans();
        let q = store.build(&At::new(&old, &old_packs), &word).unwrap();
        assert_eq!(old.search(&*q, &Count).unwrap(), 2);
        // The next snapshot: one packed span is replaced, so its row is dead there.
        store.upsert(vec![span("s1", "other words")]).unwrap();
        store.commit().unwrap();
        let (new, new_packs) = store.spans();
        let e = new.search(&*q, &Count).unwrap_err().to_string();
        assert!(e.contains("built for one snapshot of the store and is run on another"), "{e}");
        // On its own snapshot the old query still has its answer, and a query for the new one has the new answer.
        assert_eq!(old.search(&*q, &Count).unwrap(), 2);
        assert_eq!(new.search(&*store.build(&At::new(&new, &new_packs), &word).unwrap(), &Count).unwrap(), 1);
        store.close().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
