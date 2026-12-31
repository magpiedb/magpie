//! The machine of the upgrade in place (docs/DESIGN-UPGRADE.md part B; ANU-118, gate R): the rebuild of a whole
//! store into a new generation folder, its publish, and the two ways out (`finalize`, `undo`).
//!
//! The word "rebuild" here is the rebuild of a whole store by an upgrade. It is not the rebuild of an hour of
//! pieces (`Writer::rebuild`, `tests/rebuild.rs`).
//!
//! One process holds the writer lock of the store folder from the first step to the last. The states (B4):
//!
//! 1. Inspect: the door, the marks, the whole tail read, the room, the checksums of the source. Only reads.
//! 2. Prepare: `gen-N+1/` is made, empty.
//! 3. Build: every live span and score of the source is read (`Source`, the read path of `Export`) and written
//!    into a store on `gen-N+1` (`Store::open_in`, `Store::prepare_replay`). Every commit of that store holds the
//!    commit number of the source. Several threads read and prepare, and one puts the parts in their order
//!    (`Source::walk`).
//! 4. Verify: the new generation is walked with the same code: the counts and the sums of the lines are equal.
//! 5. Recover: the log files of the source are copied byte for byte, and a normal open of `gen-N+1` applies them.
//! 6. Publish: the record is replaced (one rename), with the flush order of B4.
//!
//! Until the rename the store is the source, and nothing of the source is ever changed (U3): a failure removes
//! `gen-N+1`, and a kill leaves it for the leftover rule of the next writer open (`crate::upgrade`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tantivy::collector::{Count, DocSetCollector};
use tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::{Directory, HasLen, Index, Searcher, TantivyDocument, Term};

use super::delete::ByNum;
use super::{commit_seq, commit_seq_as, live_files, payload_packs, payload_seq_as, readers, refuse, span_sizes, testing, Carried, Durability, Options, Store, Undo, WriterLock, TRACES_DIR};
use crate::packs::{self, Named};
use crate::dir::IndexDir;
use crate::export::{Entry, Export, Rows};
use crate::one_span::OneSpan;
use crate::ordered::{ordered, Out};
use crate::packed::{Cache as PackedCache, Packed};
use crate::query::{time_range, NumSet};
use crate::span::{f, schema, Fields, DOC_COMMIT, DOC_SCORE, DOC_SPAN, DOC_TRACE, SCHEMA_VERSION};
use crate::upgrade::Kind;
use crate::{door, tokenizer, wal, Error, Result, Score, Span};

/// The file of an upgrade in the generation folder that it made (`crate::upgrade::STATE`).
const STATE: &str = crate::upgrade::STATE;

/// The room that a rebuild asks for, in bytes of the live files of the source (B15): the merges of the build write a new
/// segment before the old ones go, and the new store can be larger than the old one. Measured: the new files took at
/// most 1.36 times the old ones on a store of 21 GB, and 1.47 times in any run (F163).
const BUILD_ROOM: u64 = 2;

/// What an upgrade, a finalize or an undo did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeReport {
    /// The number of the store before and after (`SCHEMA_VERSION`).
    pub from: u32,
    pub to: u32,
    /// "rebuild".
    pub kind: String,
    /// The generation that is live when the call returns (1: the files are in the store folder).
    pub generation: u64,
    /// Live spans and scores carried, and the traces of the new generation, before the tail was applied.
    pub spans: u64,
    pub scores: u64,
    pub traces: u64,
    /// Bytes of the live files of the source, and of its log files.
    pub source_bytes: u64,
    pub tail_bytes: u64,
    /// Records of the tail that the open of the new generation applied, and how many of them are deletes by filter.
    pub tail_records: u64,
    pub deletes_by_filter: u64,
    /// Deletes of the tail that the upgrade did NOT carry, because the step changes what a query means (B7): a
    /// delete in a tail matched nothing or did not finish, and with the rules of the new build it could delete
    /// traces that the old build did not promise to delete. Run them again when this is not 0.
    pub deletes_not_run: u64,
    /// The source stopped between the two commits of a commit ("plain", "drop", "delete"), and the rebuild read
    /// it as its open would have repaired it.
    pub apart: Option<String>,
    /// The last write-log number of the new generation at publish (its commit and its tail).
    pub wal_seq: u64,
    /// Bytes that the old copy holds (after an upgrade: the store needs this room until `finalize`), or that a
    /// finalize or an undo removed.
    pub old_copy_bytes: u64,
    /// `undo`: writes after the publish that were lost.
    pub writes_lost: u64,
    /// The steps that ran, in order.
    pub steps: Vec<String>,
}

/// What an upgrade wrote into the generation folder that it made, before publish: where the store came from, and
/// its last write-log number at publish (`undo` counts later writes against it).
#[derive(Serialize, Deserialize)]
struct State {
    from_compat: u32,
    to_compat: u32,
    /// 1: the files of the old copy are in the store folder itself.
    from_generation: u64,
    generation: u64,
    last_record: u64,
    published_at_ms: i64,
    /// false: the upgrade of an open (`Upgrade::Auto`), which removes the old files right after its publish. When
    /// a stop left them, the next such open removes them (`finish_auto`).
    #[serde(default = "yes")]
    keep_old: bool,
}

fn yes() -> bool {
    true
}

/// How far an upgrade is, and the way to stop it: for another thread than the one that runs the upgrade
/// (`upgrade::run_with`).
#[derive(Debug, Default)]
pub struct UpgradeProgress {
    /// The step (from 1; 0: not started), and the part of it that `done` of `total` covers, in percent.
    at: Mutex<(u32, [u32; 2])>,
    done: AtomicU64,
    total: AtomicU64,
    stop: std::sync::atomic::AtomicBool,
    /// The upgrade is a relink: steps 2 and 3 have other words (`SHOWN_RELINK`).
    relink: std::sync::atomic::AtomicBool,
}

/// Where an upgrade is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpgradeNow {
    /// The step that runs, from 1 to `steps`.
    pub step: u32,
    pub steps: u32,
    /// What the step does, in words for a person.
    pub what: &'static str,
    /// How much of the step is done. The steps do not take equally long.
    pub percent: u32,
}

/// The steps that a person sees (`UpgradeNow::what`). Not the steps of `UpgradeReport::steps`: those are many and
/// short.
const SHOWN: [&str; 5] = ["reading the old files", "copying the spans and scores", "comparing the copy with the old files", "applying the write log", "switching to the new files"];

/// `SHOWN` for an upgrade that copies no span (a relink, `upgrade::Kind::Relink`).
const SHOWN_RELINK: [&str; 5] = ["reading the old files", "giving the old files a second name", "comparing the new names with the old files", "applying the write log", "switching to the new files"];

impl UpgradeProgress {
    pub fn new() -> UpgradeProgress {
        UpgradeProgress::default()
    }

    /// None: the upgrade has not started.
    pub fn now(&self) -> Option<UpgradeNow> {
        let (step, [from, to]) = *self.at.lock().unwrap_or_else(|e| e.into_inner());
        let what = if self.relink.load(Relaxed) { &SHOWN_RELINK } else { &SHOWN }.get((step as usize).checked_sub(1)?)?;
        let (done, total) = (self.done.load(Relaxed), self.total.load(Relaxed).max(1));
        let part = (done.min(total) as u128 * (to - from) as u128 / total as u128) as u32;
        Some(UpgradeNow { step, steps: SHOWN.len() as u32, what, percent: from + part })
    }

    /// Asks the upgrade to end. It ends with an error within a moment, and the store is as it was before; only the
    /// last step (the write log, the switch) runs to its end.
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    fn part(&self, step: u32, percent: [u32; 2], total: u64) {
        let mut at = self.at.lock().unwrap_or_else(|e| e.into_inner());
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
        *at = (step, percent);
    }

    fn add(&self, done: u64) {
        self.done.fetch_add(done, Relaxed);
    }

    /// The question of every loop of the upgrade: an error when someone asked it to end.
    fn go_on(&self) -> Result<()> {
        if !self.stopped() {
            return Ok(());
        }
        let step = self.now().map_or(0, |n| n.step);
        Err(Error::Io(std::io::Error::new(std::io::ErrorKind::Interrupted, format!("the upgrade was stopped in step {step} of {}: the store is as it was before it, and the next start begins it again", SHOWN.len()))))
    }
}

/// How often an upgrade of an open (`Upgrade::Auto`) may start and not come to its end (a kill, no memory, a stop, an
/// error in the middle) before the opens refuse to start it again. Without a limit, a machine that stops a long
/// upgrade at a fixed time, or starts a server that failed again, begins the upgrade again for ever.
const MAX_STARTS: u32 = 3;

/// The file in the store folder that counts those starts. The store folder may hold it: every look at the folder
/// passes over a name with a dot (door.rs).
const STARTS: &str = ".magpie-upgrade-starts.json";

/// What `STARTS` holds.
#[derive(Serialize, Deserialize)]
struct Starts {
    from: u32,
    to: u32,
    starts: u32,
    last_at_ms: i64,
}

impl Starts {
    /// One more start, on the drive before the work begins. An error after `MAX_STARTS` starts with no end. Returns the
    /// file as it was (`put_back`).
    fn count(root: &Path, from: u32) -> Result<Option<Vec<u8>>> {
        let path = root.join(STARTS);
        // A file that cannot be read counts as none: it is not part of the store, and nothing else writes it.
        let old = fs::read(&path).ok();
        let before = old.as_ref().and_then(|b| serde_json::from_slice::<Starts>(b).ok()).filter(|s| (s.from, s.to) == (from, SCHEMA_VERSION)).map_or(0, |s| s.starts);
        if before >= MAX_STARTS {
            return Err(refuse(format!(
                "{}: the upgrade of this store was started {before} times and never came to its end (a kill, no memory, a limit on the time of a start, or an error: the logs of those starts say it), so it does not start by itself again. The store is as it was. Run it by hand, where nothing stops it: `{}` (from a program: `upgrade.run`). Or delete {} to let it start by itself again.",
                root.display(),
                crate::upgrade::command("", root),
                path.display()
            )));
        }
        let mut file = File::create(&path)?;
        file.write_all(&serde_json::to_vec(&Starts { from, to: SCHEMA_VERSION, starts: before + 1, last_at_ms: now_ms() }).map_err(std::io::Error::other)?)?;
        file.sync_all()?;
        flush_quietly(root)?;
        Ok(old)
    }

    fn forget(root: &Path) {
        let _ = fs::remove_file(root.join(STARTS));
    }

    /// This start did no work: it is not counted.
    fn put_back(root: &Path, old: Option<Vec<u8>>) {
        match old {
            Some(old) => drop(fs::write(root.join(STARTS), old)),
            None => Starts::forget(root),
        }
    }
}

/// The steps of one call, for the tests of a crash or an error in the middle (`testing::UPGRADE_ABORT_AT`,
/// `testing::UPGRADE_FAIL_AT`, `testing::UPGRADE_STEPS`).
struct Steps {
    n: u64,
    names: Vec<String>,
}

impl Steps {
    fn new() -> Steps {
        Steps { n: 0, names: Vec::new() }
    }

    /// Runs one step. The test switches: an error in place of the step, or the end of the process (`abort`, no
    /// clean-up) right after it.
    fn run<T>(&mut self, name: &str, step: impl FnOnce() -> Result<T>) -> Result<T> {
        self.n += 1;
        self.names.push(name.to_string());
        testing::UPGRADE_STEPS.with_borrow_mut(|s| {
            if let Some(s) = s {
                s.push(name.to_string());
            }
        });
        if let Some(hook) = testing::UPGRADE_HOOK.with_borrow(|h| h.clone()) {
            hook(name);
        }
        let hold = testing::UPGRADE_HOLD.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((_, file)) = hold.filter(|(n, _)| *n == self.n) {
            while file.exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        if self.n == testing::UPGRADE_PANIC_AT.load(Relaxed) {
            testing::UPGRADE_PANIC_AT.store(0, Relaxed);
            panic!("testing::UPGRADE_PANIC_AT: step {} ({name})", self.n);
        }
        if testing::UPGRADE_FAIL_AT.get() == self.n {
            return Err(Error::Io(std::io::Error::other(format!("testing::UPGRADE_FAIL_AT: step {} ({name})", self.n))));
        }
        let out = step()?;
        if testing::UPGRADE_ABORT_AT.load(std::sync::atomic::Ordering::Relaxed) == self.n {
            std::process::abort();
        }
        Ok(out)
    }
}

/// Who owns the store: the owner of its record. Root can run the command on the store of a server that runs as
/// another user, and what root makes is root's: the server then could not open the store.
struct Owner(#[cfg(unix)] Option<(u32, u32)>);

impl Owner {
    fn of(root: &Path) -> Owner {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Owner(fs::metadata(root.join(door::RECORD)).ok().map(|m| (m.uid(), m.gid())))
        }
        #[cfg(not(unix))]
        {
            let _ = root;
            Owner()
        }
    }

    /// Gives a file, or a folder with all in it, to the owner of the store. Only what has another owner or group, and
    /// only where the system lets this user do it: without the right, the files are as this user makes files.
    fn gets(&self, path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (Some((uid, gid)), Ok(m)) = (self.0, fs::symlink_metadata(path)) else { return };
            if m.is_dir() {
                for e in fs::read_dir(path).into_iter().flatten().flatten() {
                    self.gets(&e.path());
                }
            }
            if (m.uid(), m.gid()) != (uid, gid) {
                let _ = std::os::unix::fs::lchown(path, Some(uid), Some(gid));
            }
        }
        #[cfg(not(unix))]
        let _ = path;
    }
}

/// A flush of a file or a folder to the drive (on macOS `F_FULLFSYNC`), as `IndexDir::atomic_write` flushes.
fn flush(path: &Path) -> Result<()> {
    flushed(&File::open(path)?, path)
}

/// The flush of an open file or folder; the tests read what was flushed, in order (`testing::UPGRADE_FLUSHED`).
fn flushed(file: &File, path: &Path) -> Result<()> {
    file.sync_all()?;
    testing::UPGRADE_FLUSHED.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.push(path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
        }
    });
    Ok(())
}

/// `flush` of a folder for a file that is not part of the store: the tests of the order of publish do not see it.
fn flush_quietly(path: &Path) -> Result<()> {
    Ok(File::open(path)?.sync_all()?)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The sums of a walk: the count of the spans and of the scores, and for each the sum of a 128-bit hash of every
/// line of `export`. A SUM, never XOR: two equal copies of a span (a store can hold them) would cancel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sums {
    spans: u64,
    span_sum: u128,
    scores: u64,
    score_sum: u128,
}

/// 128 bits of a line: two SipHash values of the standard library (fixed keys: both walks of one upgrade run in one
/// process), the second over the line after one more byte.
fn hash(line: &str) -> u128 {
    use std::hash::Hasher;
    let mut a = std::collections::hash_map::DefaultHasher::new();
    a.write(line.as_bytes());
    let mut b = std::collections::hash_map::DefaultHasher::new();
    b.write(&[0x9e]);
    b.write(line.as_bytes());
    ((a.finish() as u128) << 64) | b.finish() as u128
}

impl Sums {
    fn and(&mut self, o: Sums) {
        self.spans += o.spans;
        self.scores += o.scores;
        self.span_sum = self.span_sum.wrapping_add(o.span_sum);
        self.score_sum = self.score_sum.wrapping_add(o.score_sum);
    }
}

/// Some spans or some scores of a source, in the order of the walk.
enum Part {
    /// With each span: where its texts are, when it is a packed span that is carried (it then has no text here).
    Spans(Vec<(Span, Option<Carried>)>),
    Scores(Vec<Score>),
}

/// How a walk shares its work out (`Source::walk`).
struct Workers {
    /// The threads that read the stored documents and make something of them. 1: no thread of its own.
    threads: usize,
    /// What the parts of all threads may hold in memory together.
    memory: u64,
}

impl Workers {
    /// Of a rebuild with these options. One thread when the store that it builds takes no groups (`bulk::limits`: a
    /// small machine, or a caller who wants a small store, as a server with many tenants): its one index worker is
    /// then the slow part, and the threads would only take CPU from others.
    /// `alone`: nothing else works meanwhile (the walk of `verify`).
    fn of(opts: &Options, source: &Source, alone: bool) -> Workers {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        // (A pack whose rows become live spans is read through one reader of packs, in the order of the walk.)
        let many = source.next_piece == 0 && !source.unpack && crate::bulk::limits(opts, cores, 0).is_some();
        let threads = match testing::UPGRADE_WORKERS.load(Relaxed) {
            0 if !many => 1,
            0 if alone => cores.clamp(1, 16),
            // The groups of the new store have three of four CPUs (bulk.rs). They wait for spans more often than the walk
            // waits for a CPU: on 16 CPUs 8 threads took 15.5 s where 4 took 24.7 s, and 16 took 12.7 s with 0.6 GB
            // more memory (results/anu118-finish).
            0 => (cores / 2).clamp(2, 8),
            n if source.next_piece == 0 && !source.unpack => n,
            _ => 1,
        };
        Workers { threads, memory: (threads as u64 * 4 * PART_LINES).min(256 << 20) }
    }
}

/// A thread of a walk takes rows for about this much text at a time.
const PART_LINES: u64 = 4 << 20;
/// What a part holds in memory for each byte of its lines: the values, their documents and the lines.
const PART_COST: u64 = 3;

/// How a source that stopped between the two commits of a commit is read (B5): the three rules of
/// `Writer::repair`, with no write to the source.
enum Apart {
    /// A plain commit is taken back: the spans are those of the span index; the scores that the commit wrote go
    /// (their keys), and the scores that it replaced or deleted come back.
    Plain { score_keys: std::collections::HashSet<String>, old_scores: Vec<Score> },
    /// A drop is finished: the spans from the cutoff on are kept.
    Drop(i64),
    /// A delete is finished: the spans whose trace has a summary are kept (by the trace number).
    Delete(std::sync::Arc<NumSet>),
}

/// A store folder of live files, read with no writer and no change: both indexes, each at its own commit.
struct Source {
    fields: Fields,
    index: Index,
    tindex: Index,
    spans: Searcher,
    traces: Searcher,
    span_seq: u64,
    trace_seq: u64,
    apart: Option<Apart>,
    next_piece: u64,
    /// The packs that the commit of the span index names, open as files, and the id of the next one (packs.rs).
    /// None and 0 in a build with no packs.
    packs: std::sync::Arc<packs::Set>,
    next_pack: u64,
    /// Of them, those that the upgrade CARRIES (`carried_packs`): a live document names them, and this build keeps
    /// their format. In the order of the commit.
    carried: Vec<Named>,
    carry: crate::export::Carry,
    /// A live document names a pack that is not carried: its rows are read and become live spans. How many packs.
    unpack: bool,
    unpacked: u64,
    /// The walk gives each carried span what a summary keeps of its texts (`part`). false: the walk of `verify`.
    previews: bool,
}

/// What the summary of a trace keeps of one of its two texts (`Source::summary_texts`).
struct Kept {
    /// The span that gave the text.
    span_id: String,
    text: Box<str>,
    /// More than one live copy has that span id: the id does not say which copy gave the text.
    copies: bool,
}

/// Which packs of a source an upgrade carries as files (docs/pack-design.md section 10), and "a live document
/// names another one". A pack is carried when a live document names it and this build keeps its format.
///
/// This build has ONE pack format, and a reader that takes a file takes its format: so every pack is carried. A
/// later build that reads an old format and does not keep it puts its rule here; `testing::UPGRADE_UNPACK` stands
/// in for it. A pack with no live row is not carried: nothing names its rows, and a round of the store would let
/// it go.
fn carried_packs(fields: &Fields, spans: &Searcher, set: &packs::Set, new: bool) -> Result<(Vec<Named>, u64)> {
    let named = set.named();
    if named.is_empty() {
        return Ok((named, 0));
    }
    let mut live: std::collections::HashSet<u64> = std::collections::HashSet::new();
    for seg in spans.segment_readers() {
        if packs::row_column(fields, seg)?.is_none() {
            continue;
        }
        let of = crate::packs::column(seg, f::PK_PACK)?;
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            live.extend(of.first(doc));
        }
    }
    let not = if new { 0 } else { testing::UPGRADE_UNPACK.load(Relaxed) };
    let kept = |id: u64| not != u64::MAX && (id >= 64 || not & (1 << id) == 0);
    let mut carried = Vec::new();
    for n in named.into_iter().filter(|n| live.contains(&n.id) && kept(n.id)) {
        // The footer of a carried file is read once: its id, its generation, a format that this build takes.
        set.get(n.id)?.footer_facts()?;
        carried.push(n);
    }
    let unpacked = live.iter().filter(|id| !carried.iter().any(|n| n.id == **id)).count() as u64;
    Ok((carried, unpacked))
}

impl Source {
    /// Opens the two indexes of `live` with the schema that their own `meta.json` hold, through the folder of the
    /// packed files. It writes nothing: the caller holds the writer lock of the store, so no file goes away.
    /// `number`: the format number of the store (this build's, or that of an older store: `door::look_source`).
    fn open(live: &Path, number: u32) -> Result<Source> {
        let what = live.display().to_string();
        let packed = PackedCache::new(crate::packed::CACHE_BYTES);
        let one = |dir: &Path| -> Result<(Index, u64)> {
            if !dir.join("meta.json").exists() {
                return Err(refuse(format!("{what}: the store has no commit yet (no {}): open it for writing once", dir.join("meta.json").display())));
            }
            let index = Index::open(Packed::new(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?, &packed))?;
            tokenizer::register(&index);
            let seq = match index.load_metas()?.payload {
                Some(p) => payload_seq_as(&p, &what, number)?,
                None => return Err(refuse(format!("{what}: the store has no commit yet: open it for writing once"))),
            };
            Ok((index, seq))
        };
        let (index, span_seq) = one(live)?;
        let (tindex, trace_seq) = one(&live.join(TRACES_DIR))?;
        if trace_seq < span_seq {
            return Err(refuse(format!("{what}: the traces index is behind the spans (commit {trace_seq} < {span_seq})")));
        }
        let fields = Fields::new(&index.schema())?;
        let [spans, traces] = readers(&index, &tindex)?.map(|r| r.searcher());
        let next_piece = span_sizes(&index).2;
        let apart = if trace_seq > span_seq { Some(Source::apart(&fields, &traces)?) } else { None };
        // The packs of the commit of the span index, open as files: a lost one stops the upgrade before it changes
        // anything. `new`: the generation that an upgrade made carries all that it names.
        let (named, next_pack) = match index.load_metas()?.payload {
            Some(p) if fields.pk.is_some() => payload_packs(&p, &what)?,
            _ => (Vec::new(), 0),
        };
        // Apart from the account of the searches: other stores of the process answer meanwhile (D-pack-int4-2).
        let packs = packs::Set::apart(&IndexDir::open(live).map_err(tantivy::TantivyError::from)?, &named)?;
        let (carried, unpack) = carried_packs(&fields, &spans, &packs, false)?;
        let carry = std::sync::Arc::new(carried.iter().map(|n| n.id).collect());
        Ok(Source { fields, index, tindex, spans, traces, span_seq, trace_seq, apart, next_piece, packs, next_pack, carried, carry, unpack: unpack > 0, unpacked: unpack, previews: true })
    }

    /// The source that `verify` reads: a generation that an upgrade built. Every pack that it names is carried.
    fn open_new(gen: &Path) -> Result<Source> {
        let mut new = Source::open(gen, SCHEMA_VERSION)?;
        (new.carried, new.unpacked) = carried_packs(&new.fields, &new.spans, &new.packs, true)?;
        new.carry = std::sync::Arc::new(new.carried.iter().map(|n| n.id).collect());
        (new.unpack, new.previews) = (new.unpacked > 0, false);
        Ok(new)
    }

    /// What the summary of a trace keeps of its input and of its output, and the span that gave each. For the kept
    /// texts of a carried span (`part`). None: the source has no summary to trust for it (it stopped between its two
    /// commits, or the trace has none).
    fn summary_texts(&self, trace_id: &str) -> Result<Option<[Option<Kept>; 2]>> {
        if self.apart.is_some() {
            return Ok(None);
        }
        let fs = &self.fields;
        let q = TermQuery::new(Term::from_field_text(fs.tr_id, trace_id), IndexRecordOption::Basic);
        let Some(addr) = self.traces.search(&q, &DocSetCollector)?.into_iter().min() else { return Ok(None) };
        let d: TantivyDocument = self.traces.doc(addr)?;
        let mut root: Option<String> = None;
        let mut out: [Option<Kept>; 2] = [None, None];
        for (which, out) in out.iter_mut().enumerate() {
            let Some(text) = d.get_first(fs.tr_texts[which]).and_then(|v| v.as_str()) else { continue };
            let from = match d.get_first(fs.tr_from[which]).and_then(|v| v.as_str()) {
                Some(id) => id.to_string(),
                // Not named: the root span.
                None => {
                    if root.is_none() {
                        let col = self.traces.segment_reader(addr.segment_ord).fast_fields().str(f::TR_ROOT_SPAN_ID)?;
                        root = Some(col.map(|c| super::column_text(&c, addr.doc_id)).transpose()?.flatten().unwrap_or_default());
                    }
                    root.clone().unwrap_or_default()
                }
            };
            let copies = self.spans.search(&OneSpan::new([fs.trace_id, fs.span_id], trace_id, &from), &DocSetCollector)?.len() > 1;
            *out = Some(Kept { span_id: from, text: text.into(), copies });
        }
        Ok(Some(out))
    }

    /// The commit record of the traces index says what its last commit was (`Writer::repair` reads the same).
    fn apart(fields: &Fields, traces: &Searcher) -> Result<Apart> {
        let q = TermQuery::new(Term::from_field_u64(fields.doc_type, DOC_COMMIT), IndexRecordOption::Basic);
        let (mut score_keys, mut old_scores) = (std::collections::HashSet::new(), Vec::new());
        for addr in traces.search(&q, &DocSetCollector)? {
            let doc: TantivyDocument = traces.doc(addr)?;
            let Some(text) = doc.get_first(fields.cm_undo).and_then(|v| v.as_str()) else { continue };
            let undo: Undo = serde_json::from_str(text).map_err(|e| refuse(format!("the last commit record cannot be read: {e}")))?;
            if let Some(cutoff) = undo.drop_before {
                return Ok(Apart::Drop(cutoff));
            }
            if undo.delete {
                let mut live = NumSet::default();
                for seg in traces.segment_readers() {
                    let num = seg.fast_fields().u64(f::TRACE_NUM)?;
                    for doc in 0..seg.max_doc() {
                        if let Some(n) = num.first(doc).filter(|_| !seg.is_deleted(doc)) {
                            live.insert(n);
                        }
                    }
                }
                return Ok(Apart::Delete(std::sync::Arc::new(live)));
            }
            score_keys.extend(undo.score_keys);
            old_scores.extend(undo.old_scores);
        }
        Ok(Apart::Plain { score_keys, old_scores })
    }

    /// The commit number that the new generation gets: the number that a repair of the source would leave. A plain
    /// commit is taken back to the number of the span index; a drop or a delete is finished at the number of the
    /// traces index.
    fn base_seq(&self) -> u64 {
        match &self.apart {
            Some(Apart::Drop(_) | Apart::Delete(_)) => self.trace_seq,
            _ => self.span_seq,
        }
    }

    fn kind(&self) -> Option<String> {
        self.apart.as_ref().map(|a| match a {
            Apart::Plain { .. } => "plain".to_string(),
            Apart::Drop(_) => "drop".to_string(),
            Apart::Delete(_) => "delete".to_string(),
        })
    }

    fn of_type(&self, t: u64) -> Box<dyn Query> {
        Box::new(TermQuery::new(Term::from_field_u64(self.fields.doc_type, t), IndexRecordOption::Basic))
    }

    /// The live spans, as a repair would leave them.
    fn span_query(&self) -> Box<dyn Query> {
        let all = self.of_type(DOC_SPAN);
        match &self.apart {
            Some(Apart::Drop(cutoff)) => Box::new(BooleanQuery::intersection(vec![all, time_range(self.fields.started_at, Some(*cutoff), None).expect("a range with a start")])),
            // `finish_delete` deletes the spans with a trace number that is not in the set: the rest stays.
            Some(Apart::Delete(live)) => Box::new(BooleanQuery::new(vec![(Occur::Must, all), (Occur::MustNot, Box::new(ByNum::new(live.clone(), false)))])),
            _ => all,
        }
    }

    /// The spans and the scores of both indexes: what a walk reads (about: a source between its two commits).
    fn rows(&self) -> Result<u64> {
        Ok(self.spans.num_docs() + self.traces.search(&*self.of_type(DOC_SCORE), &Count)? as u64)
    }

    fn index_of_traces(&self) -> &Index {
        &self.tindex
    }

    fn trace_count(&self) -> Result<u64> {
        Ok(self.traces.search(&*self.of_type(DOC_TRACE), &Count)? as u64)
    }

    /// Every live span (by start) and every score of the store, in parts, with the sums of their lines. `make` gets
    /// each part on one of several threads, and `take` what it made, on the thread of the caller and in the order of
    /// the walk. A span is read with the read path of `Export`: a text with a pointer comes back whole, and the costs
    /// are the stored whole nano-dollars.
    fn walk<T: Send>(&self, w: &Workers, progress: &UpgradeProgress, make: impl Fn(Part) -> Result<T> + Sync, mut take: impl FnMut(T) -> Result<()>) -> Result<Sums> {
        let mut sums = Sums::default();
        let mut took = |(made, part): (T, Sums)| {
            progress.go_on()?;
            take(made)?;
            progress.add(part.spans + part.scores);
            sums.and(part);
            Ok(())
        };
        let spans = match self.packs.is_empty() {
            true => Export::spans_of(&self.spans, &*self.span_query(), self.fields)?,
            false => Export::carrying(&self.spans, self.packs.clone(), self.carry.clone(), &*self.span_query(), self.fields)?,
        };
        let exports = [spans, Export::scores_of(&self.traces, &*self.of_type(DOC_SCORE), self.fields)?];
        for mut export in exports {
            let part = |rows: Vec<(Entry, String)>| -> Result<(T, Sums)> {
                let (part, sums) = self.part(rows)?;
                Ok((make(part)?, sums))
            };
            let small = testing::UPGRADE_PART_ROWS.get();
            if w.threads <= 1 {
                while let Some(mut rows) = export.entries()? {
                    // (The test switch: the rows of a chunk in several parts.)
                    while small > 0 && rows.len() > small {
                        let rest = rows.split_off(small);
                        took(part(rows)?)?;
                        rows = rest;
                    }
                    took(part(rows)?)?;
                }
                continue;
            }
            // Lines and rows read so far: they say how many rows hold about `PART_LINES`. The first ones are a guess.
            let (lines, read) = (AtomicU64::new(PART_LINES), AtomicU64::new(512));
            let next = || -> Result<Option<(Rows, u64)>> {
                progress.go_on()?;
                let one = (lines.load(Relaxed) / read.load(Relaxed).max(1)).max(1);
                let most = if small > 0 { small } else { (PART_LINES / one).clamp(1, 16_384) as usize };
                Ok(export.rows(most)?.map(|rows| {
                    let bytes = (rows.len() as u64 * one).min(PART_LINES) * PART_COST;
                    (rows, bytes)
                }))
            };
            let work = |mut rows: Rows, out: &Out<'_, Result<(T, Sums)>>| {
                // The item holds the memory of one part. A part that is larger (a huge text) asks for the rest.
                let mut first = true;
                loop {
                    let (entries, bytes) = match rows.part() {
                        Ok(Some(p)) => p,
                        Ok(None) => return,
                        Err(e) => return out.put(Err(e)),
                    };
                    lines.fetch_add(bytes as u64, Relaxed);
                    read.fetch_add(entries.len() as u64, Relaxed);
                    let more = (bytes as u64).saturating_sub(if first { PART_LINES } else { 0 }) * PART_COST;
                    if more > 0 {
                        out.room(more);
                    }
                    first = false;
                    let made = part(entries);
                    let bad = made.is_err();
                    out.put(made);
                    if bad {
                        return;
                    }
                }
            };
            ordered(w.threads, w.memory, next, work, |made| took(made?))?;
        }
        if let Some(Apart::Plain { old_scores, .. }) = &self.apart {
            let mut part = Sums::default();
            for score in old_scores {
                (part.scores, part.score_sum) = (part.scores + 1, part.score_sum.wrapping_add(hash(&crate::export::score_line(score)?)));
            }
            took((make(Part::Scores(old_scores.clone()))?, part))?;
        }
        Ok(sums)
    }

    /// Rows of one export as a part of the walk, with the sums of their lines.
    fn part(&self, rows: Vec<(Entry, String)>) -> Result<(Part, Sums)> {
        let mut sums = Sums::default();
        let (mut spans, mut scores) = (Vec::new(), Vec::new());
        // For the carried spans of this part: the kept texts of the summary of each trace, and the frames of the
        // previews that only a pack can give.
        let mut summaries: std::collections::HashMap<String, Option<[Option<Kept>; 2]>> = std::collections::HashMap::new();
        let mut frames = packs::Frames::new(packs::CALL_FRAMES);
        for (entry, line) in rows {
            match entry {
                Entry::Span(span) => {
                    (sums.spans, sums.span_sum) = (sums.spans + 1, sums.span_sum.wrapping_add(hash(&line)));
                    spans.push((*span, None));
                }
                Entry::Carried(span, mut carried) => {
                    (sums.spans, sums.span_sum) = (sums.spans + 1, sums.span_sum.wrapping_add(hash(&line)));
                    if self.previews {
                        testing::UPGRADE_PACKS[3].fetch_add(1, Relaxed);
                    }
                    if self.previews && carried.has.contains(&true) {
                        if !summaries.contains_key(&span.trace_id) {
                            summaries.insert(span.trace_id.clone(), self.summary_texts(&span.trace_id)?);
                        }
                        // A preview of a span id with several live copies: the input can be of one copy and the output
                        // of another, and copies with the same facts are chosen by the PAIR of their texts. So each
                        // carried copy of that id needs its own two texts.
                        let of = summaries[&span.trace_id].as_ref().filter(|of| !of.iter().flatten().any(|k| k.copies && k.span_id == span.span_id));
                        carried.kept = match of {
                            // The summary of the source names the span of each preview and has its text. A span
                            // that gave none keeps none: the new summary takes the same span, by the same rule.
                            Some(of) => {
                                let kept: [Box<str>; 2] = std::array::from_fn(|i| match &of[i] {
                                    Some(k) if carried.has[i] && k.span_id == span.span_id => k.text.clone(),
                                    _ => "".into(),
                                });
                                kept.iter().any(|t| !t.is_empty()).then_some(kept)
                            }
                            // No summary to trust, or several copies: the first characters of the row, from its pack.
                            None => {
                                testing::UPGRADE_PACKS[4].fetch_add(1, Relaxed);
                                Some(self.packs.texts(carried.pack, carried.row, Some(crate::trace::KEPT_PREVIEW_CHARS), &mut frames)?.map(String::into_boxed_str))
                            }
                        };
                    }
                    spans.push((*span, Some(carried)));
                }
                Entry::Score(score) => {
                    if let Some(Apart::Plain { score_keys, .. }) = &self.apart {
                        // A score that the commit wrote which is taken back.
                        if self.fields.score_key(&score).value().as_str().is_some_and(|k| score_keys.contains(k)) {
                            continue;
                        }
                    }
                    (sums.scores, sums.score_sum) = (sums.scores + 1, sums.score_sum.wrapping_add(hash(&line)));
                    scores.push(*score);
                }
            }
        }
        // An export has rows of one kind.
        Ok((if spans.is_empty() { Part::Scores(scores) } else { Part::Spans(spans) }, sums))
    }

    /// Tantivy's checksum of every file that the two `meta.json` name (and that Tantivy manages), the question of
    /// `Index::validate_checksum` (`packed::sum_ok`), on `threads` threads: the largest files first.
    /// `live`: the folder of the files. `part`: which part of the upgrade this is (`UpgradeProgress::part`).
    fn checksums(&self, live: &Path, what: &str, threads: usize, progress: &UpgradeProgress, part: (u32, [u32; 2])) -> Result<()> {
        let mut files: Vec<(u64, usize, PathBuf)> = Vec::new();
        let indexes = [&self.index, &self.tindex];
        // The files as they are, with the footer that the folder of Tantivy does not show.
        let cache = PackedCache::new(0);
        let dirs = [live.to_path_buf(), live.join(TRACES_DIR)];
        let [spans, traces] = &dirs;
        let dirs = [Packed::new(IndexDir::open(spans).map_err(tantivy::TantivyError::from)?, &cache), Packed::new(IndexDir::open(traces).map_err(tantivy::TantivyError::from)?, &cache)];
        for (i, index) in indexes.iter().enumerate() {
            let managed = index.directory().list_managed_files();
            for file in live_files(&index.load_metas()?) {
                if managed.contains(&file) {
                    let size = dirs[i].open_read(&file).map_or(0, |f| f.len() as u64);
                    files.push((size, i, file));
                }
            }
        }
        files.sort_by(|a, b| b.cmp(a));
        progress.part(part.0, part.1, files.iter().map(|f| f.0).sum());
        let at = std::sync::atomic::AtomicUsize::new(0);
        let look = || -> Result<Vec<(usize, &Path)>> {
            let mut bad = Vec::new();
            while let Some((_, i, file)) = files.get(at.fetch_add(1, Relaxed)) {
                let whole = crate::packed::sum_ok(&dirs[*i], file, &mut |n| {
                    progress.add(n);
                    progress.go_on()
                })?;
                if !whole {
                    bad.push((*i, file.as_path()));
                }
            }
            Ok(bad)
        };
        let mut bad = Vec::new();
        std::thread::scope(|s| -> Result<()> {
            // A thread that the system does not give is work for the others.
            let others: Vec<_> = (1..threads.min(files.len())).map_while(|_| std::thread::Builder::new().name("magpie-checksum".into()).spawn_scoped(s, look).ok()).collect();
            bad.extend(look()?);
            for t in others {
                bad.extend(t.join().map_err(|_| refuse(format!("{what}: a thread that read a file of the store panicked")))??);
            }
            Ok(())
        })?;
        if let Some((i, file)) = bad.iter().min() {
            let (sub, name) = [("", "the span index"), (TRACES_DIR, "the traces index")][*i];
            let n = bad.iter().filter(|b| b.0 == *i).count();
            return Err(refuse(format!("{what}: the checksum of {} is wrong ({n} files of {name} damaged): the files of the store are damaged. Nothing was changed", Path::new(sub).join(file).display())));
        }
        Ok(())
    }

    /// The count of the summaries of the traces, and a sum over (trace id, kept input, kept output) of each: what
    /// `verify` compares when the kept texts of carried spans came from the summaries of the source.
    fn preview_sum(&self) -> Result<(u64, u128)> {
        let fs = &self.fields;
        let (mut n, mut sum) = (0u64, 0u128);
        for seg in self.traces.segment_readers() {
            let kind = seg.fast_fields().u64(f::DOC_TYPE)?;
            let store = seg.get_store_reader(1)?;
            for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                if kind.first(doc) != Some(DOC_TRACE) {
                    continue;
                }
                let d: TantivyDocument = store.get(doc)?;
                let text = |field| d.get_first(field).and_then(|v| v.as_str()).unwrap_or("");
                let line = format!("{}\u{1f}{}\u{1f}{}", text(fs.trace_id), text(fs.tr_texts[0]), text(fs.tr_texts[1]));
                (n, sum) = (n + 1, sum.wrapping_add(hash(&line)));
            }
        }
        Ok((n, sum))
    }

    /// Bytes of the files that the two `meta.json` name, and of the two `meta.json`.
    fn bytes(&self, live: &Path) -> Result<u64> {
        let mut n = 0;
        for (index, dir) in [(&self.index, live.to_path_buf()), (&self.tindex, live.join(TRACES_DIR))] {
            n += fs::metadata(dir.join("meta.json"))?.len();
            for file in live_files(&index.load_metas()?) {
                n += fs::metadata(dir.join(file))?.len();
            }
        }
        Ok(n)
    }
}

/// `packs/` in the store folder is a part of the old copy of a store in the root layout: it holds the texts of the
/// packed spans, and a finalize and a purge must remove it. Only a build with packs has the folder; a build with
/// none passed over a folder of that name.
const OLD_PACKS: bool = true;

/// The old copy of a store with a live generation: what `undo` goes back to and `finalize` removes (B10). The
/// files of the store folder itself (a store that was in the root layout), and every generation folder below the
/// live one.
struct OldCopy {
    /// The files and folders of a store in the store folder itself; `meta.json` of the span index is the first.
    root: Vec<PathBuf>,
    /// Generation folders below the live one.
    gens: Vec<PathBuf>,
}

impl OldCopy {
    fn of(root: &Path, live: &Path) -> Result<OldCopy> {
        let mut old = OldCopy { root: Vec::new(), gens: Vec::new() };
        if live == root {
            return Ok(old);
        }
        let live_gen = crate::upgrade::generation(root, live);
        for e in fs::read_dir(root)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type()?.is_dir();
            if let Some(g) = door::gen_number(&name).filter(|_| is_dir) {
                if g < live_gen {
                    old.gens.push(e.path());
                }
            } else if is_dir && [TRACES_DIR, "wal", wal::SPOOL_DIR, packs::DIR].contains(&name.as_str()) && (name != packs::DIR || OLD_PACKS) {
                old.root.push(e.path());
            } else if !is_dir && store_file(&name) {
                old.root.push(e.path());
            }
        }
        // `meta.json` of the span index first: with it gone, the old copy is not a store any more.
        old.root.sort_by_key(|p| (p.file_name().is_none_or(|n| n != "meta.json"), p.clone()));
        old.gens.sort();
        Ok(old)
    }

    fn is_empty(&self) -> bool {
        self.root.is_empty() && self.gens.is_empty()
    }

    fn bytes(&self) -> u64 {
        self.root.iter().chain(&self.gens).map(|p| tree_bytes(p)).sum()
    }
}

/// The folder of the old copy that the upgrade which made the live generation kept, when that copy is still a store
/// (`undo` can go back to it). None: there is none, or a finalize began to remove it (it removes `meta.json` first).
fn whole_old_copy(root: &Path, live: &Path) -> Option<PathBuf> {
    let state: State = serde_json::from_slice(&fs::read(live.join(STATE)).ok()?).ok()?;
    let live_gen = crate::upgrade::generation(root, live);
    if state.generation != live_gen || state.from_generation >= live_gen {
        return None;
    }
    let old = old_folder(root, &state);
    old.join("meta.json").exists().then_some(old)
}

/// The live folder of the store before the upgrade that wrote `state`.
fn old_folder(root: &Path, state: &State) -> PathBuf {
    match state.from_generation {
        1 => root.to_path_buf(),
        g => root.join(door::gen_name(g)),
    }
}

/// Is this name in a store folder a file of the store's own live files (the root layout)? The two files of Tantivy
/// and their temporary files, Tantivy's two lock files, a segment file (32 hex digits and a dot). Not the record,
/// the writer lock, a mark, or a file that the store did not make.
fn store_file(name: &str) -> bool {
    let segment = name.len() > 33 && name.as_bytes()[32] == b'.' && name[..32].bytes().all(|b| b.is_ascii_hexdigit());
    let tmp = name.ends_with(".tmp") && (name.starts_with(".meta.json.") || name.starts_with(".managed.json."));
    segment || tmp || ["meta.json", ".managed.json", ".tantivy-writer.lock", ".tantivy-meta.lock"].contains(&name) || (testing::GEN_LAYOUT_SWITCH && name == testing::DECOY_MARK)
}

fn tree_bytes(path: &Path) -> u64 {
    let Ok(m) = fs::symlink_metadata(path) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    fs::read_dir(path).map_or(0, |list| list.filter_map(|e| e.ok()).map(|e| tree_bytes(&e.path())).sum())
}

/// The store folder under its writer lock, after the door: the live folder, and the format number of the store
/// (this build's, or the number of an older store that this build upgrades).
fn enter(root: &Path) -> Result<(WriterLock, PathBuf, u32)> {
    crate::json::check_build()?;
    if !root.is_dir() {
        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
    }
    door::not_a_generation(root)?;
    let lock = WriterLock::acquire(root)?;
    let (live, number) = door::look_source(root)?;
    wal::refuse_damaged(&live)?;
    Ok((lock, live, number))
}

/// What a rebuild needs on the volume of the store, what the volume has free, and the reserve of the store (in
/// the need), in bytes. None: the volume gives no numbers.
fn room_numbers(root: &Path, source_bytes: u64, tail_bytes: u64, min_free: Option<u64>) -> Option<(u64, u64, u64)> {
    room_numbers_of(Kind::Rebuild, root, source_bytes, tail_bytes, min_free)
}

/// What a relink writes itself: two `meta.json`, two lists of managed files, the file of the upgrade. Its other
/// files are hard links. (Where the volume makes no link they are copies, and `relink` asks for their room.)
const RELINK_ROOM: u64 = 1 << 20;

/// `room_numbers` for an upgrade of this kind (B15).
fn room_numbers_of(kind: Kind, root: &Path, source_bytes: u64, tail_bytes: u64, min_free: Option<u64>) -> Option<(u64, u64, u64)> {
    let (free, total) = crate::space::volume(root).ok()?;
    let free = testing::FREE_BYTES.get().unwrap_or(free);
    let reserve = min_free.unwrap_or_else(|| crate::space::default_reserve(total));
    let build = match kind {
        Kind::Rebuild => source_bytes.saturating_mul(BUILD_ROOM),
        Kind::Relink => RELINK_ROOM,
    };
    let need = build.saturating_add(tail_bytes.saturating_mul(crate::space::COMMIT_ROOM)).saturating_add(reserve);
    Some((need, free, reserve))
}

/// The room check of a rebuild (B15), on the volume of the store: the live files of the source times `BUILD_ROOM`,
/// the tail times `COMMIT_ROOM` (the commit of its replay), and the reserve of the store. A volume that gives no
/// numbers is not looked at.
fn room(kind: Kind, root: &Path, source_bytes: u64, tail_bytes: u64, min_free: Option<u64>) -> Result<()> {
    let Some((need, free, reserve)) = room_numbers_of(kind, root, source_bytes, tail_bytes, min_free) else { return Ok(()) };
    if free < need {
        let mb = |b: u64| b.div_ceil(1 << 20);
        if kind == Kind::Relink {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                format!(
                    "DISK_FULL: the upgrade of {} needs {} MB on the volume of the store (1 MB for its new files, {} times the {} MB of its write log, and the {} MB that the store keeps free), and it has {} MB free. Nothing was changed",
                    root.display(),
                    mb(need),
                    crate::space::COMMIT_ROOM,
                    mb(tail_bytes),
                    mb(reserve),
                    mb(free)
                ),
            )));
        }
        return Err(Error::Io(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            format!(
                "DISK_FULL: the upgrade of {} needs {} MB on the volume of the store ({BUILD_ROOM} times the {} MB of its files, {} times the {} MB of its write log, and the {} MB that the store keeps free), and it has {} MB free. With the old copy kept, the store needs its size twice until the upgrade is finalized. Nothing was changed",
                root.display(),
                mb(need),
                mb(source_bytes),
                crate::space::COMMIT_ROOM,
                mb(tail_bytes),
                mb(reserve),
                mb(free)
            ),
        )));
    }
    Ok(())
}

/// The error of an upgrade that had its room at the start and then no more. (The texts of the store for a full disk are
/// for a server that takes writes: "writes are taken again when there is room".)
fn filled_meanwhile(root: &Path, source_bytes: u64, tail_bytes: u64, min_free: Option<u64>) -> Error {
    let mb = |b: u64| b.div_ceil(1 << 20);
    let now = room_numbers(root, source_bytes, tail_bytes, min_free).map_or_else(String::new, |(need, free, _)| format!(": it needs {} MB free, and {} MB are free now that its new files are removed", mb(need), mb(free)));
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::StorageFull,
        format!("DISK_FULL: the volume of the store ran out of room while the upgrade wrote the new files{now}. It had the room when it began, so another program wrote to this volume at the same time"),
    ))
}

/// Removes a generation folder that never became the store. A folder that cannot be removed is an error that
/// names it (D106): it holds text of the store.
fn remove_build(gen: &Path) -> Result<()> {
    match fs::remove_dir_all(gen) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::Io(std::io::Error::other(format!("{}: this folder of an upgrade that failed cannot be removed ({e}). It holds a copy of spans of the store: remove it", gen.display())))),
        _ => Ok(()),
    }
}

/// `first` with the words of a second error after it. The kind of an `Io` error stays (a full disk stays
/// `StorageFull`); another error becomes an `Io` error with its words.
fn also(first: Error, second: &Error) -> Error {
    let kind = match &first {
        Error::Io(e) => e.kind(),
        _ => std::io::ErrorKind::Other,
    };
    let words = match &first {
        Error::Io(e) => e.to_string(),
        other => other.to_string(),
    };
    Error::Io(std::io::Error::new(kind, format!("{words}. ALSO: {second}")))
}

/// `same`: a store that has this build's format already is rebuilt too (`upgrade::rebuild_same`); without it
/// nothing is done for such a store, and the report says so (`kind` "none").
///
/// The rebuild of the store in `root` to the format of this build, into the next generation folder: states 1 to 6
/// of B4. `opts`: the options of the store (the doc store settings, `min_free_bytes`, the durability of the open
/// that applies the tail). The mask, the price table, the retention and the commit timer of `opts` are not used:
/// an upgrade writes no text that the source does not hold (U5). The old files stay as the old copy, until
/// `finalize` (or `undo`).
///
/// `keep_old` false (`Upgrade::Auto`): the old files are removed right after the publish, and the starts that do not
/// end are counted (`Starts`).
pub(crate) fn rebuild(root: &Path, opts: &Options, same: bool, keep_old: bool, progress: &UpgradeProgress) -> Result<UpgradeReport> {
    let steps = Steps::new();
    let (lock, live, from) = enter(root)?;
    // What an upgrade that did not finish left: under the lock and after the door, as a writer open.
    crate::upgrade::remove_leftovers(root, &live)?;
    if from == SCHEMA_VERSION && !same {
        return Ok(UpgradeReport { from, to: SCHEMA_VERSION, kind: "none".into(), generation: crate::upgrade::generation(root, &live), ..Default::default() });
    }
    let plan = crate::upgrade::plan(from);
    let old = OldCopy::of(root, &live)?;
    if !old.is_empty() {
        let back = match whole_old_copy(root, &live) {
            Some(_) => format!("Finalize that upgrade first (`{}`), or go back to it (`{}`)", crate::upgrade::command("--finalize", root), crate::upgrade::command("--undo", root)),
            None => format!("A finalize began to remove it and did not end: run it again (`{}`)", crate::upgrade::command("--finalize", root)),
        };
        return Err(refuse(format!(
            "{}: the old copy of an earlier upgrade is still there ({} MB): a store keeps one old copy at most. {back}. Nothing was changed",
            root.display(),
            old.bytes().div_ceil(1 << 20)
        )));
    }
    let before = if keep_old { None } else { Starts::count(root, from)? };
    let done = rebuild_now(root, live, from, opts, plan, keep_old, steps, progress);
    match &done {
        Ok(_) => Starts::forget(root),
        // The first step only reads, and what it refuses (no room, a sink that does not fit, a damaged file) is for a
        // person to fix: the next start may try again.
        Err(_) if keep_old || !progress.stopped() && progress.now().is_none_or(|n| n.step < 2) => Starts::put_back(root, before),
        // (A kill and a panic leave the count too.)
        Err(_) => {}
    }
    drop(lock);
    done
}

/// `rebuild` after its questions, under the writer lock that it holds.
#[allow(clippy::too_many_arguments)] // one caller
fn rebuild_now(root: &Path, live: PathBuf, from: u32, opts: &Options, plan: crate::upgrade::Plan, keep_old: bool, mut steps: Steps, progress: &UpgradeProgress) -> Result<UpgradeReport> {
    let from_gen = crate::upgrade::generation(root, &live);
    progress.relink.store(plan.kind == Kind::Relink, Relaxed);
    let gen = root.join(door::gen_name(from_gen + 1));
    let what = root.display().to_string();
    let owner = Owner::of(root);
    // 1. Inspect. Only reads.
    let (source, tail, source_bytes) = steps.run("inspect", || {
        let source = Source::open(&live, from)?;
        // The whole tail, read as an open reads it: a whole record that cannot be read stops the upgrade here.
        let tail = wal::tail(&live, source.base_seq(), opts.strict_log)?;
        let source_bytes = source.bytes(&live)?;
        room(plan.kind, root, source_bytes, tail.bytes, opts.min_free_bytes)?;
        // The log sink of the caller: what the open of the new generation (`recover`) would refuse is refused
        // here, before a byte is written.
        sink_fits(root, &live, opts, &tail, source.base_seq(), plan.queries_change)?;
        // A rebuild reads every file of the source: a damaged one is found before it is read as spans. A relink
        // reads no segment file and changes none: the files are after it what they were before it.
        if plan.kind == Kind::Rebuild {
            source.checksums(&live, &what, Workers::of(opts, &source, true).threads, progress, (1, [0, 100]))?;
        }
        Ok((source, tail, source_bytes))
    })?;
    testing::UPGRADE_PACKS.iter().for_each(|n| n.store(0, Relaxed));
    testing::UPGRADE_PACKS[2].store(source.unpacked, Relaxed);
    let source_packs = source.packs.clone();
    let mut report = UpgradeReport {
        from,
        to: SCHEMA_VERSION,
        kind: plan.kind.name().into(),
        generation: from_gen,
        source_bytes,
        tail_bytes: tail.bytes,
        tail_records: tail.records,
        deletes_by_filter: tail.deletes_by_filter,
        apart: source.kind(),
        ..Default::default()
    };

    // 2. Prepare. The folder is new: the leftover rule ran above.
    steps.run("prepare", || {
        room(plan.kind, root, source_bytes, tail.bytes, opts.min_free_bytes)?;
        fs::create_dir(&gen)?;
        flush(root)
    })?;

    // 3 to 5, and the first steps of publish: a failure removes the new folder, and the store is the source.
    let built = (|| -> Result<State> {
        // The packs first (docs/pack-design.md section 10): a hard link of each file in the new folder, or a copy.
        // Only a source with packs has the step.
        if !source.carried.is_empty() {
            steps.run("carry-packs", || carry_packs(root, &live, &gen, &source, source_bytes, tail.bytes, opts))?;
        }
        match plan.kind {
            Kind::Rebuild => {
                let sums = steps.run("build", || build(root, &gen, &source, opts, progress))?;
                (report.spans, report.scores) = (sums.spans, sums.scores);
                report.traces = steps.run("verify", || verify(&gen, &source, &sums, opts, progress))?;
            }
            Kind::Relink => {
                steps.run("link", || {
                    progress.part(2, [0, 100], 1);
                    relink(root, &live, &gen, &source, tail.bytes, opts, progress)?;
                    progress.add(1);
                    Ok(())
                })?;
                (report.spans, report.scores, report.traces) = steps.run("verify", || {
                    progress.go_on()?;
                    progress.part(3, [0, 100], 1);
                    verify_links(&live, &gen, &source)
                })?;
            }
        }
        progress.go_on()?;
        progress.part(4, [0, 100], 1);
        if plan.queries_change {
            // The step changes what a query means: no delete of the tail is run from its old record (B7).
            report.deletes_not_run = steps.run("write-tail-again", || {
                let (not_run, file) = wal::rewrite_tail(&live, source.base_seq(), opts.strict_log, &gen)?;
                if let Some(file) = file {
                    flush(&file)?;
                }
                Ok(not_run)
            })?;
        } else {
            steps.run("copy-tail", || copy_tail(&tail.files, &gen))?;
        }
        steps.run("recover", || {
            let opts = Options { read_only: false, retention: None, commit_interval: None, mask: None, prices: None, pieces: source.next_piece > 0, ..opts.clone() };
            Store::open_in(root, &gen, opts, None)?.close()
        })?;
        let seq = commit_seq(&fs::read(gen.join("meta.json"))?, &what)?.ok_or_else(|| refuse(format!("{}: the new generation has no commit", gen.display())))?;
        let state = State { from_compat: from, to_compat: SCHEMA_VERSION, from_generation: from_gen, generation: from_gen + 1, last_record: seq + wal::records_after(&gen, seq)?, published_at_ms: now_ms(), keep_old };
        progress.go_on()?;
        progress.part(5, [0, 100], 1);
        // Publish, steps 1 to 4 (B4). The files that the upgrade wrote itself: the copies of the tail were flushed
        // at their copy; the files of an index commit are flushed by the commit.
        steps.run("publish-flush-files", || {
            let mut file = File::create(gen.join(STATE))?;
            file.write_all(&serde_json::to_vec(&state).map_err(std::io::Error::other)?)?;
            owner.gets(&gen);
            owner.gets(&root.join(super::WRITER_LOCK));
            flushed(&file, &gen.join(STATE))
        })?;
        steps.run("publish-flush-traces-folder", || flush(&gen.join(TRACES_DIR)))?;
        steps.run("publish-flush-log-folder", || flush(&gen.join("wal")))?;
        steps.run("publish-flush-generation-folder", || flush(&gen))?;
        steps.run("publish-flush-store-folder", || flush(root))?;
        steps.run("publish-write-temporary-record", || {
            let mut file = File::create(root.join(door::RECORD_TMP_NAME))?;
            file.write_all(&door::record_of(Some(from_gen + 1)))?;
            owner.gets(&root.join(door::RECORD_TMP_NAME));
            flushed(&file, &root.join(door::RECORD_TMP_NAME))
        })?;
        Ok(state)
    })();
    drop(source);
    testing::UPGRADE_PACKS[5].store(source_packs.counts[1].load(Relaxed), Relaxed);
    testing::UPGRADE_PACKS[6].store(source_packs.counts[0].load(Relaxed), Relaxed);
    drop(source_packs);
    let state = match built {
        Ok(state) => state,
        Err(e) => {
            let _ = fs::remove_file(root.join(door::RECORD_TMP_NAME));
            let cleaned = remove_build(&gen);
            // (The refusal of `carry_packs` says itself what lacks: nobody else filled the volume.)
            let e = if crate::space::disk_full(&e) && !e.to_string().contains(NO_LINKS) && plan.kind == Kind::Rebuild { filled_meanwhile(root, source_bytes, tail.bytes, opts.min_free_bytes) } else { e };
            // The cause stays the error of the call: a clean-up that fails too is added to it, never in its place.
            return Err(match cleaned {
                Ok(()) => e,
                Err(clean) => also(e, &clean),
            });
        }
    };
    // Publish, steps 5 to 7. An error here is reported and nothing is removed: both generations are whole, and
    // the next open takes the one that the record on the drive names.
    steps.run("publish-rename-record", || Ok(fs::rename(root.join(door::RECORD_TMP_NAME), root.join(door::RECORD))?))?;
    steps.run("publish-flush-store-folder-again", || flush(root))?;
    report.generation = state.generation;
    report.wal_seq = state.last_record;
    report.old_copy_bytes = OldCopy::of(root, &gen)?.bytes();
    if !keep_old {
        // The upgrade of an open: no old copy. (A stop from here on: `finish_auto` of the next open for writing.)
        Starts::forget(root);
        remove_old(root, &gen, &mut steps)?;
        report.old_copy_bytes = 0;
    }
    report.steps = steps.names;
    Ok(report)
}

/// Every open for writing of a store in a generation folder, under the writer lock of the store: the old files that
/// an upgrade of an open (`Upgrade::Auto`) left when it stopped before it removed them all go now, whatever this open
/// says about upgrades (a server opens the stores of its tenants with `Never`, and upgrades them itself). The old
/// copy that a person keeps (the command; `keep_old`) stays.
pub(super) fn finish_auto(root: &Path, live: &Path) -> Result<()> {
    if live == root || OldCopy::of(root, live)?.is_empty() {
        return Ok(());
    }
    let auto = fs::read(live.join(STATE)).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok()).is_some_and(|s| !s.keep_old);
    if auto {
        remove_old(root, live, &mut Steps::new())?;
        Starts::forget(root);
    }
    Ok(())
}

/// Words of the error of `carry_packs` when the volume has no room for copies of the packs.
const NO_LINKS: &str = "the volume makes no hard link";

/// The packs of the source in `gen/packs/`, before the build store opens there (docs/pack-design.md section 10): a
/// HARD LINK of each carried file, or a copy where the volume makes no link. A pack file never changes, so the two
/// folders can share its bytes: each has a name of its own, and removing one leaves the other (the undo, the
/// finalize, a purge). A copy is flushed; then the folder.
fn carry_packs(root: &Path, live: &Path, gen: &Path, source: &Source, source_bytes: u64, tail_bytes: u64, opts: &Options) -> Result<()> {
    let (from, to) = (live.join(packs::DIR), gen.join(packs::DIR));
    fs::create_dir(&to)?;
    let no_links = testing::UPGRADE_NO_LINKS.load(Relaxed);
    let mut asked = false;
    for (i, n) in source.carried.iter().enumerate() {
        n.check()?;
        let (a, b) = (from.join(&n.file), to.join(&n.file));
        if !no_links && fs::hard_link(&a, &b).is_ok() {
            testing::UPGRADE_PACKS[0].fetch_add(1, Relaxed);
        } else {
            // Copies need the room of the files: asked once, for this file and all after it.
            if !std::mem::replace(&mut asked, true) {
                let left: u64 = source.carried[i..].iter().map(|n| n.len).sum();
                if let Some((need, free, _)) = room_numbers(root, source_bytes, tail_bytes, opts.min_free_bytes) {
                    if free < need.saturating_add(left) {
                        let mb = |b: u64| b.div_ceil(1 << 20);
                        return Err(Error::Io(std::io::Error::new(
                            std::io::ErrorKind::StorageFull,
                            format!("DISK_FULL: the upgrade of {} must copy {} MB of pack files ({NO_LINKS}), and needs {} MB free with them: {} MB are free. Nothing was changed", root.display(), mb(left), mb(need.saturating_add(left)), mb(free)),
                        )));
                    }
                }
            }
            let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&b)?;
            std::io::copy(&mut File::open(&a)?, &mut out)?;
            flushed(&out, &b)?;
            testing::UPGRADE_PACKS[1].fetch_add(1, Relaxed);
        }
        let len = fs::metadata(&b)?.len();
        if len != n.len {
            return Err(refuse(format!("{}: the pack file has {len} bytes in the new folder, and the commit names a file of {} bytes. Nothing was changed", b.display(), n.len)));
        }
    }
    flush(&to)
}

/// State 3: every live span and score of the source into a store on `gen`.
fn build(root: &Path, gen: &Path, source: &Source, opts: &Options, progress: &UpgradeProgress) -> Result<Sums> {
    let build = Options {
        durability: Durability::None,
        commit_interval: None,
        // One indexing thread of Tantivy: the spans of a trace stay together (D4, D53). (A large store is built with
        // groups, several segments side by side, each of one stretch of the walk: bulk.rs. They do not change this.)
        indexing_threads: 1,
        read_only: false,
        retention: None,
        on_retention_drop: None,
        on_pack_error: None,
        prices: None,
        mask: None,
        // No log sink (ANU-122) and no strict log: the build store has no write log, and what it writes are not
        // new records. The sink of the caller is the sink of the open that applies the tail (`recover`): that
        // open gives it every record of the copied log files that it lacks, as every open of the store does.
        log_sink: None,
        strict_log: false,
        // The new store has pieces when the SOURCE has them, whatever the caller says: an upgrade does not change
        // what a store is.
        pieces: source.next_piece > 0,
        ..opts.clone()
    };
    // Every commit of the build store holds the commit number of the source.
    // A source that ever had a pack: the new store names the carried ones, and goes on with the id of the next pack
    // (an id is never used twice, also when no pack is carried).
    let store = match source.next_pack {
        0 => Store::open_in(root, gen, build.clone(), Some(source.base_seq()))?,
        next => Store::open_carrying(root, gen, build.clone(), Some(source.base_seq()), (source.carried.clone(), next))?,
    };
    let change = AtomicU8::new(testing::UPGRADE_CHANGE.get());
    progress.part(2, [0, 100], source.rows()?);
    let sums = source.walk(
        &Workers::of(&build, source, false),
        progress,
        |part| match part {
            Part::Spans(mut spans) => {
                // The test switch: a span that is not the span of the source goes into the new generation.
                for (s, _) in spans.iter_mut().filter(|s| s.1.is_none()) {
                    match change.load(Relaxed) {
                        1 if change.swap(0, Relaxed) == 1 => s.output.push('!'),
                        2 if s.trace_id == "t0000" && s.span_id == "s1" => s.output.push('!'),
                        _ => {}
                    }
                }
                // (The test switch for a carried span: it names the row after its own.)
                if testing::UPGRADE_CHANGE.get() == 3 {
                    if let Some(c) = spans.iter_mut().find_map(|s| s.1.as_mut()) {
                        if change.swap(0, Relaxed) == 3 {
                            c.row += 1;
                        }
                    }
                }
                // (And one that goes over with another kept output than the source has.)
                if testing::UPGRADE_CHANGE.get() == 4 {
                    if let Some(k) = spans.iter_mut().find_map(|s| s.1.as_mut()?.kept.as_mut().filter(|k| !k[1].is_empty())) {
                        if change.swap(0, Relaxed) == 4 {
                            k[1] = format!("!{}", k[1]).into();
                        }
                    }
                }
                store.prepare_carry(spans)
            }
            Part::Scores(scores) => store.prepare_replay_scores(scores),
        },
        |batch| batch.map_or(Ok(()), |b| store.put(b).map(drop)),
    )?;
    store.close()?;
    // `Wal::open` made an empty current file: no file is in `wal/` of the new generation before the tail is copied.
    for dir in [gen.join("wal"), gen.join(wal::SPOOL_DIR)] {
        match fs::read_dir(&dir) {
            Ok(list) => {
                for e in list {
                    fs::remove_file(e?.path())?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(sums)
}

/// The bytes of the files that the last commit of this index names: what a relink copies on a volume with no hard link.
fn files_bytes(index: &Index, dir: &Path) -> Result<u64> {
    live_files(&index.load_metas()?).iter().map(|f| Ok(fs::metadata(dir.join(f))?.len())).sum()
}

/// State 3 of a RELINK (B6): every file that the two `meta.json` of the source name gets a second name in the new
/// generation, a hard link (a copy, flushed, where the volume makes none), and each index gets a `meta.json` with
/// the schema of this build, the number of this build in its payload, and the segments, the opstamp and the settings
/// of the source. No byte of a segment is read or written. A source that stopped between its two commits stays so:
/// the open of `recover` repairs it, as an open of the source would.
///
/// It refuses a source whose schema is not the start of the schema of this build, field for field (C5): then a
/// field of a segment would be read under another number.
fn relink(root: &Path, live: &Path, gen: &Path, source: &Source, tail_bytes: u64, opts: &Options, progress: &UpgradeProgress) -> Result<()> {
    let ours = serde_json::to_value(schema()).map_err(std::io::Error::other)?;
    let ours = ours.as_array().ok_or_else(|| refuse("the schema of this build is not a list of fields".to_string()))?;
    let no_links = testing::UPGRADE_NO_LINKS.load(Relaxed);
    let mut asked = false;
    for (index, sub) in [(&source.index, ""), (&source.tindex, TRACES_DIR)] {
        let (from, to) = (live.join(sub), gen.join(sub));
        if !sub.is_empty() {
            fs::create_dir(&to)?;
        }
        let mut meta = index.load_metas()?;
        let theirs = serde_json::to_value(&meta.schema).map_err(std::io::Error::other)?;
        let theirs = theirs.as_array().ok_or_else(|| refuse(format!("{}: its schema is not a list of fields", from.display())))?;
        if theirs.len() > ours.len() || theirs[..] != ours[..theirs.len()] || ours[theirs.len()..].iter().any(|f| f["options"]["fieldnorms"] != false || f["options"]["indexed"] != false) {
            return Err(refuse(format!(
                "{}: the schema of the store is not the start of the schema of this build: its files cannot be taken as they are. Nothing was changed",
                from.display()
            )));
        }
        let files = live_files(&meta);
        for (i, name) in files.iter().enumerate() {
            progress.go_on()?;
            let (a, b) = (from.join(name), to.join(name));
            if no_links || fs::hard_link(&a, &b).is_err() {
                // Copies need the room of the files: asked once, for this file and all after it of this index.
                if !std::mem::replace(&mut asked, true) {
                    let left: u64 = files[i..].iter().filter_map(|n| fs::metadata(from.join(n)).ok()).map(|m| m.len()).sum::<u64>().saturating_add(if sub.is_empty() { files_bytes(&source.tindex, &live.join(TRACES_DIR))? } else { 0 });
                    if let Some((need, free, _)) = room_numbers_of(Kind::Relink, root, 0, tail_bytes, opts.min_free_bytes) {
                        if free < need.saturating_add(left) {
                            let mb = |b: u64| b.div_ceil(1 << 20);
                            return Err(Error::Io(std::io::Error::new(
                                std::io::ErrorKind::StorageFull,
                                format!("DISK_FULL: the upgrade of {} must copy {} MB of files ({NO_LINKS}), and needs {} MB free with them: {} MB are free. Nothing was changed", root.display(), mb(left), mb(need.saturating_add(left)), mb(free)),
                            )));
                        }
                    }
                }
                let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&b)?;
                std::io::copy(&mut File::open(&a)?, &mut out)?;
                if testing::UPGRADE_LINK_WRONG.load(Relaxed) == 1 && name.extension().is_some_and(|e| e == "store") {
                    use std::io::{Seek, SeekFrom};
                    out.seek(SeekFrom::Start(0))?;
                    out.write_all(b"!")?; // the test switch: one byte of the copy is not the byte of the source
                }
                flushed(&out, &b)?;
                testing::UPGRADE_LINKS[1].fetch_add(1, Relaxed);
            } else {
                testing::UPGRADE_LINKS[0].fetch_add(1, Relaxed);
            }
        }
        // The list of the files that Tantivy may remove when no commit names them any more: the linked ones. With
        // no list they would stay in the folder for ever after their merge.
        let mut managed = serde_json::to_vec(&files).map_err(std::io::Error::other)?;
        managed.push(b'\n');
        let path = to.join(".managed.json");
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        file.write_all(&managed)?;
        flushed(&file, &path)?;
        // `meta.json`, as Tantivy writes it (`save_metas`).
        let what = from.display().to_string();
        let payload = meta.payload.take().ok_or_else(|| refuse(format!("{what}: the store has no commit yet: open it for writing once")))?;
        meta.payload = Some(super::payload_as_this_build(&payload, &what)?);
        meta.schema = schema();
        if testing::UPGRADE_LINK_WRONG.load(Relaxed) == 2 && meta.segments.len() > 1 {
            meta.segments.pop(); // the test switch: a list that is not the list of the source
        }
        let mut bytes = serde_json::to_vec_pretty(&meta).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        let path = to.join("meta.json");
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        file.write_all(&bytes)?;
        flushed(&file, &path)?;
        flush(&to)?;
    }
    Ok(())
}

/// State 4 of a relink: the new generation, opened with the schema of this build, holds the source. Each index is
/// at the commit of the source, with its segments (the id, the documents, the deleted ones), and every file that it
/// names is the file of the source: the same file under a second name, or a copy with the same bytes. Returns the
/// live spans, the scores and the traces that the new generation shows.
fn verify_links(live: &Path, gen: &Path, source: &Source) -> Result<(u64, u64, u64)> {
    let new = Source::open_new(gen)?;
    let what = gen.display().to_string();
    if (new.span_seq, new.trace_seq) != (source.span_seq, source.trace_seq) || new.next_piece != source.next_piece || !new.packs.named().is_empty() || new.next_pack != 0 {
        return Err(refuse(format!("{what}: the new generation is not at the commit of the source ({} and {}, the source {} and {}). The store is the source; nothing of it was changed", new.span_seq, new.trace_seq, source.span_seq, source.trace_seq)));
    }
    for (old, now, sub) in [(&source.index, &new.index, ""), (&source.tindex, new.index_of_traces(), TRACES_DIR)] {
        let (old, now) = (old.load_metas()?, now.load_metas()?);
        let segments = |m: &tantivy::IndexMeta| m.segments.iter().map(|s| (s.id(), s.max_doc(), s.num_deleted_docs(), s.delete_opstamp())).collect::<Vec<_>>();
        if segments(&old) != segments(&now) || old.opstamp != now.opstamp {
            return Err(refuse(format!("{what}: the new generation does not name the segments of the source. The store is the source; nothing of it was changed")));
        }
        for name in live_files(&now) {
            let (a, b) = (live.join(sub).join(&name), gen.join(sub).join(&name));
            if !same_file(&a, &b)? {
                return Err(refuse(format!("{}: this file of the new generation is not the file {} of the source. The store is the source; nothing of it was changed", b.display(), a.display())));
            }
        }
    }
    let (spans, scores, traces) = (new.spans.num_docs(), new.traces.search(&*new.of_type(DOC_SCORE), &Count)? as u64, new.trace_count()?);
    if spans != source.spans.num_docs() || traces != source.trace_count()? || new.traces.num_docs() != source.traces.num_docs() {
        return Err(refuse(format!("{what}: the new generation shows {spans} spans and {traces} traces, the source {} and {}. The store is the source; nothing of it was changed", source.spans.num_docs(), source.trace_count()?)));
    }
    Ok((spans, scores, traces))
}

/// Are the two names one file (a hard link), or two files with the same bytes (a copy)?
fn same_file(a: &Path, b: &Path) -> Result<bool> {
    let (ma, mb) = (fs::metadata(a)?, fs::metadata(b)?);
    if ma.len() != mb.len() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (ma.dev(), ma.ino()) == (mb.dev(), mb.ino()) {
            return Ok(true);
        }
    }
    let (mut fa, mut fb) = (std::io::BufReader::new(File::open(a)?), std::io::BufReader::new(File::open(b)?));
    let (mut xa, mut xb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = std::io::Read::read(&mut fa, &mut xa)?;
        if n == 0 {
            return Ok(true);
        }
        std::io::Read::read_exact(&mut fb, &mut xb[..n])?;
        if xa[..n] != xb[..n] {
            return Ok(false);
        }
    }
}

/// State 4: the new generation is walked with the code that read the source. Returns its count of traces.
fn verify(gen: &Path, source: &Source, sums: &Sums, opts: &Options, progress: &UpgradeProgress) -> Result<u64> {
    let new = Source::open_new(gen)?;
    let what = gen.display().to_string();
    // The packs: the new generation names exactly the carried ones, as the source names them (the generation, the
    // file, the length, the checksum, the emptied rows), and the id of the next pack is the source's.
    // (Also with no span: the build store commits its list at its open. A source that never had a pack: none, and 0.
    // D-pack-int4-3)
    let (want, next): (&[Named], u64) = (&source.carried, source.next_pack);
    if new.packs.named() != want || new.next_pack != next || new.unpack {
        return Err(refuse(format!(
            "{what}: the new generation does not name the packs that the upgrade carried: it names {:?} and the next id {}, and {:?} with {} were carried. The store is the source; nothing of it was changed",
            new.packs.named().iter().map(|n| &n.file).collect::<Vec<_>>(),
            new.next_pack,
            want.iter().map(|n| &n.file).collect::<Vec<_>>(),
            source.next_pack
        )));
    }
    if new.apart.is_some() || new.span_seq != source.base_seq() {
        return Err(refuse(format!("{what}: the new generation is not at the commit of the source ({} and {}, the source {})", new.span_seq, new.trace_seq, source.base_seq())));
    }
    let w = Workers::of(opts, &new, true);
    progress.part(3, [0, 80], new.rows()?);
    let got = new.walk(&w, progress, |_| Ok(()), Ok)?;
    if got != *sums {
        return Err(refuse(format!(
            "{what}: the new generation does not hold what the source holds: {} spans and {} scores read from the source, {} spans and {} scores in the new generation{}. The store is the source; nothing of it was changed",
            sums.spans,
            sums.scores,
            got.spans,
            got.scores,
            if (got.spans, got.scores) == (sums.spans, sums.scores) { ", and the sums of their lines differ" } else { "" }
        )));
    }
    // As the backup: the counts that a reader of the new generation gets.
    let (spans, traces) = (new.spans.num_docs(), new.trace_count()?);
    if spans != sums.spans {
        return Err(refuse(format!("{what}: the new generation shows {spans} spans, and {} were carried", sums.spans)));
    }
    // A source at one whole commit has one summary for each trace with a span, and so has the new generation. (A
    // source that stopped in a plain commit has summaries of the commit that is taken back: not compared.)
    if !matches!(source.apart, Some(Apart::Plain { .. })) && traces != source.trace_count()? {
        return Err(refuse(format!("{what}: the new generation has {traces} traces, the source {}", source.trace_count()?)));
    }
    // The kept texts of the carried spans came from the summaries of the source (`Source::part`): then every trace
    // of the new generation must keep the two texts that its summary in the source keeps. A build whose rule takes
    // another span for a preview fails here, and must read the rows.
    if !source.carried.is_empty() && source.apart.is_none() {
        let (old, now) = (source.preview_sum()?, new.preview_sum()?);
        if old != now {
            return Err(refuse(format!(
                "{what}: the new generation does not keep the first characters of the input and the output of every trace as the source keeps them ({} summaries in the source, {} in the new generation{}). The store is the source; nothing of it was changed",
                old.0,
                now.0,
                if old.0 == now.0 { ", and their texts differ" } else { "" }
            )));
        }
    }
    new.checksums(gen, &what, w.threads, progress, (3, [80, 100]))?;
    Ok(traces)
}

/// State 5, first half: the log files of the source, byte for byte, under their names. A copy, flushed: never a
/// hard link (`Wal::open` truncates and appends to a file with the name of its next record).
fn copy_tail(files: &[PathBuf], gen: &Path) -> Result<()> {
    let dir = gen.join("wal");
    fs::create_dir_all(&dir)?;
    for from in files {
        let to = dir.join(from.file_name().ok_or_else(|| refuse(format!("{}: a log file with no name", from.display())))?);
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&to)?;
        std::io::copy(&mut File::open(from)?, &mut out)?;
        flushed(&out, &to)?;
    }
    Ok(())
}

/// The mark of an undo that lost writes, in the store folder (gate C, the musts of the log sink). A copy of a log
/// sink can hold the lost records, under numbers that the store gives to new writes after the undo.
pub(crate) const UNDO_MARK: &str = ".magpie-undo.json";

#[derive(Serialize, Deserialize)]
struct UndoMark {
    /// The format that the undo left, and the format that the store has again.
    from_compat: u32,
    to_compat: u32,
    /// The generation that the undo removed, and when that generation was published. A mark that names the LIVE
    /// generation (the same number and the same moment) is of an undo that stopped before it changed the record:
    /// it says nothing. (A later upgrade makes a generation of the same number, at another moment.)
    generation: u64,
    published_at_ms: i64,
    /// The write-log numbers of the lost records.
    first_lost: u64,
    last_lost: u64,
    at_ms: i64,
}

fn undo_mark(root: &Path, live: &Path) -> Result<Option<UndoMark>> {
    let path = root.join(UNDO_MARK);
    let mark: UndoMark = match fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| refuse(format!("{}: the mark of an undo of an upgrade cannot be read ({e}). Nothing was changed", path.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let not_done = mark.generation == crate::upgrade::generation(root, live)
        && fs::read(live.join(STATE)).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok()).is_some_and(|s| s.published_at_ms == mark.published_at_ms);
    Ok((!not_done).then_some(mark))
}

/// The two ways out after an undo that lost writes, for a refusal. The restore from the copy holds only when the
/// undo changed no format.
fn ways_out(mark: &UndoMark) -> String {
    let new_copy = "make a new backup of the store and start a new, empty copy (LogSink::start returns Nothing): the lost writes stay lost";
    if mark.from_compat == mark.to_compat {
        format!("Two ways out. (1) To leave the writes lost: {new_copy}. (2) To get them back: restore the store from the copy (docs/guide/log-sink.md, \"Get the writes back\"), then open it with the sink")
    } else {
        format!(
            "One way out: {new_copy}. Do NOT restore the store from the copy: its records {} to {} were written in format version {}, and this store has format version {} again; they must never go into it",
            mark.first_lost, mark.last_lost, mark.from_compat, mark.to_compat
        )
    }
}

/// A writer open of a store whose last undo lost writes (`UNDO_MARK`), before the log is read. `holds`: what the
/// log sink of the open holds (None: no sink). A copy that holds a lost record is refused, with the ways out: the
/// numbers of the copy and of the log can be equal again while their records are not (the open compares
/// numbers). A new copy, or a copy that ends before the first lost record, ends the mark. An open with no sink
/// leaves it. `strict`: `Options::strict_log`, the open of a restore from a copy: refused when the undo went back
/// to another format, because the copy can hold records of that format. Changes nothing but the mark.
pub(super) fn sink_after_undo(root: &Path, live: &Path, holds: Option<crate::SinkHolds>, strict: bool, remove: bool) -> Result<()> {
    let path = root.join(UNDO_MARK);
    let Some(mark) = undo_mark(root, live)? else {
        if remove && path.exists() {
            // Of an undo that did not happen.
            fs::remove_file(&path)?;
        }
        return Ok(());
    };
    let what = root.display().to_string();
    let lost = format!("an undo of an upgrade lost the writes with the write-log numbers {} to {}", mark.first_lost, mark.last_lost);
    match holds {
        Some(crate::SinkHolds::UpTo(kept)) if kept >= mark.first_lost => Err(refuse(format!(
            "{what}: {lost}, and the log sink (Options::log_sink) holds the records up to {kept}: the copy holds lost writes, under numbers that this store gives to new writes. The open is refused before it changes anything. {} (the file {} is the mark of the undo; the open with a new copy removes it)",
            ways_out(&mark),
            path.display()
        ))),
        None if strict && mark.from_compat != mark.to_compat => Err(refuse(format!(
            "{what}: {lost}, and this open reads the write log as a copy (Options::strict_log). {}. If the files in wal/ are the store's own, open it without strict_log. The open is refused before it changes anything (the file {} is the mark of the undo; the open with a new copy removes it)",
            ways_out(&mark),
            path.display()
        ))),
        Some(_) if remove => {
            fs::remove_file(&path)?;
            flush(root)
        }
        _ => Ok(()),
    }
}

/// The log sink of an upgrade, asked in `inspect` (gate C): what the open of the new generation would refuse after
/// the whole build is refused before a byte is written. Reads only.
fn sink_fits(root: &Path, live: &Path, opts: &Options, tail: &wal::Tail, committed_seq: u64, queries_change: bool) -> Result<()> {
    // With no sink: an open that reads the log as a copy (`strict_log`) after an undo to another format.
    let Some(sink) = &opts.log_sink else { return sink_after_undo(root, live, None, opts.strict_log, false) };
    let what = root.display().to_string();
    if opts.durability == Durability::None {
        return Err(Error::InvalidQuery(format!("{what}: a log sink (Options::log_sink) needs a write log: Durability::None has none. Nothing was changed")));
    }
    let holds = super::sink_start(sink.as_ref()).map_err(|e| refuse(format!("{what}: the log sink cannot tell what it holds (LogSink::start), and the upgrade is refused: {e}. Nothing was changed")))?;
    // The mark of an undo first: after an undo that lost writes the copy is also "ahead", and the advice of that
    // refusal (restore from the copy) is wrong when the undo went back to another format.
    sink_after_undo(root, live, Some(holds), false, false)?;
    wal::sink_from(live, Some(holds), tail.last_seq, tail.oldest, committed_seq)?;
    // A tail that is written again (B7) has a record that does nothing in the place of each delete that is not
    // carried. The sink must never get such a record from a generation that is not the store yet: a stop before the
    // publish leaves the source, whose log has the delete under that number, and no later open would see that the
    // copy is different. So the sink must hold the whole log before: `recover` then has nothing to give it.
    let lacks = match holds {
        crate::SinkHolds::UpTo(kept) => kept < tail.last_seq,
        crate::SinkHolds::Nothing => tail.oldest.is_some(),
    };
    if queries_change && lacks {
        let has = match holds {
            crate::SinkHolds::UpTo(kept) => format!("holds the records up to {kept}"),
            crate::SinkHolds::Nothing => "holds no record".to_string(),
        };
        return Err(refuse(format!(
            "{what}: the log sink (Options::log_sink) {has}, and the write log of this store goes to record {}: this upgrade writes the end of the write log again, so the sink must have all of the old one first. Open the store once with the sink in the build that wrote it (the open gives the sink the records), close it, then run the upgrade. Nothing was changed",
            tail.last_seq
        )));
    }
    Ok(())
}

/// What `check` says of a store: what an upgrade to this build would do, and what the store folder holds of an
/// earlier one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpgradeCheck {
    /// The format number of the store, and of this build.
    pub from: u32,
    pub to: u32,
    /// false: the store has the format of this build; the numbers of the source below are 0.
    pub needed: bool,
    /// "relink", "rebuild", or "none".
    pub kind: String,
    /// The live generation of the store (1: its files are in the store folder itself).
    pub generation: u64,
    /// The live files of the store, and its write log, in bytes.
    pub source_bytes: u64,
    pub tail_bytes: u64,
    /// The records of the write log that the upgrade applies; of those, the deletes by filter.
    pub tail_records: u64,
    pub deletes_by_filter: u64,
    /// The upgrade changes what a query means: no delete of the write log that runs a query is carried.
    pub queries_change: bool,
    /// What the upgrade needs free on the volume of the store, and what is free, in bytes (None: the volume gives
    /// no numbers). `enough_room`: free is at least the need.
    pub need_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub enough_room: bool,
    /// For a relink: `need_bytes` on a volume that makes no hard link, where the files are copied. It is `need_bytes`
    /// when the kind of the volume is known to make none (FAT, exFAT). Else a check cannot know it: it makes no file.
    pub need_bytes_with_copies: Option<u64>,
    /// The old copy that an earlier upgrade kept: its bytes (0: none), and when that upgrade was published (ms).
    pub old_copy_bytes: u64,
    pub old_copy_since_ms: Option<i64>,
    /// `undo` can go back to that copy. false with `old_copy_bytes` over 0: a finalize began to remove it and did
    /// not end; only `finalize` goes on from there.
    pub can_undo: bool,
    /// Folders of an upgrade that did not finish (each holds a copy of text of the store). The next `upgrade`,
    /// `finalize`, `undo` or writer open of this build removes them.
    pub leftovers: Vec<PathBuf>,
}

/// What an upgrade of the store in `root` would do. Only reads: no lock, no file made, also on a store that a
/// server has open (the numbers are then of the moment). `opts`: `min_free_bytes` and `strict_log` of the store.
pub(crate) fn check(root: &Path, opts: &Options) -> Result<UpgradeCheck> {
    crate::json::check_build()?;
    if !root.is_dir() {
        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
    }
    door::not_a_generation(root)?;
    let (live, from) = door::look_source(root)?;
    let generation = crate::upgrade::generation(root, &live);
    let mut leftovers = Vec::new();
    for e in fs::read_dir(root)? {
        let e = e?;
        if door::gen_number(&e.file_name().to_string_lossy()).is_some_and(|g| g > generation) && e.file_type()?.is_dir() {
            leftovers.push(e.path());
        }
    }
    leftovers.sort();
    let old = old_copy(root, &live)?;
    let mut out = UpgradeCheck {
        from,
        to: SCHEMA_VERSION,
        needed: from != SCHEMA_VERSION,
        kind: "none".into(),
        generation,
        enough_room: true,
        old_copy_bytes: old.map_or(0, |o| o.0),
        old_copy_since_ms: old.and_then(|o| o.1),
        can_undo: whole_old_copy(root, &live).is_some(),
        leftovers,
        ..Default::default()
    };
    if !out.needed {
        return Ok(out);
    }
    let plan = crate::upgrade::plan(from);
    let source = Source::open(&live, from)?;
    let tail = wal::tail(&live, source.base_seq(), opts.strict_log)?;
    (out.kind, out.queries_change) = (plan.kind.name().into(), plan.queries_change);
    (out.source_bytes, out.tail_bytes, out.tail_records, out.deletes_by_filter) = (source.bytes(&live)?, tail.bytes, tail.records, tail.deletes_by_filter);
    if let Some((mut need, free, _)) = room_numbers_of(plan.kind, root, out.source_bytes, out.tail_bytes, opts.min_free_bytes) {
        if plan.kind == Kind::Relink {
            let copies = need.saturating_add(files_bytes(&source.index, &live)?).saturating_add(files_bytes(&source.tindex, &live.join(TRACES_DIR))?);
            out.need_bytes_with_copies = Some(copies);
            if testing::UPGRADE_NO_LINKS.load(Relaxed) || crate::space::makes_no_links(root) {
                need = copies;
            }
        }
        (out.need_bytes, out.free_bytes, out.enough_room) = (Some(need), Some(free), free >= need);
    }
    Ok(out)
}

/// Removes the old copy (B10): `meta.json` of the old span index first (flushed: from here an undo refuses), then
/// every other old file. A stop in the middle leaves files that the next call removes. The caller holds the
/// writer lock. Returns the bytes removed.
fn remove_old(root: &Path, live: &Path, steps: &mut Steps) -> Result<u64> {
    let old = OldCopy::of(root, live)?;
    let bytes = old.bytes();
    steps.run("finalize-remove-old-meta", || {
        for meta in old.gens.iter().map(|g| g.join("meta.json")).chain(old.root.iter().filter(|p| p.file_name().is_some_and(|n| n == "meta.json")).cloned()) {
            match fs::remove_file(&meta) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        for g in &old.gens {
            flush(g)?;
        }
        flush(root)
    })?;
    steps.run("finalize-remove-old-files", || {
        for p in old.root.iter().chain(&old.gens) {
            let gone = if p.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) };
            match gone {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Error::Io(std::io::Error::other(format!("{}: this old file of the store cannot be removed ({e}). The store opens; run the finalize again", p.display()))))
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    steps.run("finalize-flush-store-folder", || flush(root))?;
    Ok(bytes)
}

/// `Store::purge_deleted` on a store with an old copy: the copy goes first (a purge promises that the text is gone).
pub(super) fn purge_old_copy(root: &Path, live: &Path) -> Result<u64> {
    if OldCopy::of(root, live)?.is_empty() {
        return Ok(0);
    }
    remove_old(root, live, &mut Steps::new())
}

/// The old copy of the store of `root` whose live folder is `live`: its bytes, and when the upgrade was published
/// (ms; None: not known). None: the store has no old copy.
pub(crate) fn old_copy(root: &Path, live: &Path) -> Result<Option<(u64, Option<i64>)>> {
    let old = OldCopy::of(root, live)?;
    if old.is_empty() {
        return Ok(None);
    }
    let since = fs::read(live.join(STATE)).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok()).map(|s| s.published_at_ms);
    Ok(Some((old.bytes(), since)))
}

/// Removes the old copy of the store in `root`, under its writer lock. A store with no old copy: nothing to do.
pub(crate) fn finalize(root: &Path) -> Result<UpgradeReport> {
    let mut steps = Steps::new();
    let (lock, live, number) = enter(root)?;
    // What an upgrade that did not finish left (a full copy of the text of the store): every command removes it.
    crate::upgrade::remove_leftovers(root, &live)?;
    let mut report = UpgradeReport { from: number, to: number, kind: "finalize".into(), generation: crate::upgrade::generation(root, &live), ..Default::default() };
    if !OldCopy::of(root, &live)?.is_empty() {
        report.old_copy_bytes = remove_old(root, &live, &mut steps)?;
    }
    report.steps = steps.names;
    drop(lock);
    Ok(report)
}

/// Goes back to the old copy (B10): the record of the old generation is put back (atomic, as publish), and the
/// newer generation folder is removed. Every write after the publish is lost: the call counts them, and refuses
/// when there is one, unless `lose_writes`.
pub(crate) fn undo(root: &Path, lose_writes: bool) -> Result<UpgradeReport> {
    let mut steps = Steps::new();
    let (lock, live, number) = enter(root)?;
    crate::upgrade::remove_leftovers(root, &live)?;
    let what = root.display().to_string();
    let state: State = match fs::read(live.join(STATE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| refuse(format!("{}: it cannot be read ({e}). Nothing was changed", live.join(STATE).display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(refuse(format!("{what}: no upgrade to undo: the live files of this store were not made by an upgrade in place. Nothing was changed"))),
        Err(e) => return Err(e.into()),
    };
    let live_gen = crate::upgrade::generation(root, &live);
    if state.generation != live_gen || state.from_generation >= live_gen {
        return Err(refuse(format!("{}: it names generation {} made from {}, and the live generation is {live_gen}. Nothing was changed", live.join(STATE).display(), state.generation, state.from_generation)));
    }
    let old = old_folder(root, &state);
    // `finalize` removes this file first.
    if !old.join("meta.json").exists() {
        return Err(refuse(format!("{what}: the old copy of the store is gone (the upgrade was finalized, or a purge removed it): there is nothing to go back to. Nothing was changed")));
    }
    // The door on the old copy: both payloads, the names of its log.
    door::look_live_as(&old, state.from_compat)?;
    let seq = commit_seq_as(&fs::read(live.join("meta.json"))?, &what, number)?.unwrap_or(0);
    let last = seq + wal::records_after(&live, seq)?;
    let writes = last.saturating_sub(state.last_record);
    if writes > 0 && !lose_writes {
        return Err(refuse(format!(
            "{what}: {writes} writes were accepted after the upgrade (write-log numbers {} to {last}): an undo loses them. Export them first, or call the undo with `lose_writes` (`upgrade --undo --lose-writes`). Nothing was changed",
            state.last_record + 1
        )));
    }
    let bytes = tree_bytes(&live);
    let owner = Owner::of(root);
    if writes > 0 {
        // The lost records keep their numbers in a copy of a log sink, and the store gives the numbers to new
        // writes: the mark lets the next open with a sink see it (`sink_after_undo`). Before the record: a stop
        // between the two leaves a mark of an undo that did not happen, which names the live generation and is
        // not read.
        steps.run("undo-write-mark", || {
            let mark = UndoMark { from_compat: state.to_compat, to_compat: state.from_compat, generation: live_gen, published_at_ms: state.published_at_ms, first_lost: state.last_record + 1, last_lost: last, at_ms: now_ms() };
            let mut file = File::create(root.join(UNDO_MARK))?;
            file.write_all(&serde_json::to_vec(&mark).map_err(std::io::Error::other)?)?;
            owner.gets(&root.join(UNDO_MARK));
            flushed(&file, &root.join(UNDO_MARK))?;
            flush(root)
        })?;
    }
    steps.run("undo-write-temporary-record", || {
        let mut file = File::create(root.join(door::RECORD_TMP_NAME))?;
        file.write_all(&door::record_with(state.from_compat, (state.from_generation > 1).then_some(state.from_generation)))?;
        owner.gets(&root.join(door::RECORD_TMP_NAME));
        flushed(&file, &root.join(door::RECORD_TMP_NAME))
    })?;
    steps.run("undo-rename-record", || Ok(fs::rename(root.join(door::RECORD_TMP_NAME), root.join(door::RECORD))?))?;
    steps.run("undo-flush-store-folder", || flush(root))?;
    // From here the folder is a leftover: the next writer open removes it when this step does not.
    steps.run("undo-remove-generation", || remove_build(&live))?;
    steps.run("undo-flush-store-folder-again", || flush(root))?;
    drop(lock);
    Ok(UpgradeReport { from: state.to_compat, to: state.from_compat, kind: "undo".into(), generation: state.from_generation, old_copy_bytes: bytes, writes_lost: writes, steps: steps.names, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Store::replay` asks no rule (B6): a span that `write` refuses (it ends before it starts) and a span that
    /// `write` would change (an empty parent id, which `normalize` takes away) are carried as they are, and so is
    /// a score that `write_scores` would change (an empty label). A mask and a price table of the store are not
    /// asked either.
    #[test]
    fn replay_carries_a_span_and_a_score_as_they_are() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("magpie-replay-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let opts = Options {
            commit_interval: None,
            mask: Some(crate::MaskPolicy { rules: vec![crate::MaskRule::builtin("email")], drop_attributes: vec![] }),
            prices: Some(serde_json::from_str(r#"{"perMillionTokens": {"m": {"input": 30, "output": 150}}}"#).unwrap()),
            ..Options::default()
        };
        let st = Store::open(&dir, opts)?;
        let mut span = Span::new("t", "s", "llm_call", 100);
        (span.ended_at, span.parent_span_id, span.input, span.model, span.input_tokens) = (Some(99), Some(String::new()), "mail ann@example.com".into(), Some("m".into()), 1000);
        assert!(st.write(vec![span.clone()]).is_err(), "the test needs a span that the rules refuse");
        let mut score = Score::new("t", "n", 1.0, 5);
        score.label = Some(String::new());
        assert_eq!((st.replay(vec![span.clone()])?, st.replay_scores(vec![score.clone()])?), (1, 1));
        st.commit()?;
        assert_eq!(st.get_span("t", "s")?, Some(span), "the span that came back");
        assert_eq!(st.get_scores("t")?, vec![score], "the score that came back");
        st.close()?;
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
