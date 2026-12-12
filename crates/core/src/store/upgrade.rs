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
//!    into a store on `gen-N+1` (`Store::open_in`, `Store::replay`). Every commit of that store holds the commit
//!    number of the source.
//! 4. Verify: the new generation is walked with the same code: the counts and the sums of the lines are equal.
//! 5. Recover: the log files of the source are copied byte for byte, and a normal open of `gen-N+1` applies them.
//! 6. Publish: the record is replaced (one rename), with the flush order of B4.
//!
//! Until the rename the store is the source, and nothing of the source is ever changed (U3): a failure removes
//! `gen-N+1`, and a kill leaves it for the leftover rule of the next writer open (`crate::upgrade`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tantivy::collector::{Count, DocSetCollector};
use tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use tantivy::schema::{IndexRecordOption, Value};
use tantivy::{Index, Searcher, TantivyDocument, Term};

use super::delete::ByNum;
use super::{commit_seq, live_files, payload_seq, reader, refuse, span_sizes, testing, Durability, Options, Store, Undo, WriterLock, TRACES_DIR};
use crate::dir::IndexDir;
use crate::export::{Entry, Export};
use crate::packed::{Cache as PackedCache, Packed};
use crate::query::{time_range, NumSet};
use crate::span::{f, Fields, DOC_COMMIT, DOC_SCORE, DOC_SPAN, DOC_TRACE, SCHEMA_VERSION};
use crate::{door, tokenizer, wal, Error, Result, Score, Span};

/// The file of an upgrade in the generation folder that it made (`crate::upgrade::STATE`).
const STATE: &str = crate::upgrade::STATE;

/// The room that a rebuild asks for, in bytes of the live files of the source (B15). The design value: the merges
/// of the build write a new segment before the old ones go, and the new store can be larger than the old one.
/// Not measured: gate M measures the peak.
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
}

impl Source {
    /// Opens the two indexes of `live` with the schema that their own `meta.json` hold, through the folder of the
    /// packed files. It writes nothing: the caller holds the writer lock of the store, so no file goes away.
    fn open(live: &Path) -> Result<Source> {
        let what = live.display().to_string();
        let packed = PackedCache::new(crate::packed::CACHE_BYTES);
        let one = |dir: &Path| -> Result<(Index, u64)> {
            if !dir.join("meta.json").exists() {
                return Err(refuse(format!("{what}: the store has no commit yet (no {}): open it for writing once", dir.join("meta.json").display())));
            }
            let index = Index::open(Packed::new(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?, &packed))?;
            index.tokenizers().register(tokenizer::NAME, tokenizer::field_analyzer());
            let seq = match index.load_metas()?.payload {
                Some(p) => payload_seq(&p, &what)?,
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
        let (spans, traces) = (reader(&index)?.searcher(), reader(&tindex)?.searcher());
        let next_piece = span_sizes(&index).2;
        let apart = if trace_seq > span_seq { Some(Source::apart(&fields, &traces)?) } else { None };
        Ok(Source { fields, index, tindex, spans, traces, span_seq, trace_seq, apart, next_piece })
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

    fn trace_count(&self) -> Result<u64> {
        Ok(self.traces.search(&*self.of_type(DOC_TRACE), &Count)? as u64)
    }

    /// Every live span (by start) and every score of the store, in batches, with the sums of their lines. A span
    /// is read with the read path of `Export`: a text with a pointer comes back whole, and the costs are the
    /// stored whole nano-dollars.
    fn walk(&self, mut spans: impl FnMut(Vec<Span>) -> Result<()>, mut scores: impl FnMut(Vec<Score>) -> Result<()>) -> Result<Sums> {
        let mut sums = Sums::default();
        let mut export = Export::spans_of(&self.spans, &*self.span_query(), self.fields)?;
        while let Some(rows) = export.entries()? {
            let mut batch = Vec::with_capacity(rows.len());
            for (entry, line) in rows {
                let Entry::Span(span) = entry else { return Err(refuse("the walk of the spans gave a score".into())) };
                (sums.spans, sums.span_sum) = (sums.spans + 1, sums.span_sum.wrapping_add(hash(&line)));
                batch.push(*span);
            }
            spans(batch)?;
        }
        drop(export);
        let mut one = |score: Score, line: &str, batch: &mut Vec<Score>| {
            (sums.scores, sums.score_sum) = (sums.scores + 1, sums.score_sum.wrapping_add(hash(line)));
            batch.push(score);
        };
        let mut export = Export::scores_of(&self.traces, &*self.of_type(DOC_SCORE), self.fields)?;
        while let Some(rows) = export.entries()? {
            let mut batch = Vec::with_capacity(rows.len());
            for (entry, line) in rows {
                let Entry::Score(score) = entry else { return Err(refuse("the walk of the scores gave a span".into())) };
                if let Some(Apart::Plain { score_keys, .. }) = &self.apart {
                    // A score that the commit wrote which is taken back.
                    if self.fields.score_key(&score).value().as_str().is_some_and(|k| score_keys.contains(k)) {
                        continue;
                    }
                }
                one(*score, &line, &mut batch);
            }
            scores(batch)?;
        }
        if let Some(Apart::Plain { old_scores, .. }) = &self.apart {
            let mut batch = Vec::with_capacity(old_scores.len());
            for score in old_scores {
                let line = crate::export::score_line(score)?;
                one(score.clone(), &line, &mut batch);
            }
            scores(batch)?;
        }
        Ok(sums)
    }

    /// Tantivy's checksum of every file that the two `meta.json` name (and that Tantivy manages).
    fn checksums(&self, what: &str) -> Result<()> {
        for (index, sub) in [(&self.index, ""), (&self.tindex, TRACES_DIR)] {
            let bad = index.validate_checksum()?;
            if let Some(file) = bad.iter().min() {
                return Err(refuse(format!("{what}: the checksum of {} is wrong ({} files of {} damaged): the files of the store are damaged. Nothing was changed", Path::new(sub).join(file).display(), bad.len(), if sub.is_empty() { "the span index" } else { "the traces index" })));
            }
        }
        Ok(())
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
            } else if is_dir && [TRACES_DIR, "wal", wal::SPOOL_DIR].contains(&name.as_str()) {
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

/// The store folder under its writer lock, after the door: the live folder.
fn enter(root: &Path) -> Result<(WriterLock, PathBuf)> {
    crate::json::check_build()?;
    if !root.is_dir() {
        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
    }
    door::not_a_generation(root)?;
    let lock = WriterLock::acquire(root)?;
    let door::Look::Store { live } = door::look(root, false)? else {
        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
    };
    wal::refuse_damaged(&live)?;
    Ok((lock, live))
}

/// The room check of a rebuild (B15), on the volume of the store: the live files of the source times `BUILD_ROOM`,
/// the tail times `COMMIT_ROOM` (the commit of its replay), and the reserve of the store. A volume that gives no
/// numbers is not looked at.
fn room(root: &Path, source_bytes: u64, tail_bytes: u64, min_free: Option<u64>) -> Result<()> {
    let Ok((free, total)) = crate::space::volume(root) else { return Ok(()) };
    let free = testing::FREE_BYTES.get().unwrap_or(free);
    let reserve = min_free.unwrap_or_else(|| crate::space::default_reserve(total));
    let need = source_bytes.saturating_mul(BUILD_ROOM).saturating_add(tail_bytes.saturating_mul(crate::space::COMMIT_ROOM)).saturating_add(reserve);
    if free < need {
        let mb = |b: u64| b.div_ceil(1 << 20);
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

/// The rebuild of the store in `root` to the format of this build, into the next generation folder: states 1 to 6
/// of B4. `opts`: the options of the store (the doc store settings, `min_free_bytes`, the durability of the open
/// that applies the tail). The mask, the price table, the retention and the commit timer of `opts` are not used:
/// an upgrade writes no text that the source does not hold (U5). The old files stay as the old copy, until
/// `finalize` (or `undo`).
pub(crate) fn rebuild(root: &Path, opts: &Options) -> Result<UpgradeReport> {
    let mut steps = Steps::new();
    let (lock, live) = enter(root)?;
    // What an upgrade that did not finish left: under the lock and after the door, as a writer open.
    crate::upgrade::remove_leftovers(root, &live)?;
    let old = OldCopy::of(root, &live)?;
    if !old.is_empty() {
        return Err(refuse(format!(
            "{}: the old copy of an earlier upgrade is still there ({} MB): a store keeps one old copy at most. Finalize that upgrade first (`upgrade --finalize`), or go back to it (`upgrade --undo`). Nothing was changed",
            root.display(),
            old.bytes().div_ceil(1 << 20)
        )));
    }
    let from_gen = crate::upgrade::generation(root, &live);
    let gen = root.join(door::gen_name(from_gen + 1));
    let what = root.display().to_string();

    // 1. Inspect. Only reads.
    let (source, tail, source_bytes) = steps.run("inspect", || {
        let source = Source::open(&live)?;
        // The whole tail, read as an open reads it: a whole record that cannot be read stops the upgrade here.
        let tail = wal::tail(&live, source.base_seq(), opts.strict_log)?;
        let source_bytes = source.bytes(&live)?;
        room(root, source_bytes, tail.bytes, opts.min_free_bytes)?;
        source.checksums(&what)?;
        Ok((source, tail, source_bytes))
    })?;
    let mut report = UpgradeReport {
        from: SCHEMA_VERSION,
        to: SCHEMA_VERSION,
        kind: "rebuild".into(),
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
        room(root, source_bytes, tail.bytes, opts.min_free_bytes)?;
        fs::create_dir(&gen)?;
        flush(root)
    })?;

    // 3 to 5, and the first steps of publish: a failure removes the new folder, and the store is the source.
    let built = (|| -> Result<State> {
        let sums = steps.run("build", || build(root, &gen, &source, opts))?;
        (report.spans, report.scores) = (sums.spans, sums.scores);
        report.traces = steps.run("verify", || verify(&gen, &source, &sums))?;
        steps.run("copy-tail", || copy_tail(&tail.files, &gen))?;
        steps.run("recover", || {
            let opts = Options { read_only: false, retention: None, commit_interval: None, mask: None, prices: None, pieces: source.next_piece > 0, ..opts.clone() };
            Store::open_in(root, &gen, opts, None)?.close()
        })?;
        let seq = commit_seq(&fs::read(gen.join("meta.json"))?, &what)?.ok_or_else(|| refuse(format!("{}: the new generation has no commit", gen.display())))?;
        let state = State { from_compat: SCHEMA_VERSION, to_compat: SCHEMA_VERSION, from_generation: from_gen, generation: from_gen + 1, last_record: seq + wal::records_after(&gen, seq)?, published_at_ms: now_ms() };
        // Publish, steps 1 to 4 (B4). The files that the upgrade wrote itself: the copies of the tail were flushed
        // at their copy; the files of an index commit are flushed by the commit.
        steps.run("publish-flush-files", || {
            let mut file = File::create(gen.join(STATE))?;
            file.write_all(&serde_json::to_vec(&state).map_err(std::io::Error::other)?)?;
            flushed(&file, &gen.join(STATE))
        })?;
        steps.run("publish-flush-traces-folder", || flush(&gen.join(TRACES_DIR)))?;
        steps.run("publish-flush-log-folder", || flush(&gen.join("wal")))?;
        steps.run("publish-flush-generation-folder", || flush(&gen))?;
        steps.run("publish-flush-store-folder", || flush(root))?;
        steps.run("publish-write-temporary-record", || {
            let mut file = File::create(root.join(door::RECORD_TMP_NAME))?;
            file.write_all(&door::record_of(Some(from_gen + 1)))?;
            flushed(&file, &root.join(door::RECORD_TMP_NAME))
        })?;
        Ok(state)
    })();
    drop(source);
    let state = match built {
        Ok(state) => state,
        Err(e) => {
            let _ = fs::remove_file(root.join(door::RECORD_TMP_NAME));
            // The cause stays the error of the call: a clean-up that fails too is added to it, never in its place.
            return Err(match remove_build(&gen) {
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
    report.steps = steps.names;
    drop(lock);
    Ok(report)
}

/// State 3: every live span and score of the source into a store on `gen`.
fn build(root: &Path, gen: &Path, source: &Source, opts: &Options) -> Result<Sums> {
    let build = Options {
        durability: Durability::None,
        commit_interval: None,
        // One indexing thread: the spans of a trace stay together (D4, D53).
        indexing_threads: 1,
        read_only: false,
        retention: None,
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
    let store = Store::open_in(root, gen, build, Some(source.base_seq()))?;
    let mut change = testing::UPGRADE_CHANGE.get();
    let sums = source.walk(
        |mut spans| {
            // The test switch: a span that is not the span of the source goes into the new generation.
            for s in spans.iter_mut() {
                match change {
                    1 => (s.output.push('!'), change = 0).1,
                    2 if s.trace_id == "t0000" && s.span_id == "s1" => s.output.push('!'),
                    _ => {}
                }
            }
            store.replay(spans).map(drop)
        },
        |scores| store.replay_scores(scores).map(drop),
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

/// State 4: the new generation is walked with the code that read the source. Returns its count of traces.
fn verify(gen: &Path, source: &Source, sums: &Sums) -> Result<u64> {
    let new = Source::open(gen)?;
    let what = gen.display().to_string();
    if new.apart.is_some() || new.span_seq != source.base_seq() {
        return Err(refuse(format!("{what}: the new generation is not at the commit of the source ({} and {}, the source {})", new.span_seq, new.trace_seq, source.base_seq())));
    }
    let got = new.walk(|_| Ok(()), |_| Ok(()))?;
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
    new.checksums(&what)?;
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
pub(super) fn old_copy(root: &Path, live: &Path) -> Result<Option<(u64, Option<i64>)>> {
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
    let (lock, live) = enter(root)?;
    let mut report = UpgradeReport { from: SCHEMA_VERSION, to: SCHEMA_VERSION, kind: "finalize".into(), generation: crate::upgrade::generation(root, &live), ..Default::default() };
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
    let (lock, live) = enter(root)?;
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
    let old = if state.from_generation == 1 { root.to_path_buf() } else { root.join(door::gen_name(state.from_generation)) };
    // `finalize` removes this file first.
    if !old.join("meta.json").exists() {
        return Err(refuse(format!("{what}: the old copy of the store is gone (the upgrade was finalized, or a purge removed it): there is nothing to go back to. Nothing was changed")));
    }
    // The door on the old copy: both payloads, the names of its log.
    door::look_live(&old)?;
    let seq = commit_seq(&fs::read(live.join("meta.json"))?, &what)?.unwrap_or(0);
    let last = seq + wal::records_after(&live, seq)?;
    let writes = last.saturating_sub(state.last_record);
    if writes > 0 && !lose_writes {
        return Err(refuse(format!(
            "{what}: {writes} writes were accepted after the upgrade (write-log numbers {} to {last}): an undo loses them. Export them first, or call the undo with `lose_writes` (`upgrade --undo --lose-writes`). Nothing was changed",
            state.last_record + 1
        )));
    }
    let bytes = tree_bytes(&live);
    steps.run("undo-write-temporary-record", || {
        let mut file = File::create(root.join(door::RECORD_TMP_NAME))?;
        file.write_all(&door::record_with(state.from_compat, (state.from_generation > 1).then_some(state.from_generation)))?;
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
