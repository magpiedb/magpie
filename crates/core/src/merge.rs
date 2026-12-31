//! The merge rule of both indexes.
//!
//! Tantivy's `LogMergePolicy` has two problems for us.
//!
//! 1. No size limit. It merges all segments of one size level at once (8 or more), so segment sizes depend on
//!    chance: one merge can put most of an index into one segment. A query works on one segment per thread, so it
//!    then runs on about one thread. Seen in FINDINGS F21: one `traces/` segment held 86% of the summaries, and
//!    the list of all traces took twice as long.
//! 2. No time. It groups segments by size only. A commit of a bulk load makes one big and one small segment, next
//!    to each other in time; the big ones merged with big ones and the small with small, so two rows of segments
//!    covered the same time twice (F28, F29). A segment that covers one stretch of time, and no other segment
//!    covers it, can be skipped by a time filter and dropped as a whole file when it is older than the retention
//!    limit.
//!
//! This rule puts the segments in the order of their newest document and merges only neighbours in that order,
//! the way Lucene's `LogMergePolicy` does with its own order (Quickwit's rule: "a similar size, and a close time
//! span"). Size levels decide when: 8 neighbours of about one size make one segment of the next level. A cap
//! limits the result. A segment over half the cap is finished: it is not merged again, unless a third of it is
//! deleted (`Seg::open`).
//!
//! Retention (`Store::drop_before`) deletes the oldest documents. A segment wholly before the cutoff goes as a
//! file, with no merge. The one segment that crosses the cutoff keeps dead documents at its old end, and each
//! later drop adds some, until it is wholly old and goes too. Such a segment is not written again for its dead
//! documents, if all of it is old within 7 days. On 10 M spans with one drop per day, the rule "a third dead:
//! write it again" wrote 5.7 M documents again to drop 9.7 M; without it, none (ANU-37,
//! `results/retention-10m-daily*.json`). The price: the dead documents of that one segment stay on disk until it
//! goes.
//!
//! `Store::purge_deleted` writes segments again to take deleted documents off the disk. A segment that is written
//! again alone comes out smaller, and can be under half the cap then: the rule would join it with its neighbours,
//! and write it a second time. So the purge asks this rule which neighbours to join in the same step
//! (`CappedMerges::purge_plan`).

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tantivy::index::{SegmentComponent, SegmentId};
use tantivy::merge_policy::{MergeCandidate, MergePolicy};
use tantivy::{Index, SegmentMeta, SegmentReader};

use crate::store::testing::{add_count, add_time};

/// A finished segment with more deleted documents than this share is written again, alone.
const DEAD_RATIO: f32 = 0.3;
/// A segment that crosses the retention cutoff keeps its dead documents if all of it is old within this time (ms):
/// 7 days. A store with little traffic can have a segment that covers months; that one is written again by the rule
/// above, so dropped spans do not stay in a file for months.
const RETIRE_WITHIN_MS: i64 = 7 * 86_400_000;
/// Neighbours per merge (Tantivy's default `min_num_segments`).
const MERGE_FACTOR: usize = 8;
/// The neighbours of one merge of the rule, at least and at most.
const RULE: (usize, usize) = (MERGE_FACTOR, MERGE_FACTOR);
/// The most of a merge after a load (`CappedMerges::join`). Nothing joins later what it leaves: with 8 at most, a load of
/// 28 groups stayed 3 segments and 4 small ones. Each document is written again once, as with 8. Not more than 32: a
/// merge thread keeps one unpacked block for each of 64 files, two for a segment. With more, every read unpacked its
/// block again, and the merges of `heavy` with pieces did 2.3 times the work.
const AFTER_LOAD: usize = crate::packed::LAST_FILES / 2;
/// A size level spans `MERGE_FACTOR ^ LEVEL_SPAN` = 4.8 times in documents (Lucene's `LEVEL_LOG_SPAN`). Tantivy's
/// levels span 1.7 times: too narrow to hold the two segment sizes of one commit.
const LEVEL_SPAN: f64 = 0.75;
/// All segments under this size are one level (Tantivy's default `min_layer_size`).
const MIN_LEVEL_DOCS: usize = 10_000;
/// The grow rule (D703): a merge gives at least this many times the documents of its oldest segment (3 / 2). Else the
/// rule passes over that segment (`merge_run`).
const GROW: (usize, usize) = (3, 2);
/// Does the grow rule hold in `traces/` too? This is the one place. `false`: the span index only. With `true` fewer bytes
/// are written, but paging the traces is slower, and the summary of a deleted trace, with its previews of the input and
/// the output, stays on the disk longer: there every commit replaces summaries, so `Seg::take` cannot tell a delete
/// (`results/cost-2026-12-26/merge-grow/README.md`).
const GROW_TRACES: bool = false;
/// `Cap::Share` never goes below this: smaller indexes are searched on one thread anyway (`query.rs`, `run`).
const MIN_SHARE_DOCS: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cap {
    /// No merge makes a segment with more documents than this.
    Docs(usize),
    /// The cap is all documents divided by this, so a query can use that many threads.
    Share(usize),
}

/// The times of a segment's oldest and newest document (ms), deleted ones included. None: not known, or the
/// segment has no document with a time.
pub(crate) type TimesOf = Arc<dyn Fn(&SegmentMeta) -> Option<(i64, i64)> + Send + Sync>;

/// A `TimesOf` that reads the smallest and the largest value of the column `field` from the segment's files, once
/// per segment. One of these lives as long as its index writer: a store makes a new `CappedMerges` when its cap
/// moves.
pub(crate) fn segment_times(index: Index, field: &'static str) -> TimesOf {
    let known: Mutex<HashMap<SegmentId, Option<(i64, i64)>>> = Mutex::new(HashMap::new());
    Arc::new(move |meta: &SegmentMeta| {
        if let Some(t) = known.lock().unwrap().get(&meta.id()) {
            return *t;
        }
        // A segment that cannot be read now (a merge just took its files) is not remembered.
        let col = SegmentReader::open(&index.segment(meta.clone())).ok()?.fast_fields().i64(field).ok()?;
        let t = (col.values.num_vals() > 0).then(|| (col.min_value(), col.max_value()));
        let mut known = known.lock().unwrap();
        if known.len() >= 100_000 {
            known.clear(); // ids of merged segments never come back; the live ones are read again
        }
        known.insert(meta.id(), t);
        t
    })
}

/// Every committed segment of the index. Tantivy gives a merge rule only the segments that no running merge
/// holds; the rule needs the others too, to see that two segments are not neighbours (`CappedMerges`).
pub(crate) type Committed = Arc<dyn Fn() -> Vec<SegmentMeta> + Send + Sync>;

/// A `Committed` that reads the index's `meta.json` (it is written before the merge rule is asked).
pub(crate) fn committed_of(index: Index) -> Committed {
    Arc::new(move || index.searchable_segment_metas().unwrap_or_default())
}

#[derive(Clone)]
pub(crate) struct CappedMerges {
    cap: Cap,
    times: TimesOf,
    committed: Committed,
    /// The cutoff of the last retention drop (ms); `i64::MIN`: none. A segment with a document older than this is
    /// on its way out: it is not written again for its dead documents.
    retire_before: Arc<AtomicI64>,
    /// The committed segments that no merge held when the rule was last asked: those it was given, minus those it
    /// put into a merge then. For `purge_plan` and `now`. `with_cap` keeps it. None: nobody asked yet (the store has
    /// made no commit since it opened), so no merge runs.
    free: Arc<Mutex<Option<HashSet<SegmentId>>>>,
    /// The room on the disk for a merge (`with_room`). None: every merge of the rule starts.
    room: Option<(BytesOf, Room)>,
    /// The committed segments that a running merge holds, each with its bytes (`compute_merge_candidates`): what
    /// the store keeps room for. A segment leaves it when its merge has ended.
    in_merge: Arc<Mutex<HashMap<SegmentId, u64>>>,
    /// The merge of each segment in `in_merge` that this rule started: segment -> the first segment of its merge.
    /// For `running` (a count of merges, `testing::COMMIT_TIMES`, ANU-89 step 4).
    merge_of: Arc<Mutex<HashMap<SegmentId, SegmentId>>>,
    /// A load runs (bulk.rs, D602): its segments wait, and the rule starts no merge while the index has fewer than
    /// `HOLD_SEGMENTS`. A merge next to a load takes the CPUs that make the segments, and a `close` waits for it.
    hold: Arc<AtomicBool>,
}

/// With a load running, merges start from this many segments on: a load of any size keeps a bounded number. (With 64
/// the merges ran next to most of a load of 4.8 GB, and it took 34.6 s in place of 21.5 s, F156.)
const HOLD_SEGMENTS: usize = 200;

/// What `CappedMerges::join` makes in the traces index has at most this many documents: some seconds of one thread.
const JOIN_DOCS: usize = 1 << 20;
/// `CappedMerges::join` makes no segment smaller than this: below it the number of segments costs a query nothing.
const JOIN_FROM: usize = MIN_LEVEL_DOCS;

/// Is there room on the volume for one more merge (space.rs, docs/agent-storage.md "A full disk")? A merge writes
/// its whole new segment before the old ones go. Asked with the bytes of the segments that the running merges
/// hold, and with the bytes of the segments of one merge that the rule wants to start (0: only to say what runs).
/// False: that merge does not start now; the rule is asked again after the next commit and after each merge, so it
/// starts when there is room. It changes nothing in WHICH segments the rule joins.
pub(crate) type Room = Arc<dyn Fn(u64, u64) -> bool + Send + Sync>;

/// The bytes of the files of segments on disk, by segment id (an id with no file: 0): the new segment of a merge is
/// at most as large as its parts. One call for every segment that a call of the rule needs.
pub(crate) type BytesOf = Arc<dyn Fn(&[&SegmentMeta]) -> HashMap<SegmentId, u64> + Send + Sync>;

/// The files of a segment that never change once it is written: one per extension of Tantivy 0.27's built-in plugins
/// (`index.rs` `builtin_plugins`: the inverted index `fieldnorm`, `term`, `idx`, `pos`; the fast fields `fast`; the doc
/// store `store`). This crate adds no plugin of its own: a plugin with a file of its own must be added here
/// (`kept_sizes_are_the_sizes_in_the_folder_and_the_same_merges_start` compares with a read of the whole folder and fails without it).
const BODY: [SegmentComponent; 6] = [
    SegmentComponent::FieldNorms,
    SegmentComponent::Terms,
    SegmentComponent::Postings,
    SegmentComponent::Positions,
    SegmentComponent::FastFields,
    SegmentComponent::Store,
];

/// A `BytesOf` that keeps the bytes of each segment by its id, and reads no folder (ANU-89 step 1). A segment's files
/// never change once it is written (Tantivy publishes only finished files, and a merge writes a new segment with a
/// new id), so the six files of `BODY` are looked at once, by name, the first time a call asks for the segment. Its
/// deletes are a file of their own, `<id>.<opstamp>.del`: a new delete commit gives the segment a new opstamp and a
/// new file, so that file is looked at once per opstamp that the meta names. A segment that a merge removed is never
/// asked again (ids never come back); the ids are forgotten all at once at 100,000, like `segment_times`.
/// `looks`: the place in `testing::COMMIT_TIMES` that counts the files looked at.
///
/// Before, the rule read the folder of the index, once per segment and then once per call (F125). On the 1 B load
/// of F137 that was still 34 reads per harness commit of a folder of 4,700 files: the rule grew 8.8 times. A read
/// of the folder also counted files that the meta no longer names (a `.del` of an older opstamp that the garbage
/// collection has not removed yet, a `.store.temp`); these are not counted now.
pub(crate) fn segment_bytes(dir: std::path::PathBuf, looks: usize) -> BytesOf {
    // segment id -> (the bytes of its body files, its delete file as (opstamp, bytes))
    let known: Mutex<HashMap<SegmentId, (u64, Option<(u64, u64)>)>> = Mutex::new(HashMap::new());
    Arc::new(move |metas: &[&SegmentMeta]| {
        let len = |m: &SegmentMeta, c: SegmentComponent| -> u64 {
            crate::store::testing::add_count(looks, 1);
            std::fs::metadata(dir.join(m.relative_path(c))).map_or(0, |x| x.len())
        };
        let mut known = known.lock().unwrap();
        if known.len() >= 100_000 {
            known.clear();
        }
        metas
            .iter()
            .map(|m| {
                let e = known.entry(m.id()).or_insert_with(|| (BODY.iter().map(|c| len(m, c.clone())).sum(), None));
                let del = match m.delete_opstamp() {
                    None => 0,
                    Some(op) => match e.1 {
                        Some((o, b)) if o == op => b,
                        _ => {
                            let b = len(m, SegmentComponent::Delete);
                            e.1 = Some((op, b));
                            b
                        }
                    },
                };
                (m.id(), e.0 + del)
            })
            .collect()
    })
}

impl std::fmt::Debug for CappedMerges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CappedMerges").field("cap", &self.cap).finish_non_exhaustive()
    }
}

/// A segment as the rule sees it. In `purge_plan` also the result of a merge that the plan holds.
#[derive(Clone, Debug)]
struct Seg {
    /// The segments in it, oldest first.
    ids: Vec<SegmentId>,
    /// The time of its newest document (ms). Not known: `i64::MAX`, so it counts as the newest.
    newest: i64,
    /// Live documents.
    docs: usize,
    /// Live and deleted documents.
    max_doc: usize,
    /// A running merge holds it: a wall. It is in no merge, and the segments on its two sides are not neighbours.
    held: bool,
    /// Worth writing again alone, to drop its deleted documents (`CappedMerges::seg`).
    dead: bool,
    /// The grow rule never passes over it: the merge takes deleted documents off the disk. In the span index: it has ANY
    /// deleted document. In `traces/`, where each commit replaces summaries: it is `dead`.
    take: bool,
}

impl Seg {
    /// More than a third of its documents are deleted.
    fn many_dead(&self) -> bool {
        self.max_doc > 0 && (self.max_doc - self.docs) as f32 / self.max_doc as f32 > DEAD_RATIO
    }

    /// An open segment can still merge with its neighbours; a finished one is left alone. A segment is finished
    /// when it is over half the cap.
    ///
    /// `count_dead` (the span index, `Cap::Docs`): its deleted documents count too, until a third of it is dead.
    /// A delete of one user takes a few documents out of every segment, and with live documents alone the finished
    /// segments of a bulk load, which are just over half the cap, were open again and merged in pairs. On 10 M
    /// spans a delete of 5% made the rule write 8.2 M of 9.5 M spans again (FINDINGS F37, ANU-65).
    ///
    /// Not with `Cap::Share` (the traces index): only live documents count there, as before. That cap is a share
    /// of the live documents, so a delete moves the line down too. And the traces index replaces summaries at
    /// every commit: with deleted documents counted, a live load ended with 21 segments and 30,628 deleted
    /// documents in that index, against 14 and 23,584 (ANU-65, `results/live-small-anu65-*.json`).
    fn open(&self, cap: usize, count_dead: bool) -> bool {
        self.docs <= cap / 2 && (!count_dead || self.max_doc <= cap / 2 || self.many_dead())
    }
}

impl CappedMerges {
    pub fn new(cap: Cap, times: TimesOf, committed: Committed, retire_before: Arc<AtomicI64>) -> CappedMerges {
        CappedMerges { cap, times, committed, retire_before, free: Arc::default(), room: None, in_merge: Arc::default(), merge_of: Arc::default(), hold: Arc::default() }
    }

    /// The same rule, with a look at the room on the disk before each merge (`Room`).
    pub fn with_room(self, bytes: BytesOf, room: Room) -> CappedMerges {
        CappedMerges { room: Some((bytes, room)), ..self }
    }

    /// The same rule with another cap.
    pub fn with_cap(&self, cap: Cap) -> CappedMerges {
        CappedMerges { cap, ..self.clone() }
    }

    /// The merges of committed segments that run now, as the rule last saw them, and the bytes of their segments
    /// (ANU-89 step 4: `testing::COMMIT_TIMES`, read at the start of each commit). Known only with the room on
    /// (`with_room`): else (0, 0). A held segment of a merge that this rule did not start (a purge) counts as a merge
    /// of its own.
    pub fn running(&self) -> (u64, u64) {
        let in_merge = self.in_merge.lock().unwrap();
        let merge_of = self.merge_of.lock().unwrap();
        let merges: HashSet<SegmentId> = in_merge.keys().map(|id| *merge_of.get(id).unwrap_or(id)).collect();
        (merges.len() as u64, in_merge.values().sum())
    }

    /// Do the merges wait (a load runs)?
    pub fn hold(&self, on: bool) {
        self.hold.store(on, Relaxed);
    }

    /// The merges after a load (bulk.rs, D606), of the committed segments that no merge holds: those of the rule, and
    /// also fewer than 8 neighbours. The rule waits for 8 because the next commit brings one more; after a load nothing
    /// may come. Without it up to 7 groups stayed apart: 1.6% more disk (`small`). And a load makes few commits, so its
    /// summaries lie in a few segments, next to the old versions that its later commits replaced, where the 60 small
    /// commits of the same load before became one: a sum over 7 days took 1.6 times as long (`heavy`, F155).
    ///
    /// A store that opens and closes often must not write the same documents again and again: a merge that the rule
    /// would not make yet is made only when it doubles its largest segment at least.
    pub fn join(&self) -> Vec<Vec<SegmentId>> {
        let mut segments = (self.committed)();
        if let Some(free) = &*self.free.lock().unwrap() {
            let in_merge = self.in_merge.lock().unwrap();
            segments.retain(|s| free.contains(&s.id()) && !in_merge.contains_key(&s.id()));
        }
        self.candidates(&segments, true).into_iter().map(|c| c.0).collect()
    }

    /// The merges of `join` among these segments: those of at most 8 neighbours, or, when they leave fewer segments,
    /// those of up to `AFTER_LOAD` (which double their largest segment at least) and of 8 in what is between them.
    fn join_among(&self, order: &[Seg], cap: usize, count_dead: bool) -> Vec<Range<usize>> {
        let summaries = !matches!(self.cap, Cap::Docs(_));
        // Summaries: segments of any size, because the old versions lie in all of them.
        let after_load = |order: &[Seg], most| merges(order, if summaries { cap.min(JOIN_DOCS) } else { cap }, count_dead, (2, most), !summaries, false);
        let doubles = |order: &[Seg], from: usize| {
            let docs = || order.iter().map(|s| s.docs);
            let all: usize = docs().sum();
            all >= from && all >= 2 * docs().max().unwrap_or(0)
        };
        let eight = |part: Range<usize>| {
            let order = &order[part.clone()];
            let rule = merges(order, cap, count_dead, RULE, true, false);
            let mut out = after_load(order, MERGE_FACTOR);
            out.retain(|r| rule.contains(r) || doubles(&order[r.clone()], JOIN_FROM));
            out.into_iter().map(move |r| part.start + r.start..part.start + r.end)
        };
        let (mut wide, mut start) = (vec![], 0);
        for r in after_load(order, AFTER_LOAD) {
            if r.len() > MERGE_FACTOR && doubles(&order[r.clone()], 0) {
                wide.extend(eight(start..r.start));
                start = r.end;
                wide.push(r);
            }
        }
        wide.extend(eight(start..order.len()));
        let narrow: Vec<Range<usize>> = eight(0..order.len()).collect();
        let gone = |out: &[Range<usize>]| out.iter().map(|r| r.len() - 1).sum::<usize>();
        if gone(&wide) > gone(&narrow) { wide } else { narrow }
    }

    /// Does the grow rule hold in this index (`GROW_TRACES`)? For the merges of live writes and for the plan of a purge:
    /// the two must agree. Never for `join_among`: after a load nothing may come that would take the rest.
    fn grow(&self) -> bool {
        GROW_TRACES || matches!(self.cap, Cap::Docs(_))
    }

    /// The cap in documents, and whether deleted documents count for "finished" (`Seg::open`).
    fn cap(&self, segments: &[SegmentMeta]) -> (usize, bool) {
        let n = match self.cap {
            Cap::Docs(n) => n.max(2),
            Cap::Share(parts) => (segments.iter().map(|s| s.num_docs() as usize).sum::<usize>() / parts.max(1)).max(MIN_SHARE_DOCS),
        };
        (n, matches!(self.cap, Cap::Docs(_)))
    }

    fn seg(&self, s: &SegmentMeta, held: bool) -> Seg {
        let times = (self.times)(s);
        let mut seg = Seg { ids: vec![s.id()], newest: times.map_or(i64::MAX, |t| t.1), docs: s.num_docs() as usize, max_doc: s.max_doc() as usize, held, dead: false, take: false };
        // Is it worth writing again alone, to drop its deleted documents? Not a segment that crosses the retention
        // cutoff: its dead documents are the old ones, and the rest of it gets old too, soon. It goes as a whole
        // file then (module doc).
        let cutoff = self.retire_before.load(Relaxed);
        let retiring = times.is_some_and(|(oldest, newest)| oldest < cutoff && newest.saturating_sub(cutoff) <= RETIRE_WITHIN_MS);
        seg.dead = seg.many_dead() && (!retiring || crate::store::testing::REWRITE_RETIRING.load(Relaxed));
        seg.take = if matches!(self.cap, Cap::Docs(_)) { seg.max_doc > seg.docs } else { seg.dead };
        seg
    }

    /// Oldest first, by the newest document. `held`: the segments that a running merge holds. Tantivy does not
    /// give them to the rule. Without them, the segments on both sides of a running merge look like neighbours,
    /// and their merge covers the time of the one in between (seen on 10 M spans: a segment over 43% of the time
    /// range). They stand in the order as walls.
    fn order(&self, listed: &[SegmentMeta], held: &[SegmentMeta]) -> Vec<Seg> {
        let mut order: Vec<Seg> = listed.iter().map(|s| self.seg(s, false)).chain(held.iter().map(|s| self.seg(s, true))).collect();
        order.sort_by_key(|s| (s.newest, s.ids[0]));
        order
    }

    /// The segments among `touched` that are written again ALONE now, to drop their deleted documents (the tight pack,
    /// docs/pack-design.md 5.6, D-pack-fs-8): each is more than `DEAD_RATIO` dead, is not on its way out by retention,
    /// has a live document, and no merge holds it. `touched`: the segments that a pack job just took documents out of.
    ///
    /// Why not the rule itself: an open segment with an open neighbour waits for 8 neighbours (`merge_run`), also when
    /// most of it is dead, and in a store with no more writes they never come. The old text of the packed spans then
    /// stays on the disk next to its pack. For the dead documents of plain replaces the wait is right: the next
    /// commits bring the neighbours, and a rewrite of each small new segment alone would write every span more often.
    /// So only the segments of a pack job are asked. A later look asks again for those that waited, and once after an
    /// open (`Writer::dead_text_look`).
    ///
    /// The room on the disk is asked as for a merge of the rule, and a segment that gets it counts as in a merge
    /// (`running`), until a commit no longer names it.
    ///
    /// The second answer: how many are over the line and wait, because a merge holds them or the disk has no room.
    pub fn dead_alone(&self, touched: &HashSet<SegmentId>) -> (Vec<SegmentId>, usize) {
        let mut dead = self.over_the_line();
        dead.retain(|s| touched.contains(&s.id()));
        let all = dead.len();
        let free = self.free.lock().unwrap().clone();
        let mut in_merge = self.in_merge.lock().unwrap();
        dead.retain(|s| free.as_ref().is_none_or(|f| f.contains(&s.id())) && !in_merge.contains_key(&s.id()));
        let Some((bytes_of, room)) = &self.room else { return (dead.iter().map(|s| s.id()).collect(), all - dead.len()) };
        let size = bytes_of(&dead.iter().collect::<Vec<_>>());
        let mut running: u64 = in_merge.values().sum();
        let mut out = Vec::new();
        for s in &dead {
            let wanted = size.get(&s.id()).copied().unwrap_or(0);
            if room(running, wanted) {
                running += wanted;
                in_merge.insert(s.id(), wanted);
                self.merge_of.lock().unwrap().insert(s.id(), s.id());
                out.push(s.id());
            }
        }
        let waits = all - out.len();
        (out, waits)
    }

    /// The committed segments that are more than `DEAD_RATIO` dead, have a live document and are not on their way out by
    /// retention: what `dead_alone` can write again.
    pub fn over_the_line(&self) -> Vec<SegmentMeta> {
        (self.committed)().into_iter().filter(|s| s.num_docs() > 0 && self.seg(s, false).dead).collect()
    }

    /// The merges of `Store::purge_deleted` in this index: each list is one merge, oldest segment first. Every
    /// committed segment with a deleted document is in one of them.
    ///
    /// A segment that is written again alone has fewer documents after it. If that puts it under half the cap, it
    /// is open again, and the rule joins it with its neighbours: it is written twice. On 10 M spans, after a
    /// delete of 5%, the purge wrote 9.5 M documents and the rule then 6.2 M more (ANU-65). So the plan asks the
    /// rule: "if each of these segments had no deleted document, what would you merge?", again and again until
    /// the rule has no more merge. Each group of the answer is one merge here. Then every live document is written
    /// at most once, and the rule finds nothing to join after the purge.
    ///
    /// - A group can hold a segment with no deleted document (a neighbour that the rule would join): the purge
    ///   writes it too. A group with no deleted document at all is not in the plan: that merge is the rule's.
    /// - A segment that a running merge holds is a wall, as in the rule. If it has deleted documents it is a
    ///   merge of its own here: the purge and the running merge race, and one of the two is thrown away.
    pub fn purge_plan(&self) -> Vec<Vec<SegmentMeta>> {
        let free = self.free.lock().unwrap().clone().unwrap_or_default();
        let (listed, held): (Vec<SegmentMeta>, Vec<SegmentMeta>) = (self.committed)().into_iter().partition(|s| free.contains(&s.id()));
        let (cap, count_dead) = self.cap(&listed);
        let mut order = self.order(&listed, &held);
        for s in order.iter_mut().filter(|s| !s.held) {
            (s.max_doc, s.dead, s.take) = (s.docs, false, false); // as it is after the purge
        }
        loop {
            let mut next = merges(&order, cap, count_dead, RULE, true, self.grow());
            if next.is_empty() {
                break;
            }
            // From the newest on, so that the places of the older ones stay.
            next.sort_by_key(|r| std::cmp::Reverse(r.start));
            for r in next {
                let docs = order[r.clone()].iter().map(|s| s.docs).sum();
                let joined = Seg {
                    ids: order[r.clone()].iter().flat_map(|s| s.ids.iter().copied()).collect(),
                    newest: order[r.clone()].iter().map(|s| s.newest).max().expect("a merge has a segment"),
                    docs,
                    max_doc: docs,
                    held: false,
                    dead: false,
                    take: false,
                };
                order.splice(r, [joined]);
            }
        }
        let mut metas: HashMap<SegmentId, SegmentMeta> = listed.into_iter().chain(held).map(|s| (s.id(), s)).collect();
        let groups = order.into_iter().map(|s| s.ids.iter().filter_map(|id| metas.remove(id)).collect::<Vec<_>>());
        groups.filter(|g| g.iter().any(|s| s.num_deleted_docs() > 0)).collect()
    }
}

/// The merges of the rule for segments in time order (`CappedMerges::order`): each is a stretch of `order`. `parts`:
/// the neighbours that a merge needs (when the cap does not stop it), and the most that it takes. `levels`: only
/// neighbours of about one size. `grow`: the grow rule (`merge_run`).
fn merges(order: &[Seg], cap: usize, count_dead: bool, parts: (usize, usize), levels: bool, grow: bool) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut start = 0; // the run of open segments is `order[start..i]`
    for (i, s) in order.iter().enumerate() {
        if !s.held {
            if s.open(cap, count_dead) {
                continue; // open: a merge with its neighbours also drops its deleted documents
            }
            // A finished segment is written again, alone, only to drop its deleted documents.
            if s.dead {
                out.push(i..i + 1);
            }
        }
        // A finished segment, or one in a running merge, ends the run: only neighbours merge.
        merge_run(order, start..i, cap, parts, levels, grow, &mut out);
        start = i + 1;
    }
    merge_run(order, start..order.len(), cap, parts, levels, grow, &mut out);
    out
}

/// The merges that take old versions out of the traces index (D679). Every commit writes the summary of each trace that
/// it touched again, and the old one stays in its segment until that segment is merged: an open segment waits for 8
/// neighbours, however many of its documents are old versions. With many traces open at once a commit replaces most of
/// the summaries of the commits before it, so up to 7 segments waited with almost nothing alive in them (a load of 90,000
/// open traces: 266,976 old versions next to 94,321 summaries, 11% of the bytes of the store).
///
/// So: with more old versions waiting than there are live documents (and not just a few), each segment that is mostly old
/// versions is written again, with its neighbours that are too. A merge writes fewer documents than it drops, so this
/// writes each summary at most once more; and the index never waits with more old versions than live documents.
/// `found`: the merges that start anyway. A segment that retention takes soon stays, as in the rule (`Seg::dead`).
fn old_versions(order: &[Seg], cap: usize, found: &[Range<usize>]) -> Vec<Range<usize>> {
    let waits = |i: usize| !order[i].held && !found.iter().any(|r| r.contains(&i));
    let old: usize = (0..order.len()).filter(|i| waits(*i)).map(|i| order[i].max_doc - order[i].docs).sum();
    if old <= order.iter().map(|s| s.docs).sum::<usize>().max(MIN_LEVEL_DOCS) {
        return vec![];
    }
    let mostly = |i: usize| waits(i) && order[i].dead && order[i].docs * 2 < order[i].max_doc;
    let mut out = vec![];
    let mut i = 0;
    while i < order.len() {
        let (start, mut docs) = (i, 0);
        while i < order.len() && mostly(i) && (i == start || docs + order[i].docs <= cap) {
            docs += order[i].docs;
            i += 1;
        }
        match i - start {
            0 => i += 1,
            _ => out.push(start..i),
        }
    }
    out
}

/// The merges inside one run of neighbours (oldest first), all at most half the cap. Lucene's rule: take the size
/// level of the biggest segment from `start` on, and the last segment of that level; smaller segments between two
/// of the level go with them, because they are their neighbours. In that stretch each merge takes the next
/// `max` neighbours (the rule: `MERGE_FACTOR`), or fewer when the cap is reached. What is left at the end waits for the next segments.
///
/// 8 neighbours of a bulk load are just over half the cap, so the finished segments are half full. Waiting until
/// neighbours fill a part was tried: it leaves up to 15 small segments at the newest end, where most queries
/// look, and was slower at 10 M spans and no faster at 100 M (F29).
///
/// The grow rule (`grow`, D703). All segments under `MIN_LEVEL_DOCS` are one level, and a level spans 4.8 times, so a
/// segment of up to 47,000 documents is of the level of a commit of one span. Without the rule each 7 tiny commits wrote
/// that segment again: 20 spans/s wrote 7 times the bytes that are needed. So when a merge would give less than
/// `GROW` times the documents of its OLDEST segment, that segment stays, and the next 8 neighbours are looked at.
/// - Only the oldest, never the biggest: a small segment before a big one would wait for ever (20,000 commits in
///   bursts left 2,479 segments, `commits_in_bursts_do_not_pile_up_segments`).
/// - Not one with a deleted document (`Seg::take`): the merge takes it off the disk, as soon as without this rule. The
///   segment is clean then, and is passed over again. Without this, 582 of 669 deleted traces were still on the disk after
///   an hour of 2 spans/s; before the grow rule each was gone in 13 s.
// ponytail: a few small segments with an old time, between two finished ones (a late import of old spans), wait for
// neighbours that may never come. Give such a run its own rule if `Store::segments` shows them pile up.
fn merge_run(order: &[Seg], at: Range<usize>, cap: usize, (least, max): (usize, usize), same_level: bool, grow: bool, out: &mut Vec<Range<usize>>) {
    let run = &order[at.clone()];
    if let [one] = run {
        if one.dead {
            out.push(at); // no neighbour will take it: written again alone
        }
        return;
    }
    let levels: Vec<f64> = run.iter().map(|s| (s.docs.max(MIN_LEVEL_DOCS) as f64).ln() / (MERGE_FACTOR as f64).ln()).collect();
    let mut start = 0;
    while start < run.len() {
        let top = levels[start..].iter().copied().fold(f64::MIN, f64::max);
        let upto = (start..run.len()).rev().find(|&i| !same_level || levels[i] >= top - LEVEL_SPAN).expect("the biggest is in its own level");
        let mut i = start;
        while i <= upto {
            let rest = &run[i..=upto];
            let most = rest.len().min(max);
            let (mut n, mut sum) = (0, 0);
            while n < most && sum + rest[n].docs <= cap {
                sum += rest[n].docs;
                n += 1;
            }
            if grow && !rest[0].take && sum * GROW.1 < rest[0].docs * GROW.0 {
                i += 1; // the oldest one stays: the merge would write it again for too little
                continue;
            }
            // `n < most`: the cap stopped it (never before two segments: each is at most half the cap).
            if n == most && n < least {
                break; // too few neighbours yet
            }
            out.push(at.start + i..at.start + i + n);
            i += n;
        }
        start = upto + 1;
    }
}

impl MergePolicy for CappedMerges {
    fn compute_merge_candidates(&self, segments: &[SegmentMeta]) -> Vec<MergeCandidate> {
        self.candidates(segments, false)
    }
}

impl CappedMerges {
    fn candidates(&self, segments: &[SegmentMeta], join: bool) -> Vec<MergeCandidate> {
        // The timers of `testing::COMMIT_TIMES` (ANU-89): the span index has a cap in documents, the traces index a share.
        let base = if matches!(self.cap, Cap::Docs(_)) { 17 } else { 22 };
        let all = Instant::now();
        let (cap, count_dead) = self.cap(segments);
        let part = Instant::now();
        let committed = (self.committed)();
        add_time(base + 2, part);
        let listed: HashSet<SegmentId> = segments.iter().map(|s| s.id()).collect();
        let held: Vec<SegmentMeta> = committed.iter().filter(|s| !listed.contains(&s.id())).cloned().collect();
        let order = self.order(segments, &held);
        let mut found = match join {
            false => merges(&order, cap, count_dead, RULE, true, self.grow()),
            true => self.join_among(&order, cap, count_dead),
        };
        if !count_dead {
            found.extend(old_versions(&order, cap, &found));
        }
        let mut out: Vec<MergeCandidate> = found.into_iter().map(|r| MergeCandidate(order[r].iter().map(|s| s.ids[0]).collect())).collect();
        if self.hold.load(Relaxed) && held.len() + segments.len() < HOLD_SEGMENTS {
            out.clear();
        }
        // The room on the disk: a merge that has none does not start now. What runs, and what starts here, counts
        // for the next one, and the store counts it for its writes (`Shared::merging`).
        if let Some((bytes_of, room)) = &self.room {
            let mut in_merge = self.in_merge.lock().unwrap();
            let named: HashSet<SegmentId> = committed.iter().map(|s| s.id()).collect();
            let part = Instant::now();
            let with_list = !segments.is_empty() && held.len() + segments.len() == committed.len();
            // The bytes of every segment this call needs, in one read of the folder.
            let asked: Vec<&SegmentMeta> = segments.iter().chain(held.iter().filter(|_| with_list)).collect();
            let size = bytes_of(&asked);
            add_time(base + 3, part);
            let bytes = |id: &SegmentId| size.get(id).copied().unwrap_or(0);
            if with_list {
                // The call for the committed segments, with a list: the committed ones that the rule was not
                // given are those that the running merges hold.
                *in_merge = held.iter().map(|s| (s.id(), bytes(&s.id()))).collect();
            } else {
                // The other call (the segments of no commit yet), or an EMPTY list: Tantivy gives no list when the
                // index has no segment, when every segment is in a merge, and when one segment with no deleted
                // document is left (segment_updater.rs `consider_merge_options`), which is the state right after
                // a merge of all segments. A merge that the rule knows has ended when the commit no longer names
                // its segments (its new segment took their place: Tantivy writes that commit before it asks the
                // rule). The others still run. A merge that failed: Tantivy gives its segments again, with a
                // list, in the call above. (The last known number stayed here: a merge that had ended kept its
                // room until the next commit of the store, and the writes that it refused could not make that
                // commit. The review of 99dd8a2, M1.)
                in_merge.retain(|id, _| named.contains(id));
            }
            let mut running: u64 = in_merge.values().sum();
            let mut starts = |ids: &[SegmentId]| {
                let wanted: u64 = ids.iter().map(bytes).sum();
                let start = room(running, wanted);
                if start {
                    running += wanted;
                    // A merge of segments of no commit yet is not kept: the store keeps the room of their commit
                    // (store.rs `pending`), and the call for the committed segments finds them when a commit
                    // names them while the merge still runs.
                    if ids.iter().all(|id| named.contains(id)) {
                        in_merge.extend(ids.iter().map(|id| (*id, bytes(id))));
                        self.merge_of.lock().unwrap().extend(ids.iter().map(|id| (*id, ids[0])));
                    }
                }
                start
            };
            out = (out.into_iter())
                .flat_map(|c| match starts(&c.0) {
                    true => vec![c],
                    // A merge of many neighbours after a load has no room: as many of 8 as have room.
                    false if c.0.len() > MERGE_FACTOR => c.0.chunks_exact(MERGE_FACTOR).filter(|p| starts(p)).map(|p| MergeCandidate(p.to_vec())).collect(),
                    false => vec![],
                })
                .collect();
            room(in_merge.values().sum(), 0);
            self.merge_of.lock().unwrap().retain(|id, _| in_merge.contains_key(id));
        }
        // Tantivy asks twice: for the segments not yet committed, and for the committed ones. This is the second
        // (every segment given is a committed one): what no merge holds after it is free for `purge_plan`.
        if !segments.is_empty() && held.len() + segments.len() == committed.len() {
            let started: HashSet<SegmentId> = out.iter().flat_map(|c| c.0.iter().copied()).collect();
            *self.free.lock().unwrap() = Some(listed.difference(&started).copied().collect());
        }
        if !out.is_empty() && count_dead {
            crate::store::testing::MERGES_STARTED.fetch_add(out.len(), std::sync::atomic::Ordering::Relaxed);
        }
        add_count(base, 1);
        add_count(if base == 17 { 38 } else { 39 }, out.len() as u64);
        add_time(base + 1, all);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::schema::{Schema, INDEXED};

    fn metas(sizes: &[u32]) -> (Index, Vec<SegmentMeta>) {
        let mut b = Schema::builder();
        b.add_u64_field("x", INDEXED);
        let index = Index::create_in_ram(b.build());
        let m = sizes.iter().map(|&n| index.new_segment_meta(SegmentId::generate_random(), n)).collect();
        (index, m)
    }

    fn none_held() -> Committed {
        Arc::new(Vec::new)
    }

    /// No times known: every segment counts as the newest, in the order of its id.
    fn no_time() -> TimesOf {
        Arc::new(|_| None)
    }

    /// All documents of segment i have the time `times[i]`.
    fn times_of(metas: &[SegmentMeta], times: &[i64]) -> TimesOf {
        let map: HashMap<SegmentId, i64> = metas.iter().map(|m| m.id()).zip(times.iter().copied()).collect();
        Arc::new(move |m| map.get(&m.id()).map(|t| (*t, *t)))
    }

    /// No retention drop yet.
    fn never() -> Arc<AtomicI64> {
        Arc::new(AtomicI64::new(i64::MIN))
    }

    fn docs_of(metas: &[SegmentMeta], c: &MergeCandidate) -> Vec<u32> {
        c.0.iter().map(|id| metas.iter().find(|m| m.id() == *id).unwrap().num_docs()).collect()
    }

    /// The bytes of each segment by a read of the whole folder: what `segment_bytes` did before ANU-89 step 1 (one
    /// read per call), the reference of the tests below.
    fn folder_bytes(dir: &std::path::Path, metas: &[&SegmentMeta]) -> HashMap<SegmentId, u64> {
        let mut out: HashMap<SegmentId, u64> = metas.iter().map(|m| (m.id(), 0)).collect();
        let of: HashMap<String, SegmentId> = metas.iter().map(|m| (m.id().uuid_string(), m.id())).collect();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name();
            let head = name.as_encoded_bytes().get(..32).and_then(|h| std::str::from_utf8(h).ok());
            let Some(id) = head.and_then(|h| of.get(h)) else { continue };
            *out.entry(*id).or_default() += e.metadata().unwrap().len();
        }
        out
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("magpie-merge-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `segment_bytes` gives each segment the sum of the files that its meta names (ANU-89 step 1): its six body
    /// files and the delete file of its opstamp. It looks at them once, then knows them; a new delete opstamp is one
    /// look more. It reads no folder: a file that the meta does not name (an older `.del`, a name that only starts
    /// with the id) is not counted.
    #[test]
    fn segment_bytes_sums_the_files_that_each_meta_names_and_looks_once() {
        let (_i, m) = metas(&[1, 1, 1]);
        let d = scratch("bytes");
        let id = |k: usize| m[k].id().uuid_string();
        let files = [(format!("{}.idx", id(0)), 100), (format!("{}.store", id(0)), 50), (format!("{}.123.del", id(0)), 3), (format!("{}.100.del", id(0)), 5), (format!("{}.term", id(1)), 7), ("meta.json".to_string(), 9), (format!("{}x.pos", &id(1)[..31]), 11)];
        for (name, len) in &files {
            std::fs::write(d.join(name), vec![0u8; *len]).unwrap();
        }
        let m0 = m[0].clone().with_delete_meta(1, 123);
        let asked = [&m0, &m[1], &m[2]];
        let looks = || crate::store::testing::COMMIT_TIMES[34].load(Relaxed);
        let bytes = segment_bytes(d.clone(), 34);
        let before = looks();
        assert_eq!(bytes(&asked), HashMap::from([(m[0].id(), 153), (m[1].id(), 7), (m[2].id(), 0)]));
        // 6 body files of each segment and the one delete file. (The counter is of the whole process: other tests can
        // add to it, never take from it.)
        let first = looks() - before;
        assert!(first >= 19, "{first} files looked at");
        assert_eq!(bytes(&asked), HashMap::from([(m[0].id(), 153), (m[1].id(), 7), (m[2].id(), 0)]));
        // A new delete commit of segment 0: a new file, looked at once.
        std::fs::write(d.join(format!("{}.124.del", id(0))), [0u8; 4]).unwrap();
        let m0 = m[0].clone().with_delete_meta(1, 124);
        assert_eq!(bytes(&[&m0, &m[1]]), HashMap::from([(m[0].id(), 154), (m[1].id(), 7)]));
        assert!(bytes(&[]).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// On a real index with deletes and a merge, the kept sizes are the sizes that a read of the folder gives, and
    /// the rule starts the same merges with either: the same candidates and the same questions about the room
    /// (ANU-89 step 1).
    #[test]
    fn kept_sizes_are_the_sizes_in_the_folder_and_the_same_merges_start() {
        use tantivy::schema::{STORED, STRING, TEXT};
        use tantivy::{doc, IndexWriter, Term};
        let d = scratch("same");
        let mut b = Schema::builder();
        let key = b.add_text_field("key", STRING);
        let body = b.add_text_field("body", TEXT | STORED);
        let at = b.add_i64_field("at", tantivy::schema::FAST);
        let index = Index::create_in_dir(&d, b.build()).unwrap();
        let mut w: IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
        w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
        for c in 0..12i64 {
            for k in 0..(50 + 40 * c) {
                w.add_document(doc!(key => format!("k{c}-{k}"), body => format!("words of document {k} in commit {c} {}", "pad ".repeat((k % 7) as usize)), at => c * 1_000 + k)).unwrap();
            }
            w.commit().unwrap();
        }
        let kept = segment_bytes(d.clone(), 34);
        let folder: BytesOf = {
            let d = d.clone();
            Arc::new(move |ms: &[&SegmentMeta]| folder_bytes(&d, ms))
        };
        let same = |w: &mut IndexWriter, label: &str| {
            w.garbage_collect_files().wait().unwrap();
            let metas = index.searchable_segment_metas().unwrap();
            let asked: Vec<&SegmentMeta> = metas.iter().collect();
            assert_eq!(kept(&asked), folder(&asked), "{label}: the kept sizes and the folder");
            // The rule with each: a room of half the bytes, so that some merges start and some do not.
            let total: u64 = folder(&asked).values().sum();
            let rule = |bytes: BytesOf, asks: Arc<Mutex<Vec<(u64, u64)>>>| {
                let room: Room = Arc::new(move |running, wanted| {
                    asks.lock().unwrap().push((running, wanted));
                    running + wanted <= total / 2
                });
                CappedMerges::new(Cap::Docs(1_000_000), no_time(), committed_of(index.clone()), never()).with_room(bytes, room)
            };
            let (asks_a, asks_b) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
            let (a, b) = (rule(kept.clone(), asks_a.clone()), rule(folder.clone(), asks_b.clone()));
            let (ca, cb) = (a.compute_merge_candidates(&metas), b.compute_merge_candidates(&metas));
            let ids = |c: &[MergeCandidate]| c.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
            assert_eq!(ids(&ca), ids(&cb), "{label}: the same merges start");
            assert_eq!(*asks_a.lock().unwrap(), *asks_b.lock().unwrap(), "{label}: the same questions about the room");
            assert!(!asks_a.lock().unwrap().is_empty(), "{label}: the room was asked");
            metas
        };
        let metas = same(&mut w, "12 segments");
        assert!(metas.len() >= 12, "{} segments", metas.len());
        // Deletes in some segments: a delete file each, then a later delete commit: a new opstamp, a new file.
        for c in [1i64, 4, 7] {
            for k in 0..10 {
                w.delete_term(Term::from_field_text(key, &format!("k{c}-{k}")));
            }
        }
        w.commit().unwrap();
        same(&mut w, "with deletes");
        for k in 10..20 {
            w.delete_term(Term::from_field_text(key, &format!("k4-{k}")));
        }
        w.commit().unwrap();
        let metas = same(&mut w, "a second delete commit");
        assert!(metas.iter().any(|m| m.delete_opstamp().is_some()), "the test needs segments with deletes");
        // A merge of four segments, one with deletes: a new segment, four gone.
        let four: Vec<SegmentId> = metas.iter().take(4).map(|m| m.id()).collect();
        w.merge(&four).wait().unwrap();
        let metas = same(&mut w, "after a merge");
        assert!(four.iter().all(|id| metas.iter().all(|m| m.id() != *id)), "the merged segments are gone");
        drop(w);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_merge_goes_over_the_cap() {
        let (_i, m) = metas(&[30_000; 16]);
        let got = CappedMerges::new(Cap::Docs(100_000), no_time(), none_held(), never()).compute_merge_candidates(&m);
        assert!(!got.is_empty());
        for c in &got {
            let d = docs_of(&m, c);
            assert!(d.len() >= 2 && d.iter().sum::<u32>() <= 100_000, "{d:?}");
        }
    }

    /// The room on the disk (`with_room`, D-FULL-h): with room for every merge, the rule gives the merges it gives
    /// without the look. A merge with no room does not start, and the others do. The look is told the bytes that
    /// the running merges hold (here: one byte for each document): those of the committed segments that the rule
    /// was not given, and those of the merges it started before in the same answer. In the call for the segments
    /// of no commit yet, the committed segments are not "running merges": what the rule knows stays.
    #[test]
    fn a_merge_with_no_room_does_not_start() {
        let docs: BytesOf = Arc::new(|ms: &[&SegmentMeta]| ms.iter().map(|m| (m.id(), u64::from(m.max_doc()))).collect());
        let (_i, m) = metas(&[30_000; 16]);
        let all: Committed = {
            let m = m.clone();
            Arc::new(move || m.clone())
        };
        let plain = CappedMerges::new(Cap::Docs(100_000), no_time(), all.clone(), never());
        let ids = |v: &[MergeCandidate]| v.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
        let want = plain.compute_merge_candidates(&m);
        assert!(want.len() >= 2, "{}", want.len());
        // Room for everything: the same merges, and each look says what runs then.
        let asked: Arc<Mutex<Vec<(u64, u64)>>> = Arc::default();
        let seen = asked.clone();
        let always = CappedMerges::new(Cap::Docs(100_000), no_time(), all.clone(), never()).with_room(
            docs.clone(),
            Arc::new(move |running, wanted| {
                seen.lock().unwrap().push((running, wanted));
                true
            }),
        );
        assert_eq!(ids(&always.compute_merge_candidates(&m)), ids(&want));
        let sizes: Vec<u64> = want.iter().map(|c| docs_of(&m, c).iter().map(|d| u64::from(*d)).sum()).collect();
        let (mut expect, mut running) = (Vec::new(), 0);
        for d in &sizes {
            expect.push((running, *d));
            running += d;
        }
        expect.push((running, 0)); // the last call: what runs after this answer
        assert_eq!(*asked.lock().unwrap(), expect);
        // The call for the segments of no commit yet (none here): what runs is what the rule knows (its merges are
        // still in the commit), not "every committed segment".
        asked.lock().unwrap().clear();
        assert!(always.compute_merge_candidates(&[]).is_empty());
        assert_eq!(*asked.lock().unwrap(), vec![(running, 0)]);
        // No room: no merge. Room for the first only: the first only.
        let never_room = CappedMerges::new(Cap::Docs(100_000), no_time(), all.clone(), never()).with_room(docs.clone(), Arc::new(|_, _| false));
        assert!(never_room.compute_merge_candidates(&m).is_empty());
        let first_only = CappedMerges::new(Cap::Docs(100_000), no_time(), all, never()).with_room(docs.clone(), Arc::new(|running, wanted| running == 0 || wanted == 0));
        assert_eq!(ids(&first_only.compute_merge_candidates(&m)), ids(&want[..1]));
        // A committed segment that the rule is not given is in a merge that runs: its bytes are told.
        let (_i, four) = metas(&[30_000; 4]);
        let held: Committed = {
            let four = four.clone();
            Arc::new(move || four.clone())
        };
        let told: Arc<Mutex<Vec<(u64, u64)>>> = Arc::default();
        let seen = told.clone();
        let rule = CappedMerges::new(Cap::Docs(100_000), no_time(), held, never()).with_room(
            docs,
            Arc::new(move |running, wanted| {
                seen.lock().unwrap().push((running, wanted));
                true
            }),
        );
        rule.compute_merge_candidates(&four[..2]); // the other two are held by a merge
        assert_eq!(told.lock().unwrap().first().map(|t| t.0), Some(60_000));
        // After a load, with no room for one merge of all: as many of 8 as have room.
        let (_i, many) = metas(&[1_000; 30]);
        let all: Committed = {
            let many = many.clone();
            Arc::new(move || many.clone())
        };
        let sizes: BytesOf = Arc::new(|ms: &[&SegmentMeta]| ms.iter().map(|m| (m.id(), u64::from(m.max_doc()))).collect());
        for (free, want) in [(30_000, vec![30]), (29_999, vec![8; 3]), (16_000, vec![8; 2]), (7_999, vec![])] {
            let rule = CappedMerges::new(Cap::Docs(100_000), no_time(), all.clone(), never()).with_room(sizes.clone(), Arc::new(move |running, wanted| running + wanted <= free));
            assert_eq!(rule.join().iter().map(|ids| ids.len()).collect::<Vec<_>>(), want, "room for {free}");
        }
        // `with_cap` keeps the look.
        assert!(never_room.with_cap(Cap::Docs(100_000)).compute_merge_candidates(&m).is_empty());
    }

    /// `running` counts the merges of committed segments that run, with their bytes, as the rule knows them, and the
    /// rule counts the merges it starts (ANU-89 step 4, `testing::COMMIT_TIMES`).
    #[test]
    fn running_counts_the_merges_that_hold_committed_segments() {
        let docs: BytesOf = Arc::new(|ms: &[&SegmentMeta]| ms.iter().map(|m| (m.id(), u64::from(m.max_doc()))).collect());
        let (index, sixteen) = metas(&[30; 16]);
        let named: Arc<Mutex<Vec<SegmentMeta>>> = Arc::new(Mutex::new(sixteen.clone()));
        let committed: Committed = {
            let named = named.clone();
            Arc::new(move || named.lock().unwrap().clone())
        };
        // A cap of 480 documents: a merge of 8 segments of 30 is 240, so two merges of eight start.
        let rule = CappedMerges::new(Cap::Docs(480), no_time(), committed, never()).with_room(docs, Arc::new(|_, _| true));
        assert_eq!(rule.running(), (0, 0));
        let started_before = crate::store::testing::COMMIT_TIMES[38].load(Relaxed);
        let started = rule.compute_merge_candidates(&sixteen);
        assert_eq!(started.len(), 2, "two merges of eight");
        // The counter is of the whole process: other tests add to it, never take from it.
        assert!(crate::store::testing::COMMIT_TIMES[38].load(Relaxed) - started_before >= 2);
        assert_eq!(rule.running(), (2, 480), "two merges run, 16 segments of 30");
        // A call with an empty list (every segment is in a merge): both still run.
        rule.compute_merge_candidates(&[]);
        assert_eq!(rule.running(), (2, 480));
        // The first merge ends: the commit names its new segment instead of its eight.
        let first: HashSet<SegmentId> = started[0].0.iter().copied().collect();
        let merged = index.new_segment_meta(SegmentId::generate_random(), 240);
        let mut now: Vec<SegmentMeta> = sixteen.iter().filter(|m| !first.contains(&m.id())).cloned().collect();
        now.push(merged.clone());
        *named.lock().unwrap() = now;
        rule.compute_merge_candidates(&[merged.clone()]);
        assert_eq!(rule.running(), (1, 240), "one merge runs");
        // The second ends too.
        let second = index.new_segment_meta(SegmentId::generate_random(), 240);
        *named.lock().unwrap() = vec![merged.clone(), second.clone()];
        rule.compute_merge_candidates(&[merged, second]);
        assert_eq!(rule.running(), (0, 0));
    }

    /// A merge that has ended gives its room back (the review of 99dd8a2, M1). The rule is told the committed
    /// segments by a list that the test changes, as a commit and the end of a merge do, and it is asked as Tantivy
    /// asks (segment_updater.rs `consider_merge_options`): with the segments that no merge holds, and with an EMPTY
    /// list when that is one segment with no deleted document, or none. The last word of each look (`(bytes, 0)`)
    /// is what the store counts.
    #[test]
    fn a_merge_that_has_ended_gives_its_room_back() {
        let docs: BytesOf = Arc::new(|ms: &[&SegmentMeta]| ms.iter().map(|m| (m.id(), u64::from(m.max_doc()))).collect());
        let (index, eight) = metas(&[30; 8]);
        let named: Arc<Mutex<Vec<SegmentMeta>>> = Arc::new(Mutex::new(eight.clone()));
        let committed: Committed = {
            let named = named.clone();
            Arc::new(move || named.lock().unwrap().clone())
        };
        let told: Arc<Mutex<Vec<(u64, u64)>>> = Arc::default();
        let room = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (seen, has_room) = (told.clone(), room.clone());
        // The times that the test gives to segments (the others count as the newest, in the order of their ids).
        let times: Arc<Mutex<HashMap<SegmentId, i64>>> = Arc::default();
        let times_of: TimesOf = {
            let times = times.clone();
            Arc::new(move |m| times.lock().unwrap().get(&m.id()).map(|t| (*t, *t)))
        };
        let rule = CappedMerges::new(Cap::Docs(100_000), times_of, committed, never()).with_room(
            docs,
            Arc::new(move |running, wanted| {
                seen.lock().unwrap().push((running, wanted));
                has_room.load(Relaxed)
            }),
        );
        let counted = |rule: &CappedMerges, given: &[SegmentMeta]| {
            let started = rule.compute_merge_candidates(given);
            (started.len(), told.lock().unwrap().last().copied().unwrap())
        };
        let one = |docs: u32| index.new_segment_meta(SegmentId::generate_random(), docs);
        // Eight committed segments: one merge of all of them starts, and its 240 bytes are counted.
        assert_eq!(counted(&rule, &eight), (1, (240, 0)));
        // While it runs. Both calls of a look have an empty list (no segment is free, none is new): it is counted.
        assert_eq!((counted(&rule, &[]), counted(&rule, &[])), ((0, (240, 0)), (0, (240, 0))));
        // A commit while it runs: one new segment with no deleted document. Tantivy gives the rule no list for it.
        let ninth = one(30);
        named.lock().unwrap().push(ninth.clone());
        assert_eq!(counted(&rule, &[]), (0, (240, 0)), "the merge still runs");
        // The merge ends: the commit names its new segment and the ninth. Both are given: nothing is counted.
        let merged = one(240);
        *named.lock().unwrap() = vec![merged.clone(), ninth.clone()];
        assert_eq!(counted(&rule, &[merged, ninth]), (0, (0, 0)));

        // The case of the review: the merge of ALL segments ends, so ONE segment with no deleted document is left,
        // and Tantivy gives an empty list.
        let (_i, eight) = metas(&[30; 8]);
        *named.lock().unwrap() = eight.clone();
        assert_eq!(counted(&rule, &eight), (1, (240, 0)));
        *named.lock().unwrap() = vec![one(240)];
        assert_eq!(counted(&rule, &[]), (0, (0, 0)), "a merge that has ended is still counted");
        // The same when a drop took every segment while the merge ran: the index is empty.
        let (_i, eight) = metas(&[30; 8]);
        *named.lock().unwrap() = eight.clone();
        assert_eq!(counted(&rule, &eight), (1, (240, 0)));
        named.lock().unwrap().clear();
        assert_eq!(counted(&rule, &[]), (0, (0, 0)), "an empty index has no merge");
        // A merge that failed: Tantivy gives its segments again. (No room now, so the rule does not start it again.)
        let (_i, eight) = metas(&[30; 8]);
        *named.lock().unwrap() = eight.clone();
        assert_eq!(counted(&rule, &eight), (1, (240, 0)));
        room.store(false, Relaxed);
        assert_eq!(counted(&rule, &eight), (0, (0, 0)), "a merge that failed is still counted");
        room.store(true, Relaxed);
        // A merge of segments of no commit yet is not counted (the store keeps the room of their commit), and it
        // changes nothing in what is counted: here the merge of the eight committed ones.
        assert_eq!(counted(&rule, &eight), (1, (240, 0)));
        let (_i, young) = metas(&[30; 8]);
        times.lock().unwrap().extend(young.iter().enumerate().map(|(i, m)| (m.id(), i as i64))); // older than the others
        assert_eq!(counted(&rule, &young), (1, (240, 0)));
        // `with_cap` keeps what runs: a rule with a new cap counts the same merges, and sees them end.
        assert_eq!(counted(&rule.with_cap(Cap::Docs(100_000)), &[]), (0, (240, 0)));
        *named.lock().unwrap() = vec![one(240)];
        assert_eq!(counted(&rule.with_cap(Cap::Docs(100_000)), &[]), (0, (0, 0)));
        assert_eq!(counted(&rule, &[]), (0, (0, 0)));
    }

    #[test]
    fn a_share_keeps_big_segments_out() {
        // 8 small segments next to one that holds most documents: the cap is 1/8 of all, the big one stays.
        // (The big one is the oldest. In the middle it would also cut the small ones into two runs that wait.)
        let (_i, m) = metas(&[750_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000]);
        let got = CappedMerges::new(Cap::Share(8), times_of(&m, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), none_held(), never()).compute_merge_candidates(&m);
        let cap = (750_000 + 8 * 15_000) / 8;
        assert!(!got.is_empty());
        for c in &got {
            let d = docs_of(&m, c);
            assert!(!d.contains(&750_000) && d.iter().sum::<u32>() as usize <= cap, "{d:?}");
        }
    }

    #[test]
    fn parts_are_neighbours_in_time_and_the_newest_end_waits() {
        // 10 segments of 30,000 documents, given in an order that is not the order of their times.
        let (_i, m) = metas(&[30_000; 10]);
        let times = [50, 10, 90, 30, 70, 20, 100, 40, 80, 60];
        let got = CappedMerges::new(Cap::Docs(100_000), times_of(&m, &times), none_held(), never()).compute_merge_candidates(&m);
        let time = |id: &SegmentId| times[m.iter().position(|x| x.id() == *id).unwrap()];
        let mut parts: Vec<Vec<i64>> = got.iter().map(|c| { let mut t: Vec<i64> = c.0.iter().map(time).collect(); t.sort(); t }).collect();
        parts.sort();
        // Three full parts of three neighbours each. The newest one (time 100) is alone after them: it waits.
        assert_eq!(parts, [vec![10, 20, 30], vec![40, 50, 60], vec![70, 80, 90]]);
        // 8 neighbours that fit under the cap step up one level; 7 wait for the eighth.
        let (_i, m) = metas(&[10_000; 8]);
        let cap = Cap::Docs(100_000);
        let got = CappedMerges::new(cap, times_of(&m, &[8, 7, 6, 5, 4, 3, 2, 1]), none_held(), never()).compute_merge_candidates(&m);
        assert_eq!(got.iter().map(|c| c.0.len()).collect::<Vec<_>>(), vec![8]);
        assert!(CappedMerges::new(cap, times_of(&m[..7], &[7, 6, 5, 4, 3, 2, 1]), none_held(), never()).compute_merge_candidates(&m[..7]).is_empty());
    }

    #[test]
    fn neighbours_of_two_sizes_merge_together_and_a_big_one_does_not_pull_small_ones() {
        let time = |m: &[SegmentMeta], id: &SegmentId| m.iter().position(|x| x.id() == *id).unwrap() as i64;
        // A bulk load: each commit makes one segment of 180,000 and one of 90,000 documents. Tantivy's rule puts the
        // two sizes in two levels and merges each with its own kind; neighbours in time must go together.
        let sizes: Vec<u32> = (0..16).map(|i| if i % 2 == 0 { 180_000 } else { 90_000 }).collect();
        let (_i, m) = metas(&sizes);
        let times: Vec<i64> = (0..16).collect();
        let got = CappedMerges::new(Cap::Docs(3_000_000), times_of(&m, &times), none_held(), never()).compute_merge_candidates(&m);
        let mut parts: Vec<Vec<i64>> = got.iter().map(|c| { let mut t: Vec<i64> = c.0.iter().map(|id| time(&m, id)).collect(); t.sort(); t }).collect();
        parts.sort();
        assert_eq!(parts, [(0..8).collect::<Vec<i64>>(), (8..16).collect()]);

        // A segment 100 times bigger than its 7 newer neighbours is not written again with them: they wait for
        // an eighth. With the eighth, the 8 small ones merge, without the big one.
        let (_i, m) = metas(&[1_000_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000]);
        let times: Vec<i64> = (0..9).collect();
        assert!(CappedMerges::new(Cap::Docs(3_000_000), times_of(&m[..8], &times), none_held(), never()).compute_merge_candidates(&m[..8]).is_empty());
        let got = CappedMerges::new(Cap::Docs(3_000_000), times_of(&m, &times), none_held(), never()).compute_merge_candidates(&m);
        assert_eq!(got.iter().map(|c| docs_of(&m, c)).collect::<Vec<_>>(), [vec![10_000; 8]]);
    }

    #[test]
    fn a_segment_in_a_running_merge_is_a_wall() {
        // 9 small segments in time order; the one in the middle (time 4) is in a running merge, so Tantivy does not
        // list it. The 4 before it and the 4 after it are not neighbours: no merge of 8 across it.
        let (_i, all) = metas(&[10_000; 9]);
        let times: Vec<i64> = (0..9).collect();
        let listed: Vec<SegmentMeta> = all.iter().enumerate().filter(|(i, _)| *i != 4).map(|(_, m)| m.clone()).collect();
        let every = all.clone();
        let committed: Committed = Arc::new(move || every.clone());
        let cap = Cap::Docs(1_000_000);
        assert!(CappedMerges::new(cap, times_of(&all, &times), committed, never()).compute_merge_candidates(&listed).is_empty());
        // Without the wall the same 8 look like one run and merge.
        assert_eq!(CappedMerges::new(cap, times_of(&all, &times), none_held(), never()).compute_merge_candidates(&listed).len(), 1);
    }

    /// D679: the traces index never waits with more old versions than live documents. Seven segments of 90,000 summaries
    /// are too few for the rule; the last one has the live versions of all.
    #[test]
    fn segments_that_are_mostly_old_versions_do_not_wait() {
        let share = Cap::Share(1);
        let with = |sizes: &[(u32, u32)]| -> (Index, Vec<SegmentMeta>) {
            let (i, m) = metas(&sizes.iter().map(|s| s.0).collect::<Vec<_>>());
            (i, m.into_iter().zip(sizes).map(|(m, s)| if s.1 > 0 { m.with_delete_meta(s.1, 1) } else { m }).collect())
        };
        // The merges of the rule, each as the places of its segments in time.
        let places = |m: &[SegmentMeta], cap: Cap, committed: &[SegmentMeta], join: bool| -> Vec<Vec<usize>> {
            let times: Vec<i64> = (0..committed.len() as i64).collect();
            let all = committed.to_vec();
            let rule = CappedMerges::new(cap, times_of(committed, &times), Arc::new(move || all.clone()), never());
            rule.candidates(m, join).iter().map(|c| c.0.iter().map(|id| committed.iter().position(|x| x.id() == *id).unwrap()).collect()).collect()
        };
        let (_i, m) = with(&[(90_000, 85_000), (90_000, 80_000), (90_000, 80_000), (90_000, 70_000), (90_000, 60_000), (90_000, 30_000), (90_000, 0)]);
        assert_eq!(places(&m, share, &m, false), [vec![0, 1, 2, 3, 4]], "the neighbours that are mostly old versions go into one merge");
        // After it, the rest waits: 30,000 old versions for 225,000 summaries.
        let (_i, after) = with(&[(75_000, 0), (90_000, 30_000), (90_000, 0)]);
        assert!(places(&after, share, &after, false).is_empty());
        // Fewer old versions than live documents wait, also in a segment that has almost nothing alive.
        let (_i, few) = with(&[(90_000, 85_000), (90_000, 0), (90_000, 0)]);
        assert!(places(&few, share, &few, false).is_empty(), "a merge for fewer old versions than there are live documents");
        // So do a few thousand, whatever is alive.
        let (_i, small) = with(&[(5_000, 4_900), (5_000, 4_900), (100, 0)]);
        assert!(places(&small, share, &small, false).is_empty());
        // One in a running merge is a wall, and its old versions go with that merge: the others are counted alone.
        let free: Vec<SegmentMeta> = m.iter().enumerate().filter(|(i, _)| *i != 2).map(|(_, m)| m.clone()).collect();
        assert_eq!(places(&free, share, &m, false), [vec![0, 1], vec![3, 4]]);
        // The cap holds, and what the rule merges anyway is not taken twice (two finished segments, each alone).
        let mut got = places(&m, Cap::Share(8), &m, false);
        got.sort();
        assert_eq!(got, [vec![0, 1, 2, 3], vec![4], vec![5]]);
        // Neighbours of two sizes, which the rule for neighbours of one size leaves alone: 50,000 and 6 times 10,000 live
        // documents, and a cap of 102,500. No merge makes a segment over the cap.
        let (_i, two) = with(&[vec![(500_000, 450_000)], vec![(100_000, 90_000); 6], vec![(710_000, 0)]].concat());
        let mut got = places(&two, Cap::Share(8), &two, false);
        got.sort();
        assert_eq!(got, [vec![0, 1, 2, 3, 4, 5], vec![6]]);
        // The same after a load (`join`), and the span index waits as before: its rule counts old documents another way.
        assert!(places(&m, share, &m, true).iter().flatten().count() >= 5);
        assert!(places(&m, Cap::Docs(1_000_000), &m, false).is_empty());
    }

    #[test]
    fn open_segments_with_deletes_wait_for_their_neighbours() {
        // Live writes replace spans all the time, so small new segments are often a third dead. They are not
        // written again one by one (that made a live load 14% slower, F29): the merge with their neighbours
        // drops the dead documents.
        let (_i, m) = metas(&[10_000; 3]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(4_000, 1)).collect();
        let cap = Cap::Docs(1_000_000);
        assert!(CappedMerges::new(cap, times_of(&m, &[1, 2, 3]), none_held(), never()).compute_merge_candidates(&m).is_empty());
        // Alone between finished segments, no neighbour will come: then it is written again.
        assert_eq!(CappedMerges::new(cap, times_of(&m[..1], &[1]), none_held(), never()).compute_merge_candidates(&m[..1]).len(), 1);
    }

    #[test]
    fn a_segment_with_many_deletes_is_merged_alone() {
        let (_i, m) = metas(&[100_000]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let got = CappedMerges::new(Cap::Docs(100_000), no_time(), none_held(), never()).compute_merge_candidates(&m);
        assert_eq!(got.len(), 1);
        // Without deletes nothing happens: one segment alone is never written again.
        let (_i, m) = metas(&[100_000]);
        assert!(CappedMerges::new(Cap::Docs(100_000), no_time(), none_held(), never()).compute_merge_candidates(&m).is_empty());
    }

    #[test]
    fn a_small_delete_does_not_open_finished_segments() {
        // Four finished segments of 60,000 documents, cap 100,000: none merges.
        let cap = Cap::Docs(100_000);
        let (_i, full) = metas(&[60_000; 4]);
        let rule = |m: &[SegmentMeta]| CappedMerges::new(cap, times_of(m, &[1, 2, 3, 4]), none_held(), never()).compute_merge_candidates(m);
        assert!(rule(&full).is_empty());
        // A delete takes 20% out of each (one user's traces): 48,000 live documents, under half the cap. They stay
        // finished: before ANU-65 they were open again and merged in pairs, and most of the store was written again.
        let some: Vec<SegmentMeta> = full.iter().cloned().map(|s| s.with_delete_meta(12_000, 1)).collect();
        assert_eq!(some[0].num_docs(), 48_000);
        assert!(rule(&some).is_empty(), "{:?}", rule(&some));
        // With more than a third dead they are open, as before: the merge with a neighbour drops the dead documents.
        let many: Vec<SegmentMeta> = full.iter().cloned().map(|s| s.with_delete_meta(24_000, 1)).collect();
        let got = rule(&many);
        assert_eq!(got.iter().map(|c| docs_of(&many, c)).collect::<Vec<_>>(), [vec![36_000; 2]], "two neighbours of 36,000 live documents fit the cap; the last two wait for a third");
        // A segment under half the cap with its deleted documents counted was never finished: open as before.
        let (_i, small) = metas(&[40_000; 4]);
        let small: Vec<SegmentMeta> = small.into_iter().map(|s| s.with_delete_meta(4_000, 1)).collect();
        assert!(!rule(&small).is_empty());
    }

    #[test]
    fn with_a_share_cap_only_live_documents_count() {
        // The traces index: the cap is 1/8 of the live documents, and never under 50,000. Four segments of 30,000
        // documents are finished (over half of 50,000). 20% of each is deleted: 24,000 live, under half the cap.
        // They are open again, as before ANU-65, and two of them merge. (With a cap in documents they stay
        // finished: `a_small_delete_does_not_open_finished_segments`.)
        let (_i, full) = metas(&[30_000; 4]);
        let rule = |cap: Cap, m: &[SegmentMeta]| CappedMerges::new(cap, times_of(m, &[1, 2, 3, 4]), none_held(), never()).compute_merge_candidates(m);
        assert!(rule(Cap::Share(8), &full).is_empty());
        let some: Vec<SegmentMeta> = full.iter().cloned().map(|s| s.with_delete_meta(6_000, 1)).collect();
        assert_eq!(rule(Cap::Share(8), &some).iter().map(|c| docs_of(&some, c)).collect::<Vec<_>>(), [vec![24_000; 2]]);
        assert!(rule(Cap::Docs(50_000), &some).is_empty());
    }

    /// A rule over these segments, with segment i at time i. It was asked once, as after a commit, with the
    /// segments that no merge holds (`held`: the places of the others). Returns it with what it merged then.
    fn asked(cap: Cap, all: &[SegmentMeta], held: &[usize]) -> (CappedMerges, Vec<MergeCandidate>) {
        let times: Vec<i64> = (0..all.len() as i64).collect();
        let every = all.to_vec();
        let rule = CappedMerges::new(cap, times_of(all, &times), Arc::new(move || every.clone()), never());
        let listed: Vec<SegmentMeta> = all.iter().enumerate().filter(|(i, _)| !held.contains(i)).map(|(_, m)| m.clone()).collect();
        let started = rule.compute_merge_candidates(&listed);
        (rule, started)
    }

    /// The plan as places in `all`, in time order.
    fn plan_of(rule: &CappedMerges, all: &[SegmentMeta]) -> Vec<Vec<usize>> {
        let mut plan: Vec<Vec<usize>> = rule.purge_plan().iter().map(|g| g.iter().map(|s| all.iter().position(|m| m.id() == s.id()).unwrap()).collect()).collect();
        plan.sort();
        plan
    }

    #[test]
    fn a_purge_joins_what_the_rule_would_join_after_it() {
        // The span segments of a bulk load of 10 M spans (`results/segments-10m-1k-f29d.json`): nine finished ones,
        // just over half the cap, and three small ones at the newest end. One user had 5% of each.
        let sizes = [1_083_083, 1_076_032, 1_079_761, 1_072_929, 1_079_284, 1_083_962, 1_078_367, 1_079_111, 1_079_445, 180_673, 89_515, 17_838];
        let cap = 2_100_000;
        let (index, clean) = metas(&sizes);
        let all: Vec<SegmentMeta> = clean.into_iter().map(|s| { let dead = s.max_doc() / 20; s.with_delete_meta(dead, 1) }).collect();
        let (rule, started) = asked(Cap::Docs(cap), &all, &[]);
        assert!(started.is_empty(), "the delete alone makes no merge");
        // Each alone, the nine come out under half the cap, and the rule joins them in pairs after the purge: every
        // document of a pair is written twice.
        let alone: Vec<SegmentMeta> = all.iter().map(|s| index.new_segment_meta(SegmentId::generate_random(), s.num_docs())).collect();
        let (_, after) = asked(Cap::Docs(cap), &alone, &[]);
        assert_eq!(after.iter().map(|c| c.0.len()).collect::<Vec<_>>(), [2, 2, 2, 2]);
        // The plan joins those pairs in the purge. The ninth has no neighbour of its size, the small ones wait.
        let plan = plan_of(&rule, &all);
        assert_eq!(plan, [vec![0, 1], vec![2, 3], vec![4, 5], vec![6, 7], vec![8], vec![9], vec![10], vec![11]]);
        let live = |g: &Vec<usize>| g.iter().map(|&i| all[i].num_docs() as usize).sum::<usize>();
        assert!(plan.iter().all(|g| live(g) <= cap), "no merge of the purge goes over the cap");
        // After it the rule has nothing to do.
        let done: Vec<SegmentMeta> = plan.iter().map(|g| index.new_segment_meta(SegmentId::generate_random(), live(g) as u32)).collect();
        assert_eq!(done.iter().map(|s| s.num_docs()).sum::<u32>(), all.iter().map(|s| s.num_docs()).sum::<u32>());
        let (_, after) = asked(Cap::Docs(cap), &done, &[]);
        assert!(after.is_empty(), "{after:?}");
    }

    #[test]
    fn a_purge_keeps_the_walls_and_takes_a_clean_neighbour() {
        let cap = Cap::Docs(200_000);
        // Seven finished segments, 10% dead each: 94,500 live, under half the cap when written again. Two of them
        // fit the cap, and the rule joins two when a third waits behind them. With no merge running the pairs are
        // 0 with 1, 2 with 3, 4 with 5.
        let (_i, m) = metas(&[105_000; 7]);
        let all: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(10_500, 1)).collect();
        let (rule, _) = asked(cap, &all, &[]);
        assert_eq!(plan_of(&rule, &all), [vec![0, 1], vec![2, 3], vec![4, 5], vec![6]]);
        // Segment 3 is in a running merge: a wall. No group has it, and none joins 2 with 4: that merge would
        // cover the time of 3. It is a merge of its own (the purge races with the running merge).
        let (rule, _) = asked(cap, &all, &[3]);
        assert_eq!(plan_of(&rule, &all), [vec![0, 1], vec![2], vec![3], vec![4, 5], vec![6]]);

        // A neighbour with no deleted document goes into a group when the rule would join it after the purge:
        // segment 0 (94,500 live after it) and the clean segment 1 make a pair, because a third one waits behind
        // them. Segment 2 is clean and in no group: it is not written.
        let (_i, m) = metas(&[105_000, 60_000, 60_000]);
        let all: Vec<SegmentMeta> = m.into_iter().enumerate().map(|(i, s)| if i == 0 { s.with_delete_meta(10_500, 1) } else { s }).collect();
        let (rule, started) = asked(cap, &all, &[]);
        assert!(started.is_empty());
        assert_eq!(plan_of(&rule, &all), [vec![0, 1]]);
        // Two that the rule would not join after it: the one with deleted documents is written alone.
        let (rule, _) = asked(cap, &all[..2], &[]);
        assert_eq!(plan_of(&rule, &all[..2]), [vec![0]]);

        // A merge with no deleted document in it is not the purge's: 8 small clean neighbours that the rule is
        // about to merge (here it was asked, and the answer is what it holds), next to a finished segment with a
        // few deleted documents. Only that one is in the plan.
        let (_i, m) = metas(&[150_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000]);
        let all: Vec<SegmentMeta> = m.into_iter().enumerate().map(|(i, s)| if i == 0 { s.with_delete_meta(1_000, 1) } else { s }).collect();
        let (rule, started) = asked(cap, &all, &[]);
        assert_eq!(started.len(), 1);
        assert_eq!(plan_of(&rule, &all), [vec![0]]);
        // The same when the rule was not asked about them (nothing is known to be free): no group, only the
        // segment with deleted documents.
        let every = all.clone();
        let rule = CappedMerges::new(cap, times_of(&all, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), Arc::new(move || every.clone()), never());
        assert_eq!(plan_of(&rule, &all), [vec![0]]);
    }

    #[test]
    fn a_purge_plans_the_second_step_too() {
        // Seven small segments wait for an eighth. Then a finished one (510,000 documents, 150,000 of them deleted:
        // not a third) and two clean ones of 430,000 that wait for a third. The rule has nothing to do.
        let cap = 1_000_000;
        let mut sizes = vec![10_000; 7];
        sizes.extend([510_000, 430_000, 430_000]);
        let (index, m) = metas(&sizes);
        let all: Vec<SegmentMeta> = m.into_iter().enumerate().map(|(i, s)| if i == 7 { s.with_delete_meta(150_000, 1) } else { s }).collect();
        let (rule, started) = asked(Cap::Docs(cap), &all, &[]);
        assert!(started.is_empty());
        // Written again alone, the finished one has 360,000 documents: it is open, and the last of 8 neighbours.
        // Step 1: the rule joins the 8 (430,000 documents). Step 2: that new segment is the third of its size, so
        // the rule joins it with the next one (860,000). A plan of step 1 alone writes 430,000 documents that the
        // rule writes again right after it.
        let alone: Vec<SegmentMeta> = all.iter().map(|s| index.new_segment_meta(SegmentId::generate_random(), s.num_docs())).collect();
        let (_, step1) = asked(Cap::Docs(cap), &alone, &[]);
        assert_eq!(step1.iter().map(|c| docs_of(&alone, c).iter().sum::<u32>()).collect::<Vec<_>>(), [430_000]);
        let after1: Vec<SegmentMeta> = [430_000, 430_000, 430_000].iter().map(|&n| index.new_segment_meta(SegmentId::generate_random(), n)).collect();
        let (_, step2) = asked(Cap::Docs(cap), &after1, &[]);
        assert_eq!(step2.iter().map(|c| docs_of(&after1, c)).collect::<Vec<_>>(), [vec![430_000; 2]]);
        // The plan: one merge of the first nine. The last segment is not written.
        assert_eq!(plan_of(&rule, &all), [(0..9).collect::<Vec<usize>>()]);
        let done: Vec<SegmentMeta> = [860_000, 430_000].iter().map(|&n| index.new_segment_meta(SegmentId::generate_random(), n)).collect();
        assert!(asked(Cap::Docs(cap), &done, &[]).1.is_empty(), "after the purge the rule has nothing to join");
    }

    /// Many made-up lists of segments: sizes over three levels, some with deleted documents, some in a running
    /// merge. What must hold for every plan is in the asserts.
    #[test]
    fn a_purge_plan_holds_its_rules_on_random_segments() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = move |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let (mut groups_seen, mut joined, mut twice, mut with_clean) = (0, 0, 0, 0);
        for case in 0..3000 {
            let cap = [100_000, 400_000, 1_600_000][rnd(3) as usize];
            let n = 2 + rnd(14) as usize;
            let sizes: Vec<u32> = (0..n).map(|_| match rnd(4) { 0 => 1_000 + rnd(12_000), 1 => 10_000 + rnd(60_000), 2 => cap as u64 / 4 + rnd(cap as u64 / 2), _ => cap as u64 / 2 + rnd(cap as u64 / 8) } as u32).collect();
            let (index, m) = metas(&sizes);
            let all: Vec<SegmentMeta> = m.into_iter().map(|s| match rnd(3) { 0 => s, _ => { let dead = (s.max_doc() as u64 * rnd(45) / 100) as u32; s.with_delete_meta(dead, 1) } }).collect();
            let held: Vec<usize> = (0..n).filter(|_| rnd(6) == 0).collect();
            let (rule, started) = asked(Cap::Docs(cap), &all, &held);
            let busy: HashSet<usize> = held.iter().copied().chain(started.iter().flat_map(|c| c.0.iter().map(|id| all.iter().position(|m| m.id() == *id).unwrap()))).collect();
            let plan = plan_of(&rule, &all);
            let what = format!("case {case}: cap {cap}, sizes {sizes:?}, dead {:?}, busy {busy:?}, plan {plan:?}", all.iter().map(|s| s.num_deleted_docs()).collect::<Vec<_>>());
            // Every segment with a deleted document is in the plan, and no segment is in it twice.
            let mut places: Vec<usize> = plan.iter().flatten().copied().collect();
            places.sort();
            assert!(places.windows(2).all(|w| w[0] != w[1]), "{what}");
            assert!((0..n).all(|i| all[i].num_deleted_docs() == 0 || places.contains(&i)), "{what}");
            for g in &plan {
                // Neighbours in time with none left out between them, at least one deleted document, under the cap.
                assert!(g.windows(2).all(|w| w[1] == w[0] + 1), "{what}");
                assert!(g.iter().any(|&i| all[i].num_deleted_docs() > 0), "{what}");
                if g.len() > 1 {
                    assert!(g.iter().all(|i| !busy.contains(i)), "{what}");
                    assert!(g.iter().map(|&i| all[i].num_docs() as usize).sum::<usize>() <= cap, "{what}");
                    joined += 1;
                    with_clean += g.iter().any(|&i| all[i].num_deleted_docs() == 0) as usize;
                }
            }
            groups_seen += plan.len();
            // After the purge the rule joins none of the new segments again. The store after it: each group of
            // the plan is one new segment, the rest is as it was, and the same segments are busy.
            let mut after: Vec<SegmentMeta> = Vec::new();
            let (mut new, mut still_busy) = (HashSet::new(), Vec::new());
            let mut i = 0;
            while i < n {
                match plan.iter().find(|g| g[0] == i).filter(|_| !busy.contains(&i)) {
                    Some(g) => {
                        let docs: u32 = g.iter().map(|&i| all[i].num_docs()).sum();
                        if docs > 0 {
                            after.push(index.new_segment_meta(SegmentId::generate_random(), docs));
                            new.insert(after.last().unwrap().id());
                        }
                        i += g.len();
                    }
                    None => {
                        if busy.contains(&i) {
                            still_busy.push(after.len());
                        }
                        after.push(all[i].clone());
                        i += 1;
                    }
                }
            }
            let (_, next) = asked(Cap::Docs(cap), &after, &still_busy);
            assert!(next.iter().all(|c| c.0.iter().all(|id| !new.contains(id))), "the rule joins a new segment again: {what}, then {:?}", next.iter().map(|c| docs_of(&after, c)).collect::<Vec<_>>());
            // The same segments, each written again alone: how often the rule then joins one of them again.
            let alone: Vec<SegmentMeta> = (0..n).map(|i| if busy.contains(&i) || all[i].num_deleted_docs() == 0 { all[i].clone() } else { index.new_segment_meta(all[i].id(), all[i].num_docs().max(1)) }).collect();
            let rewritten: HashSet<SegmentId> = (0..n).filter(|i| !busy.contains(i) && all[*i].num_deleted_docs() > 0).map(|i| all[i].id()).collect();
            let (_, next) = asked(Cap::Docs(cap), &alone, &held);
            twice += next.iter().filter(|c| c.0.iter().any(|id| rewritten.contains(id))).count();
        }
        // The cases are not all easy ones: many plans have a group, some groups have a clean neighbour, and with
        // each segment alone the rule would often have joined them after.
        eprintln!("purge plans: {groups_seen} merges in 3000 cases, {joined} of them join neighbours ({with_clean} with a clean neighbour); with every segment alone, the rule joins {twice} times after");
        assert!(joined > 300 && with_clean > 30 && twice > 300, "{joined} {with_clean} {twice}");
    }

    #[test]
    fn a_segment_that_crosses_the_retention_cutoff_keeps_its_dead_documents() {
        // Three finished segments, 40% dead each, with documents from time 10 to 19, 20 to 29 and 30 to 39.
        let (_i, m) = metas(&[100_000; 3]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let from: HashMap<SegmentId, i64> = m.iter().map(|s| s.id()).zip([10, 20, 30]).collect();
        let times: TimesOf = Arc::new(move |s| from.get(&s.id()).map(|t| (*t, *t + 9)));
        let rewritten = |cutoff: i64| {
            let got = CappedMerges::new(Cap::Docs(100_000), times.clone(), none_held(), Arc::new(AtomicI64::new(cutoff))).compute_merge_candidates(&m);
            let mut t: Vec<i64> = got.iter().map(|c| { assert_eq!(c.0.len(), 1); m.iter().position(|s| s.id() == c.0[0]).unwrap() as i64 }).collect();
            t.sort();
            t
        };
        assert_eq!(rewritten(i64::MIN), [0, 1, 2], "no retention: all three are written again");
        // The cutoff is at 25: the second segment crosses it (its dead documents are the old ones) and waits to go
        // as a file. The third has no old document: its dead documents come from deletes, so it is written again.
        // (The first is wholly old: the store's commit removes it before the rule is asked.)
        assert_eq!(rewritten(25), [2]);
        assert_eq!(rewritten(30), [2], "a segment that starts at the cutoff has no old document");
        // A segment that crosses the cutoff but stays for more than 7 days is written again: its dead documents
        // would stay in the file that long.
        let (_i, m) = metas(&[100_000]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let upto = |newest: i64| -> TimesOf { Arc::new(move |_| Some((0, newest))) };
        let rule = |t: TimesOf| CappedMerges::new(Cap::Docs(100_000), t, none_held(), Arc::new(AtomicI64::new(1000)));
        assert!(rule(upto(1000 + RETIRE_WITHIN_MS)).compute_merge_candidates(&m).is_empty());
        assert_eq!(rule(upto(1001 + RETIRE_WITHIN_MS)).compute_merge_candidates(&m).len(), 1);
    }

    /// A merge of up to 32 neighbours after a load leaves no more segments than merges of 8 did, and holds the rules of
    /// the module: neighbours only, none in two merges, none over the cap, each segment written once.
    #[test]
    fn many_neighbours_leave_no_more_segments_than_eight() {
        let mut x = 7u64;
        let mut next = |n: u64| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) % n
        };
        let (mut fewer, mut more) = (0, vec![]);
        for _ in 0..4_000 {
            let top = [100, 3_000, 40_000, 300_000][next(4) as usize];
            let sizes: Vec<u32> = (0..1 + next(90)).map(|_| if next(3) == 0 { 1 + next(top) as u32 } else { (top / 10 + 1 + next(top / 20 + 1)) as u32 }).collect();
            let (_index, m) = metas(&sizes);
            let times = times_of(&m, &(0..sizes.len() as i64).collect::<Vec<_>>());
            for cap in [Cap::Docs(1_000_000), Cap::Docs(100_000), Cap::Share(8)] {
                let rule = CappedMerges::new(cap, times.clone(), none_held(), never());
                let (docs, count_dead) = rule.cap(&m);
                let order = rule.order(&m, &[]);
                let new = rule.join_among(&order, docs, count_dead);
                let summaries = matches!(cap, Cap::Share(_));
                let eight = merges(&order, if summaries { docs.min(JOIN_DOCS) } else { docs }, count_dead, (2, MERGE_FACTOR), !summaries, false);
                let by_rule = merges(&order, docs, count_dead, RULE, true, false);
                let sum = |r: &Range<usize>| order[r.clone()].iter().map(|s| s.docs).sum::<usize>();
                let most = |r: &Range<usize>| order[r.clone()].iter().map(|s| s.docs).max().unwrap();
                let eight: Vec<Range<usize>> = eight.into_iter().filter(|r| by_rule.contains(r) || (sum(r) >= JOIN_FROM && sum(r) >= 2 * most(r))).collect();
                let left = |out: &[Range<usize>]| order.len() - out.iter().map(|r| r.len() - 1).sum::<usize>();
                assert!(new.windows(2).all(|w| w[0].end <= w[1].start) && new.iter().all(|r| r.len() > 1 && r.len() <= AFTER_LOAD && sum(r) <= docs), "{sizes:?}: {new:?}");
                fewer += (left(&new) < left(&eight)) as usize;
                if left(&new) > left(&eight) {
                    more.push((left(&new), left(&eight), sizes.clone()));
                }
            }
        }
        more.sort_by_key(|(n, e, _)| std::cmp::Reverse(n - e));
        assert!(fewer > 3_000 && more.is_empty(), "{fewer} fewer, {} more, the worst {:?}", more.len(), more.first());
    }

    /// A live store: one segment for each number of `commits`, and after each commit the merges that the rule asks for
    /// (all done before the next commit). Gives the documents that the merges wrote, and the most segments at once.
    fn live(cap: Cap, start: u32, commits: impl Iterator<Item = u32>) -> (u64, usize) {
        let (index, _) = metas(&[]);
        let all: Arc<Mutex<Vec<SegmentMeta>>> = Arc::default();
        let times: Arc<Mutex<HashMap<SegmentId, i64>>> = Arc::default();
        let (a, t) = (all.clone(), times.clone());
        let time: TimesOf = Arc::new(move |m| t.lock().unwrap().get(&m.id()).map(|t| (*t, *t)));
        let rule = CappedMerges::new(cap, time, Arc::new(move || a.lock().unwrap().clone()), never());
        let (mut wrote, mut most) = (0, 0);
        for (now, docs) in (0i64..).zip([start].into_iter().chain(commits).filter(|n| *n > 0)) {
            let new = index.new_segment_meta(SegmentId::generate_random(), docs);
            times.lock().unwrap().insert(new.id(), now);
            all.lock().unwrap().push(new);
            loop {
                let listed = all.lock().unwrap().clone();
                let found = rule.compute_merge_candidates(&listed);
                if found.is_empty() {
                    break;
                }
                for c in found {
                    let docs = docs_of(&listed, &c).iter().sum();
                    let joined = index.new_segment_meta(SegmentId::generate_random(), docs);
                    let mut times = times.lock().unwrap();
                    let newest = c.0.iter().filter_map(|id| times.remove(id)).max().unwrap();
                    times.insert(joined.id(), newest);
                    let mut all = all.lock().unwrap();
                    all.retain(|m| !c.0.contains(&m.id()));
                    all.push(joined);
                    wrote += docs as u64;
                }
            }
            most = most.max(all.lock().unwrap().len());
        }
        (wrote, most)
    }

    /// The indexes with the grow rule: a cap as in a store, and the share of `traces/`.
    fn growing() -> Vec<Cap> {
        [Cap::Docs(1_000_000)].into_iter().chain(GROW_TRACES.then_some(Cap::Share(8))).collect()
    }

    /// The grow rule (D703): small commits do not write a growing segment again and again. Without it, these commits of 1
    /// document wrote 1,429 to 4,286 times their documents, those of 10 175 to 181 times, those of 100 20 to 23 times.
    #[test]
    fn small_commits_do_not_write_a_growing_segment_again_and_again() {
        for cap in growing() {
            for start in [0, 20_000] {
                for (per, commits, bound) in [(1u32, 20_000, 14), (10, 20_000, 11), (100, 10_000, 9)] {
                    let (wrote, most) = live(cap, start, (0..commits).map(|_| per));
                    let new = per as u64 * commits as u64;
                    // The segment of the start may be written again a few times: 1.5 times larger each time.
                    assert!(wrote <= bound * new + 4 * start as u64, "{cap:?}, {commits} commits of {per} after {start}: {wrote} documents written for {new}");
                    assert!(most <= 60, "{cap:?}, {commits} commits of {per} after {start}: {most} segments");
                }
            }
        }
    }

    /// Commits of 1 to 4,096 documents, small ones as often as large ones. The rule passes over the oldest segment of a
    /// merge only: with the largest passed over, the small ones before it waited for ever (thousands of segments).
    #[test]
    fn commits_in_bursts_do_not_pile_up_segments() {
        for cap in growing() {
            let mut x = 88_172_645_463_325_252u64;
            let mut next = |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % n
            };
            let sizes: Vec<u32> = (0..20_000).map(|_| 1 + { let top = 1 << next(13); next(top) } as u32).collect();
            let docs: u64 = sizes.iter().map(|n| *n as u64).sum();
            let (wrote, most) = live(cap, 0, sizes.into_iter());
            assert!(most <= 70 && wrote <= 7 * docs, "{cap:?}: {most} segments, {wrote} documents written for {docs}");
        }
    }

    /// What the grow rule passes over, and what not: a segment with ONE deleted span is written again with the 7 after it,
    /// so that the text of the span leaves the disk as soon as without the rule. `traces/` without the grow rule merges it
    /// always; with it, only with many deleted documents (every commit replaces summaries there).
    #[test]
    fn the_grow_rule_passes_over_one_large_old_segment_and_never_over_a_deleted_span() {
        let cap = Cap::Docs(1_000_000);
        let started = |cap: Cap, sizes: &[(u32, u32)]| -> Vec<Vec<u32>> {
            let (_i, m) = metas(&sizes.iter().map(|s| s.0).collect::<Vec<_>>());
            let m: Vec<SegmentMeta> = m.into_iter().zip(sizes).map(|(m, s)| if s.1 > 0 { m.with_delete_meta(s.1, 1) } else { m }).collect();
            asked(cap, &m, &[]).1.iter().map(|c| docs_of(&m, c)).collect()
        };
        for cap in growing() {
            let few = [(10, 0); 7];
            assert!(started(cap, &[&[(20_000, 0)], &few[..]].concat()).is_empty(), "{cap:?}: 70 documents do not write 20,000 again");
            assert_eq!(started(cap, &[&[(20_000, 0)], &few[..], &[(10, 0)]].concat()), [vec![10; 8]], "{cap:?}");
            // Just 1.5 times the oldest: one merge of all.
            assert_eq!(started(cap, &[&[(700, 0)], &[(50, 0); 7][..]].concat()).len(), 1, "{cap:?}");
            assert!(started(cap, &[&[(701, 0)], &[(50, 0); 7][..]].concat()).is_empty(), "{cap:?}");
            assert_eq!(started(cap, &[&[(20_000, 8_000)], &few[..]].concat()), [[&[12_000], &[10; 7][..]].concat()], "{cap:?}");
            for deleted in [1, 6_000] {
                let want: Vec<Vec<u32>> = if cap == Cap::Share(8) { vec![] } else { vec![[&[20_000 - deleted], &[10; 7][..]].concat()] };
                assert_eq!(started(cap, &[&[(20_000, deleted)], &few[..]].concat()), want, "{cap:?}, {deleted} deleted");
            }
            // The second one has it: the clean one before it stays, and the second goes with the 7 after it.
            if cap != Cap::Share(8) {
                assert_eq!(started(cap, &[&[(20_000, 0), (6_000, 1)], &few[..]].concat()), [[&[5_999], &[10; 7][..]].concat()], "{cap:?}");
            }
        }
        if !GROW_TRACES {
            for deleted in [0, 1] {
                assert_eq!(started(Cap::Share(8), &[&[(20_000, deleted)], &[(10, 0); 7][..]].concat()).len(), 1);
            }
        }
        assert_eq!(started(cap, &[&[(10, 0); 7][..], &[(20_000, 0)]].concat()).len(), 1, "a large one that is not the oldest is taken");
    }

    /// A purge asks the same rule: for one deleted document in a small segment it does not write the large one before it.
    #[test]
    fn a_purge_follows_the_grow_rule() {
        for cap in growing() {
            let (_i, m) = metas(&[20_000, 10, 10, 10, 10, 10, 10, 10]); // (a deleted document in the first: the rule takes all 8)
            let all: Vec<SegmentMeta> = m.into_iter().enumerate().map(|(i, s)| if i == 1 { s.with_delete_meta(5, 1) } else { s }).collect();
            let (rule, started) = asked(cap, &all, &[]);
            assert!(started.is_empty(), "{cap:?}");
            assert_eq!(plan_of(&rule, &all), [vec![1]], "{cap:?}");
        }
    }

    /// After a load (D606): the groups that are left over join with fewer than 8 neighbours. But a store that opens
    /// often does not write a big segment again for a few new spans, and a finished one stays.
    #[test]
    fn the_merges_after_a_load() {
        let join = |cap: Cap, sizes: &[u32]| -> Vec<Vec<u32>> {
            let (_index, m) = metas(sizes);
            let (times, all) = (times_of(&m, &(0..sizes.len() as i64).collect::<Vec<_>>()), m.clone());
            let rule = CappedMerges::new(cap, times, Arc::new(move || all.clone()), never());
            rule.join().iter().map(|ids| docs_of(&m, &MergeCandidate(ids.clone()))).collect()
        };
        let spans = Cap::Docs(1_000_000);
        // 22 groups: one merge, also where the rule would make two of 8 and leave 6. Nothing joins them after this.
        assert_eq!(join(spans, &[37_000; 22]), [vec![37_000; 22]]);
        // Few documents, but as many neighbours as the rule needs: a load of big spans makes such groups.
        assert_eq!(join(spans, &[40; 20]), [vec![40; 20]]);
        assert_eq!(join(spans, &[40; 7]), Vec::<Vec<u32>>::new());
        // A big one and many small ones: the big one is not written again. Of summaries, the small ones wait for the
        // rule, which takes them at the next commit.
        assert_eq!(join(spans, &[[60_000].as_slice(), &[10; 20]].concat()), [vec![10; 20]]);
        assert_eq!(join(Cap::Share(8), &[&[800_000; 8], [100_000].as_slice(), &[10; 20]].concat()), Vec::<Vec<u32>>::new());
        assert_eq!(join(spans, &[[9_000].as_slice(), &[10; 9]].concat()), [[[9_000].as_slice(), &[10; 7]].concat()]);
        // What one merge does not take in one step is joined as before, by 8 (the review of 62bd9161).
        assert_eq!(join(spans, &[[40_000].as_slice(), &[2_000; 14]].concat()), [[[40_000].as_slice(), &[2_000; 7]].concat(), vec![2_000; 7]]);
        assert_eq!(join(Cap::Share(8), &[[5_000_000; 8], [600_000; 8]].concat()), Vec::<Vec<u32>>::new(), "over `JOIN_DOCS`");
        // At most 32, so that a merge thread keeps a block of each file that it reads.
        assert_eq!(join(spans, &[20_000; 40]), [vec![20_000; 32], vec![20_000; 8]]);
        // More than the cap holds: each merge is as full as it can be.
        assert_eq!(join(Cap::Docs(400_000), &[37_000; 30]), [vec![37_000; 10], vec![37_000; 10], vec![37_000; 10]]);
        assert_eq!(join(spans, &[37_000, 37_000]), [vec![37_000, 37_000]]);
        assert_eq!(join(spans, &[37_000]), Vec::<Vec<u32>>::new());
        // A finished segment, then two groups of a second load; and the groups next to a merged one of another size.
        assert_eq!(join(spans, &[900_000, 37_000, 37_000]), [vec![37_000, 37_000]]);
        assert_eq!(join(spans, &[300_000, 37_000, 37_000]), [vec![37_000, 37_000]]);
        // A few new spans: the big neighbour is not written again for them. Small segments: no merge is worth it.
        assert_eq!(join(spans, &[47_000, 10]), Vec::<Vec<u32>>::new());
        assert_eq!(join(spans, &[47_000, 10, 10, 10]), Vec::<Vec<u32>>::new());
        assert_eq!(join(spans, &[3_000, 3_000, 3_000]), Vec::<Vec<u32>>::new());
        // The cap holds.
        assert_eq!(join(Cap::Docs(100_000), &[40_000; 5]), [vec![40_000; 2], vec![40_000; 2]]);
        // The summaries of `heavy`: every size, up to the cap of their index.
        assert_eq!(join(Cap::Share(8), &[5044, 5039, 5007, 4962, 1539]), [vec![5044, 5039, 5007, 4962, 1539]]);
        assert_eq!(join(Cap::Share(8), &[9_000, 900, 9_000]), [vec![9_000, 900, 9_000]]);
        assert_eq!(join(Cap::Share(8), &[13_195, 40]), Vec::<Vec<u32>>::new());
    }
}
