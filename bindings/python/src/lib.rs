//! Python binding of magpiedb. `python/magpiedb/__init__.py` wraps it in the `Store` class.
//!
//! Like the Node package, every call crosses the boundary as JSON text: Python sends one argument as JSON
//! (`json.dumps`), the answer comes back as JSON (`json.loads`). Parsing, the store call and the answer run with the
//! GIL released (`Python::detach`, the new name of `allow_threads`), so other Python threads run meanwhile. Input is
//! checked when it is parsed (unknown fields, wrong types), so a bad call is a `MagpieError` with the engine's
//! message, never a crash.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use magpiedb as mc;
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

type Res<T> = std::result::Result<T, String>;

create_exception!(magpiedb, MagpieError, PyException, "An error from the magpie engine: invalid input, a closed or read-only store, a failed disk write.");

/// Runs `f` with the GIL released. An error or a panic becomes a `MagpieError`.
fn detached<T: Send>(py: Python<'_>, f: impl FnOnce() -> Res<T> + Send) -> PyResult<T> {
    match py.detach(|| catch_unwind(AssertUnwindSafe(f))) {
        Ok(r) => r.map_err(MagpieError::new_err),
        Err(p) => {
            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            Err(MagpieError::new_err(format!("magpie: internal error: {why}")))
        }
    }
}

/// None after `close`.
#[pyclass(frozen, module = "magpiedb._native")]
struct NativeStore {
    inner: RwLock<Option<mc::Store>>,
}

#[pyfunction]
fn open(py: Python<'_>, path: String, options: String) -> PyResult<NativeStore> {
    detached(py, move || {
        if path.is_empty() {
            return Err("path must not be empty".into());
        }
        let opts = parse::<Option<OptionsPy>>(&options)?.unwrap_or_default().into_core()?;
        let store = mc::Store::open(path, opts).map_err(|e| e.to_string())?;
        Ok(NativeStore { inner: RwLock::new(Some(store)) })
    })
}

/// `upgrade.check`, `upgrade.run`, `upgrade.finalize`, `upgrade.undo` of the package (`upgrade_json`).
#[pyfunction]
fn upgrade(py: Python<'_>, op: String, path: String, options: String, lose_writes: bool) -> PyResult<String> {
    detached(py, move || {
        let opts = parse::<Option<OptionsPy>>(&options)?.unwrap_or_default().into_core()?;
        upgrade_json(&op, &path, opts, lose_writes)
    })
}

/// The upgrade in place of a store of an older file format (magpiedb `upgrade`, ANU-118). `op`: "check" (only
/// reads: what an upgrade would do), "run" (the upgrade; the old files stay as the old copy), "finalize" (removes
/// the old copy), "undo" (goes back to the old copy; `lose_writes`: also when writes came after the upgrade).
/// `options`: the options of the store, as `open` takes them. The answer is JSON.
fn upgrade_json(op: &str, path: &str, opts: mc::Options, lose_writes: bool) -> Res<String> {
    if path.is_empty() {
        return Err("path must not be empty".into());
    }
    let report = |r: mc::upgrade::UpgradeReport| {
        serde_json::json!({
            "from": r.from, "to": r.to, "kind": r.kind, "generation": r.generation, "spans": r.spans, "scores": r.scores, "traces": r.traces,
            "sourceBytes": r.source_bytes, "tailBytes": r.tail_bytes, "tailRecords": r.tail_records, "deletesByFilter": r.deletes_by_filter,
            "deletesNotRun": r.deletes_not_run, "walSeq": r.wal_seq, "oldCopyBytes": r.old_copy_bytes, "writesLost": r.writes_lost,
        })
    };
    let out = match op {
        "check" => {
            let c = mc::upgrade::check(path, &opts).map_err(|e| e.to_string())?;
            serde_json::json!({
                "from": c.from, "to": c.to, "needed": c.needed, "kind": c.kind, "generation": c.generation, "sourceBytes": c.source_bytes,
                "tailBytes": c.tail_bytes, "tailRecords": c.tail_records, "deletesByFilter": c.deletes_by_filter, "queriesChange": c.queries_change,
                "needBytes": c.need_bytes, "freeBytes": c.free_bytes, "enoughRoom": c.enough_room, "needBytesWithCopies": c.need_bytes_with_copies, "oldCopyBytes": c.old_copy_bytes,
                "oldCopySinceMs": c.old_copy_since_ms, "leftovers": c.leftovers.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            })
        }
        "run" => report(mc::upgrade::run(path, &opts).map_err(|e| e.to_string())?),
        "finalize" => report(mc::upgrade::finalize(path).map_err(|e| e.to_string())?),
        "undo" => report(mc::upgrade::undo(path, lose_writes).map_err(|e| e.to_string())?),
        _ => return Err(format!("upgrade: no such call: {op}")),
    };
    Ok(out.to_string())
}

#[pymethods]
impl NativeStore {
    /// Runs call `op` with its argument `arg` (JSON). Returns the answer as JSON.
    fn call(&self, py: Python<'_>, op: String, arg: String) -> PyResult<String> {
        detached(py, || {
            let guard = self.inner.read().map_err(|_| "store lock poisoned")?;
            run(guard.as_ref().ok_or("store is closed")?, &op, &arg)
        })
    }

    /// Waits for running calls, then commits, waits for merges and releases the writer lock. A second close does
    /// nothing.
    fn close(&self, py: Python<'_>) -> PyResult<()> {
        detached(py, || {
            let store = self.inner.write().map_err(|_| "store lock poisoned")?.take();
            store.map_or(Ok(()), |s| s.close().map_err(|e| e.to_string()))
        })
    }

    /// Starts an export: `kind` is "spans" (`arg`: an `ExportQuery`) or "scores" (a `ScoreExportQuery`), as JSON.
    /// The export reads the commit the store shows now; `NativeExport.next` gives its chunks.
    fn export(&self, py: Python<'_>, kind: String, arg: String) -> PyResult<NativeExport> {
        detached(py, || {
            let guard = self.inner.read().map_err(|_| "store lock poisoned")?;
            let s = guard.as_ref().ok_or("store is closed")?;
            let ex = match kind.as_str() {
                "spans" => s.export(&parse::<Option<mc::ExportQuery>>(&arg)?.unwrap_or_default()),
                "scores" => s.export_scores(&parse::<Option<mc::ScoreExportQuery>>(&arg)?.unwrap_or_default()),
                _ => return Err(format!("unknown export {kind:?}")),
            };
            Ok(NativeExport { inner: Mutex::new(Some(ex.map_err(|e| e.to_string())?)) })
        })
    }
}

/// An export that is being read. None after its last chunk, after an error and after `close`: the files it held
/// are free then.
#[pyclass(frozen, module = "magpiedb._native")]
struct NativeExport {
    inner: Mutex<Option<mc::Export>>,
}

#[pymethods]
impl NativeExport {
    /// The next chunk: whole JSON lines, each ended by `\n`. None after the last chunk. Made with the GIL released,
    /// when it is asked for.
    fn next(&self, py: Python<'_>) -> PyResult<Option<String>> {
        detached(py, || {
            let mut guard = self.inner.lock().map_err(|_| "export lock poisoned")?;
            let chunk = guard.as_mut().and_then(Iterator::next).transpose().map_err(|e| e.to_string());
            if !matches!(chunk, Ok(Some(_))) {
                *guard = None;
            }
            chunk
        })
    }

    /// Gives the export up. A second close does nothing.
    fn close(&self, py: Python<'_>) -> PyResult<()> {
        detached(py, || {
            *self.inner.lock().map_err(|_| "export lock poisoned")? = None;
            Ok(())
        })
    }
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(open, m)?)?;
    m.add_function(wrap_pyfunction!(upgrade, m)?)?;
    m.add_class::<NativeStore>()?;
    m.add_class::<NativeExport>()?;
    m.add("MagpieError", m.py().get_type::<MagpieError>())?;
    Ok(())
}

// Python ints have no size limit and serde_json writes u64 as digits, so sums come back exact (Node has to refuse
// sums above 2^53; this binding does not).
fn run(s: &mc::Store, op: &str, arg: &str) -> Res<String> {
    let e = |e: mc::Error| e.to_string();
    match op {
        "write" => out(s.write(items::<mc::Span>(arg, "span")?).map_err(e)?),
        "upsert" => out(s.upsert(items::<mc::Span>(arg, "span")?).map_err(e)?),
        "write_scores" => out(s.write_scores(items::<mc::Score>(arg, "score")?).map_err(e)?),
        "delete_trace" => out(s.delete_trace(&parse::<String>(arg)?).map_err(e)?),
        "drop_before" => out(s.drop_before(parse::<i64>(arg).map_err(|e| format!("drop_before: the cutoff must be a whole number of milliseconds: {e}"))?).map_err(e)?),
        "delete_traces" => out(s.delete_traces(&mc::internals::read_delete(arg.as_bytes()).map_err(|e| format!("delete_traces: {e}"))?).map_err(e)?),
        "purge_deleted" => out(s.purge_deleted().map_err(e)?),
        "commit" => out(s.commit().map_err(e)?),
        "search" => out(s.search_query(&parse(arg)?).map_err(e)?.spans),
        "search_page" => out(s.search_query(&parse(arg)?).map_err(e)?),
        "count" => out(s.count(&parse::<Option<mc::Filter>>(arg)?.unwrap_or_default()).map_err(e)?),
        "get_trace" => out(s.get_trace(&parse::<String>(arg)?).map_err(e)?),
        "get_scores" => out(s.get_scores(&parse::<String>(arg)?).map_err(e)?),
        "get_session_scores" => out(s.get_session_scores(&parse::<String>(arg)?).map_err(e)?),
        "aggregate_scores" => out(s.aggregate_scores(&parse(arg)?).map_err(e)?),
        "trace_spans" => out(s.trace_spans(&parse(arg)?).map_err(e)?),
        "diff_traces" => out(s.diff_traces(&parse(arg)?).map_err(e)?),
        "why_traces" => out(s.why_traces(&parse(arg)?).map_err(e)?),
        "check_contract" => {
            let c = mc::read_contract(arg.as_bytes()).map_err(|e| e.to_string())?;
            out(s.check_contract(&c).map_err(e)?)
        }
        "verify_contract" => {
            let q = mc::read_verify(arg.as_bytes()).map_err(|e| e.to_string())?;
            out(s.verify_contract(&q).map_err(e)?)
        }
        "get_span" => {
            let k: mc::SpanKey = parse(arg)?;
            out(s.get_span(&k.trace_id, &k.span_id).map_err(e)?)
        }
        "find_traces" => out(s.find_traces(&parse(arg)?).map_err(e)?),
        "find_sessions" => out(s.find_sessions(&parse(arg)?).map_err(e)?),
        "get_session" => out(s.get_session(&parse::<String>(arg)?).map_err(e)?),
        // aggregate_query, not aggregate(filter, group_by, metrics): that one ignores percentiles, sort and limit
        "aggregate" => out(s.aggregate_query(&parse(arg)?).map_err(e)?),
        "mask_counts" => out(s.mask_counts()),
        "span_count" => s.check_live().map_err(e).and_then(|()| out(s.span_count())),
        "trace_count" => s.check_live().map_err(e).and_then(|()| out(s.trace_count())),
        "segment_count" => s.check_live().map_err(e).and_then(|()| out(s.segment_count())),
        "disk_bytes" => out(s.disk_bytes().map_err(e)?),
        "refresh" => out(s.refresh().map_err(e)?),
        _ => Err(format!("unknown call {op:?}")),
    }
}

fn out(v: impl Serialize) -> Res<String> {
    serde_json::to_string(&v).map_err(|e| e.to_string())
}

/// A JSON text of the caller -> a typed value. `internals::read_json`: a deep text needs no stack of this thread
/// (F65).
fn parse<T: DeserializeOwned + Send>(arg: &str) -> Res<T> {
    magpiedb::internals::read_json(arg.as_bytes()).map_err(|e| e.to_string())
}

/// A JSON array -> core values. The error names the item: `span 3: unknown field ...`. The one reader of the
/// engine for this: the array is parsed straight to `T` (twice as fast as through `Value`, and no value changes
/// on the way); only a failed parse is done again, item by item, to find the item.
fn items<T: DeserializeOwned + Send>(arg: &str, what: &str) -> Res<Vec<T>> {
    magpiedb::internals::items(arg, what)
}

// Spans, scores, queries and results are the magpiedb types and their JSON shape (camelCase, unknown fields
// refused, None = not set). Only the store options have a shape of their own here: the keyword arguments of
// `Store.open`, so snake_case names (the Node package has the same options in camelCase).

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum DurabilityPy {
    None,
    Os,
    Disk,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum CompressionPy {
    Lz4,
    Zstd(i32),
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct OptionsPy {
    durability: Option<DurabilityPy>,
    /// Milliseconds. Absent: the default. `None`: no timer.
    #[serde(default, deserialize_with = "present")]
    commit_interval: Option<Option<u64>>,
    max_queued_bytes: Option<usize>,
    writer_heap_bytes: Option<usize>,
    indexing_threads: Option<usize>,
    compression: Option<CompressionPy>,
    docstore_block_bytes: Option<usize>,
    cluster_by_trace: Option<bool>,
    final_segment_bytes: Option<u64>,
    trace_cache_spans: Option<usize>,
    load_memory_bytes: Option<usize>,
    read_only: Option<bool>,
    /// Milliseconds. Absent or `None`: keep everything.
    retention_ms: Option<u64>,
    /// The tight pack (magpiedb `Options::pack_after`), in milliseconds. Absent or `None`: no pack is made.
    pack_after_ms: Option<u64>,
    /// A price table, in the JSON shape of the core's `Prices`. Absent or `None`: no cost is computed.
    prices: Option<mc::Prices>,
    /// A mask policy, in the JSON shape of the core's `MaskPolicy`. Absent or null: nothing is masked.
    mask: Option<mc::MaskPolicy>,
    /// `Options::pieces` (ANU-72): keep a repeated piece of a long text once, as a pointer. Absent: the default.
    pieces: Option<bool>,
    /// `Options::upgrade` (ANU-118): "never" (the default: the open of a store of an older file format is an error
    /// that names the upgrade) or "auto" (a writer open upgrades the store first, and keeps no old copy).
    upgrade: Option<UpgradePy>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum UpgradePy {
    Never,
    Auto,
}

/// A field that is present, even as `null`, is `Some`. Absent stays `None` (`#[serde(default)]`).
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

impl OptionsPy {
    fn into_core(self) -> Res<mc::Options> {
        let d = mc::Options::default();
        let compression = match self.compression {
            None => d.compression,
            Some(CompressionPy::Lz4) => mc::Compression::Lz4,
            Some(CompressionPy::Zstd(l)) if (1..=22).contains(&l) => mc::Compression::Zstd(l),
            Some(CompressionPy::Zstd(l)) => return Err(format!("zstd level must be 1 to 22, got {l}")),
        };
        Ok(mc::Options {
            durability: match self.durability {
                None => d.durability,
                Some(DurabilityPy::None) => mc::Durability::None,
                Some(DurabilityPy::Os) => mc::Durability::Os,
                Some(DurabilityPy::Disk) => mc::Durability::Disk,
            },
            commit_interval: self.commit_interval.map_or(d.commit_interval, |ms| ms.map(Duration::from_millis)),
            max_queued_bytes: self.max_queued_bytes.unwrap_or(d.max_queued_bytes),
            writer_heap_bytes: self.writer_heap_bytes.unwrap_or(d.writer_heap_bytes),
            indexing_threads: self.indexing_threads.unwrap_or(d.indexing_threads),
            compression,
            docstore_block_bytes: self.docstore_block_bytes.unwrap_or(d.docstore_block_bytes),
            cluster_by_trace: self.cluster_by_trace.unwrap_or(d.cluster_by_trace),
            final_segment_bytes: self.final_segment_bytes.unwrap_or(d.final_segment_bytes),
            trace_cache_spans: self.trace_cache_spans.unwrap_or(d.trace_cache_spans),
            load_memory_bytes: self.load_memory_bytes.or(d.load_memory_bytes),
            read_only: self.read_only.unwrap_or(d.read_only),
            retention: self.retention_ms.map(Duration::from_millis),
            // A callback from the writer thread: for the Rust library (and the log of the server) only.
            on_retention_drop: None,
            on_pack_error: None,
            prices: self.prices,
            mask: self.mask,
            pieces: self.pieces.unwrap_or(d.pieces),
            // The reserve of free space (magpiedb `Options::min_free_bytes`): the default of the engine.
            min_free_bytes: d.min_free_bytes,
            // The merge threads (magpiedb `Options::merge_threads`, ANU-91): the default of the engine.
            merge_threads: d.merge_threads,
            // No log sink (magpiedb `Options::log_sink`, ANU-122): a sink is a callback that every write waits for,
            // a thing of the Rust library for now. Its two options stay at the default of the engine.
            log_sink: None,
            max_sink_bytes: d.max_sink_bytes,
            strict_log: d.strict_log,
            upgrade: match self.upgrade {
                None => d.upgrade,
                Some(UpgradePy::Never) => mc::Upgrade::Never,
                Some(UpgradePy::Auto) => mc::Upgrade::Auto,
            },
            pack_after: self.pack_after_ms.map(Duration::from_millis),
            // The work limit of a search in packs (magpiedb `Options::pack_scan_bytes`): the default of the engine.
            pack_scan_bytes: d.pack_scan_bytes,
        })
    }
}
