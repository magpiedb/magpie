//! Node.js binding of magpiedb. `index.js` wraps it in the `Store` class.
//!
//! Every call crosses the boundary as JSON text: JavaScript sends one argument as JSON, the answer comes back as
//! JSON. Parsing, the store call and the answer run on a blocking thread of the binding's tokio runtime, never
//! on the JavaScript thread. Input is checked when it is parsed (unknown fields, wrong types), so a bad call is a JS
//! error, never a crash.

use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use magpiedb as mc;
use napi::bindgen_prelude::spawn_blocking;
use napi_derive::napi;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

type Res<T> = std::result::Result<T, String>;

/// Runs `f` on a blocking thread. A panic becomes an error, not a crash.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> napi::Result<T> {
    match spawn_blocking(f).await {
        Ok(r) => r.map_err(napi::Error::from_reason),
        Err(e) => Err(napi::Error::from_reason(format!("magpie: internal error: {e}"))),
    }
}

/// None after `close`.
#[napi]
pub struct NativeStore {
    inner: Arc<RwLock<Option<mc::Store>>>,
}

#[napi]
pub async fn open(path: String, options: String) -> napi::Result<NativeStore> {
    blocking(move || {
        if path.is_empty() {
            return Err("path must not be empty".into());
        }
        let opts = parse::<Option<OptionsJs>>(&options)?.unwrap_or_default().into_core()?;
        let store = mc::Store::open(path, opts).map_err(|e| e.to_string())?;
        Ok(NativeStore { inner: Arc::new(RwLock::new(Some(store))) })
    })
    .await
}

/// `upgrade.check`, `upgrade.run`, `upgrade.finalize`, `upgrade.undo` of the package (`upgrade_json`).
#[napi]
pub async fn upgrade(op: String, path: String, options: String, lose_writes: bool) -> napi::Result<String> {
    blocking(move || {
        let opts = parse::<Option<OptionsJs>>(&options)?.unwrap_or_default().into_core()?;
        upgrade_json(&op, &path, opts, lose_writes)
    })
    .await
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

#[napi]
impl NativeStore {
    /// Runs call `op` with its argument `arg` (JSON). Returns the answer as JSON.
    #[napi]
    pub async fn call(&self, op: String, arg: String) -> napi::Result<String> {
        let inner = self.inner.clone();
        blocking(move || {
            let guard = inner.read().map_err(|_| "store lock poisoned")?;
            run(guard.as_ref().ok_or("store is closed")?, &op, &arg)
        })
        .await
    }

    /// Waits for running calls, then commits, waits for merges and releases the writer lock. A second close does
    /// nothing.
    #[napi]
    pub async fn close(&self) -> napi::Result<()> {
        let inner = self.inner.clone();
        blocking(move || {
            let store = inner.write().map_err(|_| "store lock poisoned")?.take();
            store.map_or(Ok(()), |s| s.close().map_err(|e| e.to_string()))
        })
        .await
    }

    /// Starts an export: `kind` is "spans" (`arg`: an `ExportQuery`) or "scores" (a `ScoreExportQuery`), as JSON.
    /// The export reads the commit the store shows now; `NativeExport::next` gives its chunks.
    #[napi]
    pub async fn export(&self, kind: String, arg: String) -> napi::Result<NativeExport> {
        let inner = self.inner.clone();
        blocking(move || {
            let guard = inner.read().map_err(|_| "store lock poisoned")?;
            let s = guard.as_ref().ok_or("store is closed")?;
            let ex = match kind.as_str() {
                "spans" => s.export(&parse::<Option<mc::ExportQuery>>(&arg)?.unwrap_or_default()),
                "scores" => s.export_scores(&parse::<Option<mc::ScoreExportQuery>>(&arg)?.unwrap_or_default()),
                _ => return Err(format!("unknown export {kind:?}")),
            };
            Ok(NativeExport { inner: Arc::new(Mutex::new(Some(ex.map_err(|e| e.to_string())?))) })
        })
        .await
    }
}

/// An export that is being read. None after its last chunk, after an error and after `close`: the files it held
/// are free then.
#[napi]
pub struct NativeExport {
    inner: Arc<Mutex<Option<mc::Export>>>,
}

#[napi]
impl NativeExport {
    /// The next chunk: whole JSON lines, each ended by `\n`. `null` after the last chunk. Made on a blocking
    /// thread, when it is asked for.
    #[napi]
    pub async fn next(&self) -> napi::Result<Option<String>> {
        let inner = self.inner.clone();
        blocking(move || {
            let mut guard = inner.lock().map_err(|_| "export lock poisoned")?;
            let chunk = guard.as_mut().and_then(Iterator::next).transpose().map_err(|e| e.to_string());
            if !matches!(chunk, Ok(Some(_))) {
                *guard = None;
            }
            chunk
        })
        .await
    }

    /// Gives the export up. A second close does nothing.
    #[napi]
    pub async fn close(&self) -> napi::Result<()> {
        let inner = self.inner.clone();
        blocking(move || {
            *inner.lock().map_err(|_| "export lock poisoned")? = None;
            Ok(())
        })
        .await
    }
}

fn run(s: &mc::Store, op: &str, arg: &str) -> Res<String> {
    let e = |e: mc::Error| e.to_string();
    match op {
        "write" => out(s.write(items::<mc::Span>(arg, "span")?).map_err(e)?),
        "upsert" => out(s.upsert(items::<mc::Span>(arg, "span")?).map_err(e)?),
        "writeScores" => out(s.write_scores(items::<mc::Score>(arg, "score")?).map_err(e)?),
        "deleteTrace" => out(s.delete_trace(&parse::<String>(arg)?).map_err(e)?),
        "dropBefore" => out(s.drop_before(parse::<i64>(arg).map_err(|e| format!("dropBefore: the cutoff must be a whole number of milliseconds: {e}"))?).map_err(e)?),
        "deleteTraces" => out(s.delete_traces(&mc::internals::read_delete(arg.as_bytes()).map_err(|e| format!("deleteTraces: {e}"))?).map_err(e)?),
        "purgeDeleted" => out(s.purge_deleted().map_err(e)?),
        "commit" => out(s.commit().map_err(e)?),
        "search" => out(s.search_query(&parse(arg)?).map_err(e)?.spans),
        "searchPage" => out(s.search_query(&parse(arg)?).map_err(e)?),
        "count" => out(s.count(&parse::<Option<mc::Filter>>(arg)?.unwrap_or_default()).map_err(e)?),
        "getTrace" => out(s.get_trace(&parse::<String>(arg)?).map_err(e)?),
        "getScores" => out(s.get_scores(&parse::<String>(arg)?).map_err(e)?),
        "getSessionScores" => out(s.get_session_scores(&parse::<String>(arg)?).map_err(e)?),
        "aggregateScores" => {
            let q: mc::ScoreAggregateQuery = parse(arg)?;
            let rows = s.aggregate_scores(&q).map_err(e)?;
            // a group key that is a whole number (a value of a root attribute)
            rows.iter().flat_map(|r| [Some(&r.key), r.key2.as_ref()]).flatten().try_for_each(key_exact)?;
            out(rows)
        }
        "traceSpans" => out(s.trace_spans(&parse(arg)?).map_err(e)?),
        "diffTraces" => {
            let d = s.diff_traces(&parse(arg)?).map_err(e)?;
            for r in [&d.a, &d.b] {
                [r.input_tokens, r.output_tokens].into_iter().chain(r.steps.iter().flat_map(|s| [s.input_tokens, s.output_tokens])).try_for_each(exact)?;
            }
            out(d)
        }
        "whyTraces" => out(s.why_traces(&parse(arg)?).map_err(e)?),
        "checkContract" => {
            let c = mc::read_contract(arg.as_bytes()).map_err(|e| e.to_string())?;
            let r = s.check_contract(&c).map_err(e)?;
            [r.scoped_traces, r.checked_traces, r.passed_traces, r.failed_traces, r.unknown_traces].into_iter().try_for_each(exact)?;
            out(r)
        }
        "verifyContract" => {
            let q = mc::read_verify(arg.as_bytes()).map_err(|e| e.to_string())?;
            let r = s.verify_contract(&q).map_err(e)?;
            [r.check.scoped_traces, r.check.checked_traces, r.check.passed_traces, r.check.failed_traces, r.check.unknown_traces].into_iter().try_for_each(exact)?;
            exact(u64::from(r.false_positive_count))?;
            if let Some(recall) = r.recall {
                exact(u64::from(recall.numerator))?;
                exact(u64::from(recall.denominator))?;
            }
            out(r)
        }
        "getSpan" => {
            let k: mc::SpanKey = parse(arg)?;
            out(s.get_span(&k.trace_id, &k.span_id).map_err(e)?)
        }
        "findTraces" => {
            let l = s.find_traces(&parse(arg)?).map_err(e)?;
            for t in &l.traces {
                [t.input_tokens, t.output_tokens, t.cost_nanos].into_iter().try_for_each(exact)?;
            }
            out(l)
        }
        "findSessions" => {
            let l = s.find_sessions(&parse(arg)?).map_err(e)?;
            l.sessions.iter().try_for_each(session_exact)?;
            out(l)
        }
        "getSession" => {
            let v = s.get_session(&parse::<String>(arg)?).map_err(e)?;
            if let Some(v) = &v {
                session_exact(&v.session)?;
                v.traces.iter().flat_map(|t| [t.input_tokens, t.output_tokens, t.cost_nanos]).try_for_each(exact)?;
            }
            out(v)
        }
        "aggregate" => {
            let q: mc::AggregateQuery = parse(arg)?;
            let rows = s.aggregate_query(&q).map_err(e)?;
            rows.iter().flat_map(|r| r.sums.iter().copied().chain(r.percentiles.iter().flatten().copied())).try_for_each(exact)?;
            // a group key that is a whole number (an attribute value)
            rows.iter().flat_map(|r| [Some(&r.key), r.key2.as_ref()]).flatten().try_for_each(key_exact)?;
            out(rows)
        }
        "maskCounts" => out(s.mask_counts()),
        "spanCount" => s.check_live().map_err(e).and_then(|()| out(s.span_count())),
        "traceCount" => s.check_live().map_err(e).and_then(|()| out(s.trace_count())),
        "segmentCount" => s.check_live().map_err(e).and_then(|()| out(s.segment_count())),
        "diskBytes" => out(s.disk_bytes().map_err(e)?),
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

/// JavaScript numbers hold integers exactly only up to 2^53. A sum above that would come back rounded: refuse it
/// instead of returning a wrong number.
fn exact(v: u64) -> Res<()> {
    if v > 1 << 53 {
        return Err(format!("{v} is larger than 2^53, so a JavaScript number cannot hold it exactly"));
    }
    Ok(())
}

/// A group key that is a whole number must fit a JavaScript number too.
fn key_exact(key: &mc::GroupKey) -> Res<()> {
    match key {
        mc::GroupKey::Num(mc::Num::Int(i)) => exact(i.unsigned_abs()),
        mc::GroupKey::Num(mc::Num::UInt(u)) => exact(*u),
        _ => Ok(()),
    }
}

fn session_exact(r: &mc::SessionRef) -> Res<()> {
    [r.input_tokens, r.output_tokens, r.cost_nanos].into_iter().try_for_each(exact)
}

/// A JSON array -> core values. The error names the item: `span 3: unknown field ...`. The one reader of the
/// engine for this (straight into the values, never through `serde_json::Value`: see there).
fn items<T: DeserializeOwned + Send>(arg: &str, what: &str) -> Res<Vec<T>> {
    mc::internals::items(arg, what)
}

// Spans, scores, queries and results are the magpiedb types and their JSON shape (camelCase, unknown fields
// refused, null = not set). Only the store options have a shape of their own here.

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum DurabilityJs {
    None,
    Os,
    Disk,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum CompressionJs {
    Lz4,
    Zstd(i32),
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OptionsJs {
    durability: Option<DurabilityJs>,
    /// Milliseconds. Absent: the default. `null`: no timer.
    #[serde(default, deserialize_with = "present")]
    commit_interval: Option<Option<u64>>,
    max_queued_bytes: Option<usize>,
    writer_heap_bytes: Option<usize>,
    indexing_threads: Option<usize>,
    compression: Option<CompressionJs>,
    docstore_block_bytes: Option<usize>,
    cluster_by_trace: Option<bool>,
    final_segment_bytes: Option<u64>,
    trace_cache_spans: Option<usize>,
    load_memory_bytes: Option<usize>,
    read_only: Option<bool>,
    /// Milliseconds. Absent or `null`: keep everything.
    retention_ms: Option<u64>,
    /// The tight pack (magpiedb `Options::pack_after`), in milliseconds. Absent or `null`: no pack is made.
    pack_after_ms: Option<u64>,
    /// A price table, in the JSON shape of the core's `Prices`. Absent or `null`: no cost is computed.
    prices: Option<mc::Prices>,
    /// A mask policy, in the JSON shape of the core's `MaskPolicy`. Absent or null: nothing is masked.
    mask: Option<mc::MaskPolicy>,
    /// `Options::pieces` (ANU-72): keep a repeated piece of a long text once, as a pointer. Absent: the default.
    pieces: Option<bool>,
    /// `Options::upgrade` (ANU-118): "never" (the default: the open of a store of an older file format is an error
    /// that names the upgrade) or "auto" (a writer open upgrades the store first, and keeps no old copy).
    upgrade: Option<UpgradeJs>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum UpgradeJs {
    Never,
    Auto,
}

/// A field that is present, even as `null`, is `Some`. Absent stays `None` (`#[serde(default)]`).
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

impl OptionsJs {
    fn into_core(self) -> Res<mc::Options> {
        let d = mc::Options::default();
        let compression = match self.compression {
            None => d.compression,
            Some(CompressionJs::Lz4) => mc::Compression::Lz4,
            Some(CompressionJs::Zstd(l)) if (1..=22).contains(&l) => mc::Compression::Zstd(l),
            Some(CompressionJs::Zstd(l)) => return Err(format!("zstd level must be 1 to 22, got {l}")),
        };
        Ok(mc::Options {
            durability: match self.durability {
                None => d.durability,
                Some(DurabilityJs::None) => mc::Durability::None,
                Some(DurabilityJs::Os) => mc::Durability::Os,
                Some(DurabilityJs::Disk) => mc::Durability::Disk,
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
                Some(UpgradeJs::Never) => mc::Upgrade::Never,
                Some(UpgradeJs::Auto) => mc::Upgrade::Auto,
            },
            pack_after: self.pack_after_ms.map(Duration::from_millis),
            // The work limit of a search in packs (magpiedb `Options::pack_scan_bytes`): the default of the engine.
            pack_scan_bytes: d.pack_scan_bytes,
        })
    }
}
