//! Import: old traces from files into a store, written in time order (ANU-32).
//!
//! A store is fast when its files follow time (FINDINGS F28, F29): lists stop early and old data goes as whole
//! files. A plain load of a file in no time order makes every file of the store cover the whole time range. So
//! the import sorts first, in a fixed amount of memory, whatever the size and the order of the input.
//!
//! **Pass 1** reads every line once, turns it into spans and scores, checks them, and gives each a key: the minute
//! it starts in, its trace id, its start, its place in the input. The records are sorted in pieces that fit the
//! memory limit, and each piece goes to a temporary file (`sort.rs`). **Pass 2** merges those files into one
//! stream in key order and writes it to the store with `upsert`, in batches, with a commit now and then.
//!
//! - **The order is the start of each span, not the start of its trace.** The start of a trace is not known
//!   until the whole input is read, and a second pass over the temporary files would be needed to bring it to
//!   every span. The store does not need it: live traffic also comes span by span. Inside one minute the spans
//!   of one trace follow each other, so a short trace is written whole and sits together on disk. A longer trace
//!   comes in pieces, minute by minute; the store makes its summary again at each commit that brings a piece.
//! - **`upsert`, never `write`.** A span replaces the stored span with the same trace id and span id. So an
//!   import that stopped (a crash, Ctrl-C) is run again from the start, and so is an import of a file that holds
//!   spans the store already has: nothing is stored twice. A score replaces the one with the same trace, span,
//!   name and source.
//! - **The same span twice in the input:** the copy with the later start stays; of copies with one start, the
//!   later one in the input.
//! - **A bad line** (not JSON, another format, a span the store refuses) is skipped and counted, with the file,
//!   the line number and the reason of the first few. With `strict` it stops the import. Bad lines are found in
//!   pass 1, before the store is written to; only a score that the store refuses is found in pass 2.
//! - **Memory:** `Options::memory_bytes` bounds pass 1. In pass 2 the store decides (`store_options`).
//! - **Disk:** the temporary folder holds every span once as JSON (about the size of the input; more for a
//!   moment when there are more than 64 temporary files, `Report::temp_bytes`). It is removed at the end, also
//!   after an error. After a kill, the next import with the same folder removes what is left.
//!
//! Formats: `Format`. The library call is `import`; the command is `magpie-server import` (README.md).
// ponytail: every span is parsed twice (pass 1 for its key and the checks, pass 2 for the write). Import speed is
// not measured yet; a binary run format if it is not enough.

mod langsmith;
mod sort;

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

use magpiedb::{Score, Span, Store};
use serde::Serialize;
use serde_json::Value;
use sort::{Key, Rec, Sorter};

use crate::genai;

/// The time order of the import is in steps of this many ms. Inside one step the spans are in the order of their
/// trace ids, so two neighbour files of the store can cover the same time by at most one step.
pub const SLOT_MS: i64 = 60_000;
/// The report names at most this many bad lines.
const MAX_PROBLEMS: usize = 10;
// A line gives its first refused spans as text only (`genai::Refused::KEEP`): never fewer than the report keeps.
const _: () = assert!(MAX_PROBLEMS <= genai::Refused::KEEP);
/// Spans per `upsert` call, and the most bytes of lines in one.
const BATCH: usize = 1000;
const BATCH_BYTES: usize = 4 << 20;
/// A line may hold this many spans (an OTLP line holds a whole request).
const PER_LINE: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Magpie's own export (F36): one span or one score per line, in the JSON shape of `Span` and `Score`.
    Magpie,
    /// OTLP/JSON: one `ExportTraceServiceRequest` per line, as the OpenTelemetry Collector's `file` exporter
    /// writes it. The spans go through the mapping of live ingest (`genai.rs`).
    Otlp,
    /// LangSmith runs: one run per line (`langsmith.rs`).
    Langsmith,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Magpie => "magpie",
            Format::Otlp => "otlp",
            Format::Langsmith => "langsmith",
        }
    }
}

impl std::str::FromStr for Format {
    type Err = String;
    fn from_str(s: &str) -> Result<Format, String> {
        [Format::Magpie, Format::Otlp, Format::Langsmith].into_iter().find(|f| f.name() == s).ok_or_else(|| "must be magpie, otlp or langsmith".into())
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub format: Format,
    /// Bytes the import may hold: half of it for the records in memory in pass 1, a sixteenth for the read
    /// buffers of pass 2. The store's own memory in pass 2 is not in it: open the store with `store_options` of
    /// the same value.
    pub memory_bytes: usize,
    /// Commit when this many bytes of lines are written and not committed.
    pub commit_bytes: usize,
    /// The folder for the temporary files. The import makes it and removes it. If it is there (left by an import
    /// that was killed), it is removed first; a folder with other files in it is refused.
    pub temp_dir: PathBuf,
    /// Stop at the first bad line.
    pub strict: bool,
    /// Set it to stop the import: it ends with `Error::Stopped` and removes its temporary files.
    pub stop: Option<Arc<AtomicBool>>,
    /// The most items of one list of an OTLP line (`--max-list-items`, D271).
    pub max_list_items: u64,
}

impl Options {
    /// The options for a memory limit: use them with a store opened with `store_options(memory_bytes, ..)`.
    pub fn new(format: Format, memory_bytes: usize, temp_dir: impl Into<PathBuf>) -> Options {
        Options { format, memory_bytes, commit_bytes: memory_bytes / 16 * 3, temp_dir: temp_dir.into(), strict: false, stop: None, max_list_items: crate::MAX_LIST_ITEMS }
    }
}

/// The store options of an import with this memory limit: a quarter each for the index writer and the write
/// queue, one indexing thread, no commit timer (the import commits). No price table: set `prices` to the table
/// of the server, and a span with tokens and no cost gets the cost that live ingest gives it. One thread matters: with more, each thread
/// makes its own files from every n-th span, and they all cover the same time.
///
/// These numbers do not bound the memory of the store: it merges its files in the background while it takes
/// writes, and every `upsert` of a span of a stored trace is a delete that the index keeps in memory while a
/// merge runs. README "Memory" has the measured numbers: with a limit of 256 MB an import of new traces peaked
/// at 232 and 256 MB, and one that replaced every span at 1,488 and 1,851 MB.
pub fn store_options(memory_bytes: usize, durability: magpiedb::Durability) -> magpiedb::Options {
    magpiedb::Options {
        durability,
        commit_interval: None,
        max_queued_bytes: memory_bytes / 4,
        writer_heap_bytes: (memory_bytes / 4).max(16 << 20),
        indexing_threads: 1,
        trace_cache_spans: (memory_bytes / 16 / 200).min(500_000),
        ..magpiedb::Options::default()
    }
}

/// One input of an import.
pub struct Input {
    /// For messages.
    pub name: String,
    pub reader: Box<dyn BufRead + Send>,
    /// Its size, if known: for the progress.
    pub bytes: Option<u64>,
}

impl Input {
    /// A file; `-` is the standard input; a name that ends in `.gz` is read as gzip.
    pub fn open(path: &str) -> io::Result<Input> {
        let name = path.to_string();
        if path == "-" {
            return Ok(Input { name: "stdin".into(), reader: Box::new(BufReader::with_capacity(1 << 20, io::stdin())), bytes: None });
        }
        let file = File::open(path)?;
        if path.ends_with(".gz") {
            let gz = flate2::read::MultiGzDecoder::new(BufReader::with_capacity(1 << 20, file));
            return Ok(Input { name, reader: Box::new(BufReader::with_capacity(1 << 20, gz)), bytes: None });
        }
        let bytes = file.metadata()?.len();
        Ok(Input { name, reader: Box::new(BufReader::with_capacity(1 << 20, file)), bytes: Some(bytes) })
    }
}

/// A line that was skipped, or a span or score that was refused.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Problem {
    pub file: String,
    /// The line number in the file, from 1.
    pub line: u64,
    pub reason: String,
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub format: &'static str,
    pub files: usize,
    /// Lines read; empty lines do not count.
    pub lines: u64,
    /// Bytes read (of a gzip file: after decoding).
    pub bytes: u64,
    /// Spans and scores written to the store.
    pub spans: u64,
    pub scores: u64,
    /// Lines that gave nothing: not JSON, not the format, a span that the store refuses.
    pub skipped_lines: u64,
    /// Spans and scores refused inside lines that were read (OTLP: a span with bad ids or no start time).
    pub refused: u64,
    /// OTLP lines: lone halves of UTF-16 surrogate pairs (a text cut inside an emoji) that were stored as U+FFFD
    /// (D-ur-1).
    pub replaced_characters: u64,
    /// The first skipped lines and refused spans, with the reason.
    pub first_problems: Vec<Problem>,
    /// The earliest and the latest start (ms) of the spans written.
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Temporary files written in pass 1, and the most bytes the temporary folder held.
    pub runs: u32,
    pub temp_bytes: u64,
    pub commits: u64,
}

/// Where an import is. Pass 1 counts what it reads, pass 2 what it writes.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub pass: u8,
    pub lines: u64,
    pub bytes: u64,
    /// All bytes of the inputs, if every input has a known size.
    pub total_bytes: Option<u64>,
    /// Pass 1: found. Pass 2: written.
    pub spans: u64,
    pub scores: u64,
    pub skipped_lines: u64,
    /// Pass 2: the spans and scores to write in all.
    pub total: u64,
    /// Pass 2: every span that starts before this time (ms) is written.
    pub written_before: Option<i64>,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Store(magpiedb::Error),
    /// `strict`: the first bad line.
    BadLine(Problem),
    /// `Options::stop` was set.
    Stopped,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Store(e) => write!(f, "{e}"),
            Error::BadLine(p) => write!(f, "{} line {}: {}", p.file, p.line, p.reason),
            Error::Stopped => write!(f, "stopped"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}
impl From<magpiedb::Error> for Error {
    fn from(e: magpiedb::Error) -> Error {
        Error::Store(e)
    }
}

#[doc(hidden)]
pub mod testing {
    /// Abort the process in pass 2 when this many spans went to the store (0: never). For the test that kills an
    /// import in the middle (`tests/import.rs`); the command sets it from `MAGPIE_IMPORT_ABORT_AFTER_SPANS`.
    pub static ABORT_AFTER_SPANS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

/// The temporary folder of one import: removed when the import ends, however it ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(dir: &Path) -> io::Result<TempDir> {
        if dir.exists() {
            // Left by an import that was killed. Never remove a folder that holds anything else.
            for e in fs::read_dir(dir)? {
                let name = e?.file_name();
                if !name.to_string_lossy().starts_with("run-") {
                    return Err(io::Error::other(format!("{} is not a folder of an import: it holds {name:?}", dir.display())));
                }
            }
            fs::remove_dir_all(dir)?;
        }
        fs::create_dir_all(dir)?;
        Ok(TempDir(dir.to_path_buf()))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The records of one line. Ok: the spans or scores inside it that were refused, with the reason. Err: the line
/// gives nothing, and why.
/// `caps`: what one OTLP line may become (`genai::check`).
/// `replaced_out`: the lone halves of UTF-16 surrogate pairs of an OTLP line that were read as U+FFFD are added to it.
/// Ok: the spans refused inside the line (their count, and the first as lines: `genai::Refused`).
fn parse(format: Format, line: &str, caps: genai::Caps, replaced_out: &mut u64, mut add: impl FnMut(i64, String, bool, String)) -> Result<genai::Refused, String> {
    let mut refused = genai::Refused::default();
    match format {
        // `read_json`: a deep line needs no stack of the thread of the import (F65).
        Format::Magpie => match magpiedb::internals::read_json::<Span>(line.as_bytes()) {
            Ok(s) => {
                s.validate().map_err(|e| crate::redact::error(&e))?;
                add(s.started_at, s.trace_id, false, line.to_string()); // the line as it is: pass 2 reads it again
            }
            Err(not_span) => match magpiedb::internals::read_json::<Score>(line.as_bytes()) {
                Ok(s) => add(s.at, s.trace_id, true, line.to_string()),
                Err(not_score) => return Err(not_magpie(line, &not_span, &not_score)),
            },
        },
        Format::Otlp => {
            // The cost of the decode first, as live ingest counts it (D269).
            let cost = crate::budget::otlp_json(line.as_bytes()).map_err(|m| format!("not an OTLP/JSON trace request: {m}"))?;
            if cost.items > caps.items {
                return Err(genai::list_too_long(cost.items, caps.items));
            }
            if cost.bytes > caps.bytes {
                return Err(format!("DECODE_TOO_LARGE: decoding the line would take about {} bytes, more than {} (a quarter of --memory-mb)", cost.bytes, caps.bytes));
            }
            // The same calls as live ingest of an OTLP/JSON body (`otlp_http`): a wrong value refuses its span only.
            let read = crate::otlp_json::read(line.as_bytes()).map_err(|e| format!("not an OTLP/JSON trace request: {}", crate::redact::json(&e)))?;
            let crate::otlp_json::Read { req, refused: refused_before, replaced } = read;
            // Unknown fields are ignored, as OTLP asks: a line of another format reads as an empty request.
            if req.resource_spans.is_empty() && magpiedb::internals::plain_json(line).ok().is_none_or(|v| v.get("resourceSpans").is_none()) {
                return Err("no resourceSpans: not an OTLP/JSON trace request".into());
            }
            genai::check(&req, caps)?;
            *replaced_out += replaced;
            let (spans, mut reasons) = genai::spans_with(req, &refused_before);
            for s in spans {
                match s.validate() {
                    Ok(()) => add(s.started_at, s.trace_id.clone(), false, json_of(&s)),
                    Err(e) => reasons.line(|| crate::redact::error(&e)),
                }
            }
            refused = reasons;
        }
        Format::Langsmith => {
            // The plain reader: a key of a run is a key (magpiedb json.rs).
            let run: Value = magpiedb::internals::plain_json(line).map_err(|e| format!("not JSON: {}", crate::redact::json(&e)))?;
            let (span, scores) = langsmith::map(&run)?;
            span.validate().map_err(|e| crate::redact::error(&e))?;
            for s in scores {
                add(s.at, s.trace_id.clone(), true, json_of(&s));
            }
            add(span.started_at, span.trace_id.clone(), false, json_of(&span));
        }
    }
    Ok(refused)
}

fn json_of<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("a span or a score is always JSON")
}

/// Why a line is not a Magpie span and not a score: the error of the kind it looks like.
fn not_magpie(line: &str, not_span: &serde_json::Error, not_score: &serde_json::Error) -> String {
    let v = match magpiedb::internals::plain_json(line) {
        Err(e) => return format!("not JSON: {}", crate::redact::json(&e)),
        Ok(v) => v,
    };
    let has = |k: &str| v.get(k).is_some();
    if !v.is_object() {
        "not a JSON object".into()
    } else if has("resourceSpans") {
        "an OTLP line, not a Magpie span: use the format otlp".into()
    } else if has("run_type") {
        "a LangSmith run, not a Magpie span: use the format langsmith".into()
    } else if has("spanId") || has("kind") || has("startedAt") {
        format!("not a span: {}", crate::redact::json(not_span))
    } else if has("value") || has("at") {
        format!("not a score: {}", crate::redact::json(not_score))
    } else {
        format!("not a span ({}) and not a score ({})", crate::redact::json(not_span), crate::redact::json(not_score))
    }
}

/// What both passes share: the report, and the way from a record back to its file and line.
struct Run<'a> {
    opts: &'a Options,
    report: Report,
    names: Vec<String>,
    /// The number of the first line of each file, counted over all files.
    first_line: Vec<u64>,
}

impl Run<'_> {
    /// Counts a problem, keeps the first few, and with `strict` ends the import. `line`: counted over all files.
    /// The reason never quotes the line (D262, D267): it goes to the report on stdout and to stderr, also with
    /// `--mask`. Every reason comes from `redact` or is a fixed text of the import.
    fn problem(&mut self, line: u64, reason: String) -> Result<(), Error> {
        let file = self.first_line.partition_point(|first| *first <= line) - 1;
        let p = Problem { file: self.names[file].clone(), line: line - self.first_line[file] + 1, reason };
        if self.opts.strict {
            return Err(Error::BadLine(p));
        }
        if self.report.first_problems.len() < MAX_PROBLEMS {
            self.report.first_problems.push(p);
        }
        Ok(())
    }

    fn stopped(&self) -> Result<(), Error> {
        match &self.opts.stop {
            Some(s) if s.load(Relaxed) => Err(Error::Stopped),
            _ => Ok(()),
        }
    }
}

/// Reads the inputs and writes their spans and scores to `store` in time order (module doc). `store` is a writer
/// store; open it with `store_options`, and commit or close it after: the import commits at its end, but the
/// caller owns the store. `progress` is called every 1,000 lines in pass 1 and after every batch in pass 2.
pub fn import(store: &Store, inputs: Vec<Input>, opts: &Options, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Error> {
    let temp = TempDir::new(&opts.temp_dir)?;
    let mut run = Run { opts, report: Report { format: opts.format.name(), files: inputs.len(), ..Report::default() }, names: Vec::new(), first_line: Vec::new() };
    let total_bytes = inputs.iter().map(|i| i.bytes).sum::<Option<u64>>();
    let mut p = Progress { pass: 1, total_bytes, ..Progress::default() };
    let mut sorter = Sorter::new(&temp.0, opts.memory_bytes / 2);
    // One OTLP line may copy at most a quarter of the memory limit (D261); its span count is not limited here.
    let caps = genai::Caps { spans: u64::MAX, bytes: opts.memory_bytes as u64 / 4, items: opts.max_list_items };

    // Pass 1: every line once.
    let mut line_no = 0u64; // over all files
    let mut buf: Vec<u8> = Vec::new();
    for mut input in inputs {
        run.names.push(std::mem::take(&mut input.name));
        run.first_line.push(line_no);
        loop {
            buf.clear();
            let n = input.reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            let this = line_no;
            line_no += 1;
            p.bytes += n as u64;
            let text = match std::str::from_utf8(&buf) {
                Ok(t) => t.trim(),
                Err(e) => {
                    (p.lines, p.skipped_lines) = (p.lines + 1, p.skipped_lines + 1);
                    run.problem(this, format!("not UTF-8: {e}"))?;
                    continue;
                }
            };
            if text.is_empty() {
                continue;
            }
            p.lines += 1;
            let mut in_line = 0u64;
            let mut found: Vec<Rec> = Vec::new();
            let parsed = parse(opts.format, text, caps, &mut run.report.replaced_characters, |at, trace, score, line| {
                let seq = this * PER_LINE + in_line.min(PER_LINE - 1);
                in_line += 1;
                found.push(Rec { key: Key { slot: at.div_euclid(SLOT_MS), trace, at, seq }, score, line });
            });
            match parsed {
                Ok(refused) => {
                    p.skipped_lines += u64::from(found.is_empty() && refused.count > 0);
                    run.report.refused += refused.count as u64;
                    // The report keeps the first problems only (`MAX_PROBLEMS`, not above `Refused::KEEP`).
                    for reason in refused.first {
                        run.problem(this, reason)?;
                    }
                }
                Err(reason) => {
                    p.skipped_lines += 1;
                    run.problem(this, reason)?;
                }
            }
            for rec in found {
                *(if rec.score { &mut p.scores } else { &mut p.spans }) += 1;
                sorter.push(rec)?;
            }
            if p.lines % 1000 == 0 {
                run.stopped()?;
                progress(&p);
            }
        }
    }
    run.stopped()?;
    progress(&p);
    (run.report.lines, run.report.bytes, run.report.skipped_lines) = (p.lines, p.bytes, p.skipped_lines);
    let total = p.spans + p.scores;
    let (mut merge, disk, runs) = sorter.finish(opts.memory_bytes / 16)?;
    (run.report.runs, run.report.temp_bytes) = (runs, disk.peak);
    if total == 0 {
        return Ok(run.report);
    }

    // Pass 2: the records in key order, to the store.
    let mut p = Progress { pass: 2, total, total_bytes, lines: p.lines, bytes: p.bytes, skipped_lines: p.skipped_lines, ..Progress::default() };
    let (mut spans, mut scores): (Vec<Span>, Vec<(u64, Score)>) = (Vec::new(), Vec::new());
    let (mut batch_bytes, mut uncommitted, mut slot) = (0usize, 0usize, i64::MIN);
    let bad = |e: serde_json::Error| Error::Io(io::Error::new(io::ErrorKind::InvalidData, format!("a run file of the import is damaged: {e}")));
    loop {
        let rec = merge.next_rec()?;
        let full = spans.len() + scores.len() >= BATCH || batch_bytes >= BATCH_BYTES;
        // A commit is cut where a new minute starts, so the files of two commits do not share a minute. A minute
        // with more data than two commits is cut anywhere.
        let new_slot = rec.as_ref().is_none_or(|r| r.key.slot != slot);
        let commit = (uncommitted >= opts.commit_bytes && new_slot) || uncommitted >= 2 * opts.commit_bytes;
        if rec.is_none() || full || commit {
            run.stopped()?;
            crate::pricing::settle(&mut spans); // as live ingest does (pricing.rs)
            p.spans += store.upsert(std::mem::take(&mut spans))? as u64;
            let batch = std::mem::take(&mut scores);
            match store.write_scores(batch.iter().map(|(_, s)| s.clone())) {
                Ok(n) => p.scores += n as u64,
                // One bad score refuses the batch: write them one by one, and skip the bad ones.
                Err(magpiedb::Error::InvalidSpan(_)) => {
                    for (seq, s) in batch {
                        match store.write_scores([s]) {
                            Ok(n) => p.scores += n as u64,
                            Err(e @ magpiedb::Error::InvalidSpan(_)) => {
                                run.report.refused += 1;
                                run.problem(seq / PER_LINE, crate::redact::error(&e))?;
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                Err(e) => return Err(e.into()),
            }
            batch_bytes = 0;
            let abort_after = testing::ABORT_AFTER_SPANS.load(Relaxed);
            if abort_after > 0 && p.spans >= abort_after {
                std::process::abort();
            }
            if commit || rec.is_none() {
                store.commit()?;
                run.report.commits += 1;
                uncommitted = 0;
            }
            p.written_before = rec.as_ref().map(|r| r.key.slot * SLOT_MS).or(run.report.to.map(|t| t + 1));
            progress(&p);
        }
        let Some(rec) = rec else { break };
        slot = rec.key.slot;
        (batch_bytes, uncommitted) = (batch_bytes + rec.line.len(), uncommitted + rec.line.len());
        if rec.score {
            scores.push((rec.key.seq, serde_json::from_str(&rec.line).map_err(bad)?));
        } else {
            let s: Span = serde_json::from_str(&rec.line).map_err(bad)?;
            run.report.from = Some(run.report.from.map_or(s.started_at, |t| t.min(s.started_at)));
            run.report.to = Some(run.report.to.map_or(s.started_at, |t| t.max(s.started_at)));
            spans.push(s);
        }
    }
    (run.report.spans, run.report.scores) = (p.spans, p.scores);
    drop(temp);
    Ok(run.report)
}

/// Days since 1970-01-01 of a date of the Gregorian calendar (Howard Hinnant's `days_from_civil`).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// `2024-04-29T00:49:12.090000`, with `Z`, `+02:00` or nothing (UTC) at its end, and `T` or a space in the
/// middle, as Unix ms (rounded down). None: not such a time.
pub(crate) fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 19 || !s.is_ascii() || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| s[a..z].parse::<i64>().ok().filter(|_| b[a..z].iter().all(u8::is_ascii_digit));
    let (y, mo, d, h, mi, sec) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut rest = &s[19..];
    let mut ms = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        ms = format!("{:0<3}", &frac[..digits.min(3)]).parse::<i64>().ok()?;
        rest = &frac[digits..];
    }
    let offset_min = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let r = rest.as_bytes();
            let sign = match r[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let digits: String = rest[1..].chars().filter(|c| *c != ':').collect();
            if digits.len() != 4 || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            sign * (digits[..2].parse::<i64>().ok()? * 60 + digits[2..].parse::<i64>().ok()?)
        }
    };
    Some((days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec - offset_min * 60) * 1000 + ms)
}

/// Unix ms as `2026-11-30T10:15:00Z` (seconds; the inverse of `days_from_civil`).
pub fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s % 3600 / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(parse_time("1970-01-01T00:00:00"), Some(0));
        // The time of the example in LangSmith's docs: no zone, six digits.
        assert_eq!(parse_time("2024-04-29T00:49:12.090000"), Some(1_714_351_752_090));
        assert_eq!(parse_time("2024-04-29 00:49:12.09Z"), Some(1_714_351_752_090));
        assert_eq!(parse_time("2024-04-29T02:49:12.0909+02:00"), Some(1_714_351_752_090));
        assert_eq!(parse_time("2024-04-28T19:19:12-0530"), Some(1_714_351_752_000));
        assert_eq!(parse_time("1969-12-31T23:59:59.999Z"), Some(-1));
        assert_eq!(parse_time("2024-02-29T00:00:00Z"), Some(1_709_164_800_000));
        for bad in ["", "string", "2024-04-29", "2024-13-01T00:00:00", "2024-04-29T00:49:12.", "2024-04-29T00:49:12+2", "2024-04-29T00:49:12 UTC", "٢٠٢٤-04-29T00:49:12"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_714_351_752_090), "2024-04-29T00:49:12Z");
        assert_eq!(iso(-1), "1969-12-31T23:59:59Z");
        // Every day of 800 years: the two directions agree.
        for day in (-146_097..146_097).step_by(1) {
            let ms = day * 86_400_000 + 3_723_000;
            assert_eq!(parse_time(&iso(ms)), Some(ms), "{}", iso(ms));
        }
    }
}
