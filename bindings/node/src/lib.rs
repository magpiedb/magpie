//! Node.js binding of magpie-core. `index.js` wraps it in the `Store` class.
//!
//! Every call crosses the boundary as JSON text: JavaScript sends one argument as JSON, the answer comes back as
//! JSON. Parsing, the store call and the answer run on a blocking thread of the binding's tokio runtime, never
//! on the JavaScript thread. Input is checked here (unknown fields, wrong types), so a bad call is a JS error,
//! never a crash.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use magpie_core as mc;
use napi::bindgen_prelude::spawn_blocking;
use napi_derive::napi;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};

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
}

fn run(s: &mc::Store, op: &str, arg: &str) -> Res<String> {
    let e = |e: mc::Error| e.to_string();
    match op {
        "write" => out(s.write(strict::<mc::Span>(arg, "span", span_fields())?).map_err(e)?),
        "upsert" => out(s.upsert(strict::<mc::Span>(arg, "span", span_fields())?).map_err(e)?),
        "writeScores" => out(s.write_scores(strict::<mc::Score>(arg, "score", score_fields())?).map_err(e)?),
        "deleteTrace" => out(s.delete_trace(&parse::<String>(arg)?).map_err(e)?),
        "commit" => out(s.commit().map_err(e)?),
        "search" => {
            let a: SearchJs = parse(arg)?;
            let hits = s.search(&a.filter.unwrap_or_default().into_core()?, a.sort.unwrap_or_default().into(), a.limit).map_err(e)?;
            out(hits.into_iter().map(|h| json!({"traceId": h.trace_id, "spanId": h.span_id, "startedAt": h.started_at})).collect::<Vec<_>>())
        }
        "count" => out(s.count(&parse::<Option<FilterJs>>(arg)?.unwrap_or_default().into_core()?).map_err(e)?),
        "getTrace" => out(s.get_trace(&parse::<String>(arg)?).map_err(e)?),
        "getScores" => out(s.get_scores(&parse::<String>(arg)?).map_err(e)?),
        "findTraces" => {
            let l = s.find_traces(&parse::<TraceQueryJs>(arg)?.into_core()?).map_err(e)?;
            let traces = l.traces.into_iter().map(trace_ref).collect::<Res<Vec<_>>>()?;
            out(json!({"count": l.count, "traces": traces}))
        }
        "aggregate" => {
            let a: AggregateJs = parse(arg)?;
            let metrics: Vec<mc::Metric> = a.metrics.unwrap_or_default().into_iter().map(Into::into).collect();
            let rows = s.aggregate(&a.filter.unwrap_or_default().into_core()?, a.group_by.into_core(), &metrics).map_err(e)?;
            let rows = rows
                .into_iter()
                .map(|r| {
                    let key = match r.key {
                        mc::GroupKey::All | mc::GroupKey::Missing => Value::Null,
                        mc::GroupKey::Str(s) => Value::String(s),
                        mc::GroupKey::Time(t) => json!(t),
                    };
                    let sums = r.sums.into_iter().map(exact).collect::<Res<Vec<_>>>()?;
                    Ok(json!({"key": key, "count": r.count, "sums": sums}))
                })
                .collect::<Res<Vec<_>>>()?;
            out(rows)
        }
        "spanCount" => out(s.span_count()),
        "traceCount" => out(s.trace_count()),
        "segmentCount" => out(s.segment_count()),
        "diskBytes" => out(s.disk_bytes().map_err(e)?),
        "refresh" => out(s.refresh().map_err(e)?),
        _ => Err(format!("unknown call {op:?}")),
    }
}

fn out(v: impl Serialize) -> Res<String> {
    serde_json::to_string(&v).map_err(|e| e.to_string())
}

fn parse<T: DeserializeOwned>(arg: &str) -> Res<T> {
    serde_json::from_str(arg).map_err(|e| e.to_string())
}

/// JavaScript numbers hold integers exactly only up to 2^53. A sum above that would come back rounded: refuse it
/// instead of returning a wrong number.
fn exact(v: u64) -> Res<u64> {
    if v > 1 << 53 {
        return Err(format!("{v} is larger than 2^53, so a JavaScript number cannot hold it exactly"));
    }
    Ok(v)
}

fn trace_ref(t: mc::TraceRef) -> Res<Value> {
    Ok(json!({
        "traceId": t.trace_id, "rootSpanId": t.root_span_id, "startedAt": t.started_at, "endedAt": t.ended_at,
        "name": t.name, "userId": t.user_id, "sessionId": t.session_id, "spanCount": t.span_count,
        "errorCount": t.error_count, "inputTokens": exact(t.input_tokens)?, "outputTokens": exact(t.output_tokens)?,
        "costNanos": exact(t.cost_nanos)?,
    }))
}

// Core's Span and Score read camelCase JSON but ignore unknown fields. A typo (`inputToken`) would lose data
// without a word, so unknown fields are refused here. The known names come from core itself.
fn span_fields() -> &'static HashSet<String> {
    static F: OnceLock<HashSet<String>> = OnceLock::new();
    F.get_or_init(|| field_names(mc::Span::new("t", "s", "k", 0)))
}

fn score_fields() -> &'static HashSet<String> {
    static F: OnceLock<HashSet<String>> = OnceLock::new();
    F.get_or_init(|| field_names(mc::Score::new("t", "n", 0.0, 0)))
}

fn field_names(v: impl Serialize) -> HashSet<String> {
    match serde_json::to_value(v) {
        Ok(Value::Object(m)) => m.into_iter().map(|(k, _)| k).collect(),
        _ => HashSet::new(),
    }
}

/// A JSON array of objects -> core values. `null` fields count as not set.
fn strict<T: DeserializeOwned>(arg: &str, what: &str, known: &HashSet<String>) -> Res<Vec<T>> {
    let items: Vec<Map<String, Value>> = parse(arg).map_err(|e| format!("expected an array of {what} objects: {e}"))?;
    items
        .into_iter()
        .enumerate()
        .map(|(i, mut m)| {
            if let Some(k) = m.keys().find(|k| !known.contains(*k)) {
                return Err(format!("{what} {i}: unknown field {k:?}"));
            }
            m.retain(|_, v| !v.is_null());
            serde_json::from_value(Value::Object(m)).map_err(|e| format!("{what} {i}: {e}"))
        })
        .collect()
}

// The JSON shapes of the query and option types: the core types with camelCase names (README.md).

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FilterJs {
    text: Option<TextJs>,
    trace_id: Option<String>,
    kind: Option<String>,
    model: Option<String>,
    user_id: Option<String>,
    session_id: Option<String>,
    name: Option<String>,
    service: Option<String>,
    environment: Option<String>,
    tag: Option<String>,
    has_error: Option<bool>,
    from: Option<i64>,
    to: Option<i64>,
    root_only: Option<bool>,
    attributes: Option<Vec<(String, Value)>>,
}

impl FilterJs {
    fn into_core(self) -> Res<mc::Filter> {
        Ok(mc::Filter {
            text: self.text.map(|t| match t {
                TextJs::Words(s) => mc::Text::Words(s),
                TextJs::Phrase(s) => mc::Text::Phrase(s),
            }),
            trace_id: self.trace_id,
            kind: self.kind,
            model: self.model,
            user_id: self.user_id,
            session_id: self.session_id,
            name: self.name,
            service: self.service,
            environment: self.environment,
            tag: self.tag,
            has_error: self.has_error,
            from: self.from,
            to: self.to,
            root_only: self.root_only.unwrap_or(false),
            attributes: self.attributes.unwrap_or_default(),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum TextJs {
    Words(String),
    Phrase(String),
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum SortJs {
    #[default]
    Newest,
    Oldest,
}

impl From<SortJs> for mc::Sort {
    fn from(s: SortJs) -> Self {
        match s {
            SortJs::Newest => mc::Sort::Newest,
            SortJs::Oldest => mc::Sort::Oldest,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchJs {
    filter: Option<FilterJs>,
    sort: Option<SortJs>,
    limit: usize,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TraceFilterJs {
    trace_id: Option<String>,
    user_id: Option<String>,
    session_id: Option<String>,
    name: Option<String>,
    has_error: Option<bool>,
    from: Option<i64>,
    to: Option<i64>,
    tag: Option<String>,
    service: Option<String>,
    environment: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScoreFilterJs {
    name: String,
    min: Option<f64>,
    max: Option<f64>,
    label: Option<String>,
    source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TraceQueryJs {
    filter: Option<TraceFilterJs>,
    any_span: Option<Vec<FilterJs>>,
    any_score: Option<Vec<ScoreFilterJs>>,
    sort: Option<SortJs>,
    limit: usize,
}

impl TraceQueryJs {
    fn into_core(self) -> Res<mc::TraceQuery> {
        let f = self.filter.unwrap_or_default();
        Ok(mc::TraceQuery {
            filter: mc::TraceFilter {
                trace_id: f.trace_id,
                user_id: f.user_id,
                session_id: f.session_id,
                name: f.name,
                has_error: f.has_error,
                from: f.from,
                to: f.to,
                tag: f.tag,
                service: f.service,
                environment: f.environment,
            },
            any_span: self.any_span.unwrap_or_default().into_iter().map(FilterJs::into_core).collect::<Res<_>>()?,
            any_score: self
                .any_score
                .unwrap_or_default()
                .into_iter()
                .map(|s| mc::ScoreFilter { name: s.name, min: s.min, max: s.max, label: s.label, source: s.source })
                .collect(),
            sort: self.sort.unwrap_or_default().into(),
            limit: self.limit,
        })
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum StrFieldJs {
    TraceId,
    Kind,
    Model,
    UserId,
    SessionId,
    Name,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
enum GroupByJs {
    All,
    Field(StrFieldJs),
    Time { bucket_ms: i64 },
}

impl GroupByJs {
    fn into_core(self) -> mc::GroupBy {
        match self {
            GroupByJs::All => mc::GroupBy::All,
            GroupByJs::Time { bucket_ms } => mc::GroupBy::Time { bucket_ms },
            GroupByJs::Field(f) => mc::GroupBy::Field(match f {
                StrFieldJs::TraceId => mc::StrField::TraceId,
                StrFieldJs::Kind => mc::StrField::Kind,
                StrFieldJs::Model => mc::StrField::Model,
                StrFieldJs::UserId => mc::StrField::UserId,
                StrFieldJs::SessionId => mc::StrField::SessionId,
                StrFieldJs::Name => mc::StrField::Name,
            }),
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum MetricJs {
    InputTokens,
    OutputTokens,
    TotalTokens,
    CostNanos,
    DurationMs,
}

impl From<MetricJs> for mc::Metric {
    fn from(m: MetricJs) -> Self {
        match m {
            MetricJs::InputTokens => mc::Metric::InputTokens,
            MetricJs::OutputTokens => mc::Metric::OutputTokens,
            MetricJs::TotalTokens => mc::Metric::TotalTokens,
            MetricJs::CostNanos => mc::Metric::CostNanos,
            MetricJs::DurationMs => mc::Metric::DurationMs,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AggregateJs {
    filter: Option<FilterJs>,
    group_by: GroupByJs,
    metrics: Option<Vec<MetricJs>>,
}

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
    cluster_by_trace: Option<bool>,
    final_segment_bytes: Option<u64>,
    trace_cache_spans: Option<usize>,
    read_only: Option<bool>,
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
            cluster_by_trace: self.cluster_by_trace.unwrap_or(d.cluster_by_trace),
            final_segment_bytes: self.final_segment_bytes.unwrap_or(d.final_segment_bytes),
            trace_cache_spans: self.trace_cache_spans.unwrap_or(d.trace_cache_spans),
            read_only: self.read_only.unwrap_or(d.read_only),
        })
    }
}
