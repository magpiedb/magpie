//! GenAI events that come as OTLP logs (ANU-97, D385 to D389).
//!
//! OpenTelemetry's GenAI instrumentations (`opentelemetry-instrumentation-openai-v2` 2.4b0 and the others on
//! `opentelemetry-util-genai`) put no prompt on the span by default. With content capture on, the text goes out as
//! LOG events: `gen_ai.system.message`, `gen_ai.user.message`, `gen_ai.assistant.message`, `gen_ai.tool.message`
//! and `gen_ai.choice` (the default conventions, semconv 1.30, with
//! `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true`), or one `gen_ai.client.inference.operation.details`
//! (`OTEL_SEMCONV_STABILITY_OPT_IN=gen_ai_latest_experimental` with `event_only` or `span_and_event`). Each event
//! carries the trace id and span id of its model call. Magpie stored no log, so the prompt was lost with a 200.
//!
//! What happens now (D385): the GenAI events of one log request that name the same span become ONE record of
//! their own in that trace: a child of the span they name, of kind `gen_ai.events`, with the text of the events as
//! its input and output (the same mapping as span events, `genai::map`) and each event in its `events`. The span
//! itself is not changed. So the order of the log and trace batches does not matter, the span may be committed long
//! before, and no text waits in memory: the record is written when its batch comes, through `Store::upsert`, where
//! masking runs (D77). Its id is a hash of its events (D386), so a batch that the exporter sends again replaces
//! its record and makes no copy. The record has no model, no tokens and no cost (the tokens of the call are on its
//! span; the events' own usage attributes stay inside `events`), so no sum counts anything twice; it counts as one
//! more span in a span count, and `kind != gen_ai.events` leaves it out (D387).
//!
//! `gen_ai.evaluation.result` (GenAI conventions v0.1.0, "Events") becomes a Magpie score on the span it is parented
//! to (D388): `gen_ai.evaluation.name` is its name, `.score.value` its value, `.score.label` its label,
//! `.explanation` its comment, the instrumentation scope its author.
//!
//! Every other log record is still refused (counted as rejected in the OTLP partial success), as before: a log that
//! is not a GenAI event, a GenAI event with no span, an evaluation with no trace (only `gen_ai.response.id`).
//! `gen_ai.*_ref` (content uploaded elsewhere) is not followed (D389): the URI stays in the attributes.

use std::collections::BTreeMap;

use magpiedb::{Score, Span};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue};
use opentelemetry_proto::tonic::logs::v1::LogRecord;
use opentelemetry_proto::tonic::trace::v1::span::Event;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span as OtelSpan};
use prost::Message;
use ring::digest::{Context, SHA256};
use serde_json::Value;

use crate::genai;

/// The kind (and the name) of the record that holds the GenAI events of one span.
pub const KIND: &str = "gen_ai.events";
/// The event of the GenAI conventions that is a score.
pub const EVALUATION: &str = "gen_ai.evaluation.result";

/// Why log records are refused, counted per reason (the answer says each once, with its count).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// Not a GenAI event (no `gen_ai.` event name): Magpie stores traces only.
    NotGenAi,
    /// A GenAI event with no valid trace id and span id.
    NoSpan,
    /// A GenAI event with no time.
    NoTime,
    /// An evaluation with no trace id.
    EvalNoTrace,
    /// An evaluation with no name, or a value that is not a finite number and no label.
    EvalBad,
    /// An evaluation whose score has a key that is too long for the index (`check_score_key`). Refused here, alone: the
    /// store refuses the whole batch.
    EvalLong,
}

impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Why::NotGenAi => "not a GenAI event (Magpie stores traces only: turn off the app's logs exporter, OTEL_LOGS_EXPORTER=none, or send its logs to another backend)",
            Why::NoSpan => "a GenAI event with no traceId and spanId: it cannot go into a trace",
            Why::NoTime => "a GenAI event with no timeUnixNano and no observedTimeUnixNano",
            Why::EvalNoTrace => "a gen_ai.evaluation.result with no traceId: it cannot go on a trace",
            Why::EvalBad => "a gen_ai.evaluation.result with no gen_ai.evaluation.name, or with neither a finite gen_ai.evaluation.score.value nor a gen_ai.evaluation.score.label",
            Why::EvalLong => "a gen_ai.evaluation.result whose ids, gen_ai.evaluation.name and scope name are longer than 65530 bytes together",
        }
    }
}

/// What a logs request becomes.
#[derive(Debug, Default)]
pub struct Mapped {
    /// One OTel span per span that GenAI events name (per resource and scope): `genai::check`, then `spans`.
    pub traces: ExportTraceServiceRequest,
    pub scores: Vec<Score>,
    /// The log records of the request that become a record or a score.
    pub accepted: u64,
    /// The refused records, by reason.
    pub refused: BTreeMap<Why, u64>,
}

impl Mapped {
    pub fn rejected(&self) -> u64 {
        self.refused.values().sum()
    }

    /// The text of the partial success: each reason once with its count. Empty when nothing is refused.
    pub fn message(&self) -> String {
        self.refused.iter().map(|(why, n)| format!("{n} log record{} refused: {}", if *n == 1 { "" } else { "s" }, why.text())).collect::<Vec<_>>().join("; ")
    }
}

/// The event name of a log record: the field (OTLP 1.5 and later), else the attribute `event.name` (the SDKs before).
fn event_name(r: &LogRecord) -> Option<&str> {
    if !r.event_name.is_empty() {
        return Some(&r.event_name);
    }
    r.attributes.iter().find(|kv| kv.key == "event.name").and_then(|kv| match kv.value.as_ref()?.value.as_ref()? {
        Av::StringValue(s) => Some(s.as_str()),
        _ => None,
    })
}

fn valid_id(b: &[u8], len: usize) -> bool {
    b.len() == len && b.iter().any(|x| *x != 0)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The time of a record in ns: its own, else when the SDK saw it. 0: none.
fn nanos(r: &LogRecord) -> u64 {
    if r.time_unix_nano != 0 {
        r.time_unix_nano
    } else {
        r.observed_time_unix_nano
    }
}

/// The span event of one log record: its name, its time, its attributes, and its body. A body that is a map (the
/// events of semconv 1.30 keep the message there: `{"content": ...}`, `{"index", "finish_reason", "message"}`) gives
/// its entries as attributes, after the record's own (a key that the record has already is kept once); any other
/// body is the attribute `body`. So the events read as the span events of the same conventions (`genai::map`).
fn span_event(r: LogRecord, name: String, time: u64) -> Event {
    let LogRecord { mut attributes, body, .. } = r;
    attributes.retain(|kv| kv.key != "event.name");
    match body.and_then(|b| b.value) {
        Some(Av::KvlistValue(list)) => {
            for kv in list.values {
                if !attributes.iter().any(|a| a.key == kv.key) {
                    attributes.push(kv);
                }
            }
        }
        Some(v) => attributes.push(KeyValue { key: "body".into(), value: Some(AnyValue { value: Some(v) }), ..Default::default() }),
        None => {}
    }
    Event { time_unix_nano: time, name, attributes, ..Default::default() }
}

/// The id of the record of a span's events (D386): the first 8 bytes of SHA-256 over a fixed label, the trace
/// id, the span id and each log record as protobuf. The same batch sent again gives the same id; two different
/// batches give two ids. Never all zero.
fn record_id(trace: &[u8], span: &[u8], records: &[LogRecord]) -> Vec<u8> {
    let mut h = Context::new(&SHA256);
    h.update(b"magpie gen_ai.events v1\0");
    h.update(trace);
    h.update(span);
    for r in records {
        let b = r.encode_to_vec();
        h.update(&(b.len() as u64).to_le_bytes());
        h.update(&b);
    }
    let mut id = h.finish().as_ref()[..8].to_vec();
    if id.iter().all(|b| *b == 0) {
        id[7] = 1;
    }
    id
}

/// A `gen_ai.evaluation.result` as a score (D388), or why it is refused.
fn score(r: &LogRecord, author: &str) -> Result<Score, Why> {
    if !valid_id(&r.trace_id, 16) {
        return Err(Why::EvalNoTrace);
    }
    let a = genai::obj(r.attributes.clone());
    let text = |k: &str| a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    let name = text("gen_ai.evaluation.name").filter(|n| !n.contains('\u{1f}')).ok_or(Why::EvalBad)?;
    let value = a.get("gen_ai.evaluation.score.value").and_then(Value::as_f64).unwrap_or(f64::NAN);
    let label = text("gen_ai.evaluation.score.label");
    if !value.is_finite() && (label.is_none() || value.is_infinite()) {
        return Err(Why::EvalBad);
    }
    let author = (!author.is_empty() && !author.contains('\u{1f}')).then(|| author.to_owned());
    let at = i64::try_from(nanos(r) / 1_000_000).unwrap_or(i64::MAX);
    let score = Score {
        span_id: valid_id(&r.span_id, 8).then(|| hex(&r.span_id)),
        label,
        comment: text("gen_ai.evaluation.explanation"),
        author_id: author,
        ..Score::new(hex(&r.trace_id), name, value, at)
    };
    magpiedb::internals::check_score_key(&score).map_err(|_| Why::EvalLong)?;
    Ok(score)
}

/// The GenAI events of a logs request as records and scores, and the refused records (module doc).
pub fn map(req: ExportLogsServiceRequest) -> Mapped {
    let mut out = Mapped::default();
    let refuse = |out: &mut Mapped, why: Why| *out.refused.entry(why).or_insert(0) += 1;
    for rl in req.resource_logs {
        let mut scope_spans = Vec::new();
        for sl in rl.scope_logs {
            let author = sl.scope.as_ref().map_or("", |s| s.name.as_str()).to_owned();
            // The events of each span, in the order they came.
            let mut groups: Vec<((Vec<u8>, Vec<u8>), Vec<LogRecord>)> = Vec::new();
            // The place of each (trace, span) in `groups`: a request of 100,000 spans must not compare each with all.
            let mut index: std::collections::HashMap<(Vec<u8>, Vec<u8>), usize> = std::collections::HashMap::new();
            for r in sl.log_records {
                let Some(name) = event_name(&r).filter(|n| n.starts_with("gen_ai.")) else {
                    refuse(&mut out, Why::NotGenAi);
                    continue;
                };
                if name == EVALUATION {
                    match score(&r, &author) {
                        Ok(s) => {
                            out.scores.push(s);
                            out.accepted += 1;
                        }
                        Err(why) => refuse(&mut out, why),
                    }
                    continue;
                }
                if !valid_id(&r.trace_id, 16) || !valid_id(&r.span_id, 8) {
                    refuse(&mut out, Why::NoSpan);
                    continue;
                }
                if nanos(&r) == 0 {
                    refuse(&mut out, Why::NoTime);
                    continue;
                }
                let key = (r.trace_id.clone(), r.span_id.clone());
                match index.get(&key) {
                    Some(&i) => groups[i].1.push(r),
                    None => {
                        index.insert(key.clone(), groups.len());
                        groups.push((key, vec![r]));
                    }
                }
                out.accepted += 1;
            }
            drop(index);
            let mut spans = Vec::with_capacity(groups.len());
            for ((trace, parent), records) in groups {
                let id = record_id(&trace, &parent, &records);
                let (start, end) = records.iter().map(nanos).fold((u64::MAX, 0), |(lo, hi), t| (lo.min(t), hi.max(t)));
                let events = records
                    .into_iter()
                    .map(|r| {
                        let t = nanos(&r);
                        let name = event_name(&r).unwrap_or_default().to_owned();
                        span_event(r, name, t)
                    })
                    .collect();
                // OTel kind INTERNAL; no attribute of the model call: the record gets no model, tokens or cost.
                spans.push(OtelSpan { trace_id: trace, span_id: id, parent_span_id: parent, name: KIND.into(), kind: 1, start_time_unix_nano: start, end_time_unix_nano: end, events, ..Default::default() });
            }
            if !spans.is_empty() {
                scope_spans.push(ScopeSpans { scope: sl.scope, spans, ..Default::default() });
            }
        }
        if !scope_spans.is_empty() {
            out.traces.resource_spans.push(ResourceSpans { resource: rl.resource, scope_spans, ..Default::default() });
        }
    }
    out
}

/// The Magpie spans of the records (after `genai::check`): `genai::spans`, with the kind `gen_ai.events`. A record
/// that the mapping refuses (none should: its ids and times are checked here) is counted as refused.
pub fn spans(traces: ExportTraceServiceRequest) -> (Vec<Span>, genai::Refused) {
    let (mut spans, refused) = genai::spans(traces);
    for s in &mut spans {
        s.kind = KIND.into();
    }
    (spans, refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry_proto::tonic::common::v1::{InstrumentationScope, KeyValueList};
    use opentelemetry_proto::tonic::logs::v1::{ResourceLogs, ScopeLogs};

    const TRACE: [u8; 16] = [7; 16];
    const SPAN: [u8; 8] = [9; 8];

    fn s(v: &str) -> Option<AnyValue> {
        Some(AnyValue { value: Some(Av::StringValue(v.into())) })
    }

    fn kv(k: &str, v: Option<AnyValue>) -> KeyValue {
        KeyValue { key: k.into(), value: v, ..Default::default() }
    }

    fn map_of(kvs: Vec<KeyValue>) -> Option<AnyValue> {
        Some(AnyValue { value: Some(Av::KvlistValue(KeyValueList { values: kvs })) })
    }

    /// A record as `opentelemetry-instrumentation-openai-v2` 2.4b0 emits it with its default conventions (`utils.py`
    /// `message_to_event`, `choice_to_event`): the event name in the field, `gen_ai.system` in the attributes, the
    /// message in the body.
    fn record(name: &str, body: Option<AnyValue>, t: u64) -> LogRecord {
        LogRecord { observed_time_unix_nano: t, event_name: name.into(), attributes: vec![kv("gen_ai.system", s("openai"))], body, trace_id: TRACE.to_vec(), span_id: SPAN.to_vec(), ..Default::default() }
    }

    fn request(records: Vec<LogRecord>) -> ExportLogsServiceRequest {
        ExportLogsServiceRequest {
            resource_logs: vec![ResourceLogs {
                scope_logs: vec![ScopeLogs { scope: Some(InstrumentationScope { name: "opentelemetry.instrumentation.openai_v2".into(), ..Default::default() }), log_records: records, ..Default::default() }],
                ..Default::default()
            }],
        }
    }

    fn legacy() -> Vec<LogRecord> {
        vec![
            record("gen_ai.system.message", map_of(vec![kv("content", s("Answer in one line."))]), 1_000_000_000),
            record("gen_ai.user.message", map_of(vec![kv("content", s("where is my parcel"))]), 1_000_000_001),
            record(
                "gen_ai.choice",
                map_of(vec![kv("index", Some(AnyValue { value: Some(Av::IntValue(0)) })), kv("finish_reason", s("stop")), kv("message", map_of(vec![kv("role", s("assistant")), kv("content", s("it left the depot"))]))]),
                1_000_000_900,
            ),
        ]
    }

    /// The events of one span become one record under it: the text of the messages as its input and output, its
    /// kind `gen_ai.events`, no model, no tokens, no cost.
    #[test]
    fn the_events_of_a_span_become_one_record_under_it() {
        let m = map(request(legacy()));
        assert_eq!((m.accepted, m.rejected(), m.scores.len()), (3, 0, 0));
        let (spans, refused) = spans(m.traces);
        assert_eq!((spans.len(), refused.count), (1, 0));
        let r = &spans[0];
        assert_eq!(r.kind, KIND);
        assert_eq!(r.parent_span_id.as_deref(), Some(hex(&SPAN).as_str()));
        assert_eq!(r.trace_id, hex(&TRACE));
        assert_eq!(r.input, "system: Answer in one line.\nuser: where is my parcel");
        assert!(r.output.contains("it left the depot"), "{}", r.output);
        assert_eq!((r.model.as_deref(), r.input_tokens, r.output_tokens, r.cost), (None, 0, 0, None));
        assert_eq!((r.started_at, r.ended_at), (1000, Some(1000)));
        assert_eq!(r.events.as_ref().unwrap().as_array().unwrap().len(), 3);
    }

    /// The latest conventions' one event: the system instructions and the messages as lists, and the usage of the
    /// call in its attributes. The usage stays in the event: the record counts no token (D387).
    #[test]
    fn the_operation_details_event_gives_input_and_output_and_no_tokens() {
        let msgs = |role: &str, text: &str| {
            Some(AnyValue {
                value: Some(Av::ArrayValue(opentelemetry_proto::tonic::common::v1::ArrayValue {
                    values: vec![map_of(vec![kv("role", s(role)), kv("parts", Some(AnyValue { value: Some(Av::ArrayValue(opentelemetry_proto::tonic::common::v1::ArrayValue { values: vec![map_of(vec![kv("type", s("text")), kv("content", s(text))]).unwrap()] })) }))]).unwrap()],
                })),
            })
        };
        let mut r = record("gen_ai.client.inference.operation.details", None, 5_000_000);
        r.attributes = vec![
            kv("gen_ai.operation.name", s("chat")),
            kv("gen_ai.request.model", s("gpt-4o-mini")),
            kv("gen_ai.usage.input_tokens", Some(AnyValue { value: Some(Av::IntValue(11)) })),
            kv("gen_ai.input.messages", msgs("user", "track parcel 4471")),
            kv("gen_ai.output.messages", msgs("assistant", "parcel 4471 is out for delivery")),
        ];
        let (spans, _) = spans(map(request(vec![r])).traces);
        let r = &spans[0];
        assert_eq!((r.kind.as_str(), r.input.as_str()), (KIND, "user: track parcel 4471"));
        assert_eq!(r.output, "assistant: parcel 4471 is out for delivery");
        assert_eq!((r.input_tokens, r.model.as_deref()), (0, None));
    }

    /// The same batch sent again gives the same record id (an upsert replaces it); another batch another id.
    #[test]
    fn a_batch_sent_again_has_the_same_id() {
        let id = |rs: Vec<LogRecord>| spans(map(request(rs)).traces).0[0].span_id.clone();
        assert_eq!(id(legacy()), id(legacy()));
        let mut other = legacy();
        other[1].body = map_of(vec![kv("content", s("another question"))]);
        assert_ne!(id(legacy()), id(other));
        // Two spans in one batch: two records.
        let mut two = legacy();
        two[2].span_id = vec![3; 8];
        assert_eq!(spans(map(request(two)).traces).0.len(), 2);
    }

    /// A log that is not a GenAI event, an event with no span or no time: refused, each reason counted.
    #[test]
    fn other_logs_are_refused_with_their_reason() {
        let mut plain = record("app.started", s("hello"), 1);
        plain.event_name.clear();
        let mut no_span = record("gen_ai.user.message", None, 1);
        no_span.span_id.clear();
        let no_time = record("gen_ai.user.message", None, 0);
        let mut by_attribute = record("", map_of(vec![kv("content", s("old SDK"))]), 1);
        by_attribute.attributes.push(kv("event.name", s("gen_ai.user.message")));
        let m = map(request(vec![plain, no_span, no_time, by_attribute]));
        assert_eq!(m.accepted, 1, "the event named by the attribute event.name");
        assert_eq!(m.refused, BTreeMap::from([(Why::NotGenAi, 1), (Why::NoSpan, 1), (Why::NoTime, 1)]));
        let msg = m.message();
        assert!(msg.contains("1 log record refused: not a GenAI event") && msg.contains("OTEL_LOGS_EXPORTER=none"), "{msg}");
        assert!(!msg.contains("hello"), "never a value of the request (D262)");
    }

    /// `gen_ai.evaluation.result` on a span: a score with its name, value, label, comment and author.
    #[test]
    fn an_evaluation_becomes_a_score() {
        let mut e = record(EVALUATION, s("Evaluation result"), 2_000_000);
        e.attributes = vec![
            kv("gen_ai.evaluation.name", s("Relevance")),
            kv("gen_ai.evaluation.score.value", Some(AnyValue { value: Some(Av::DoubleValue(0.75)) })),
            kv("gen_ai.evaluation.score.label", s("relevant")),
            kv("gen_ai.evaluation.explanation", s("on topic")),
        ];
        let m = map(request(vec![e.clone()]));
        assert_eq!((m.accepted, m.rejected(), m.traces.resource_spans.len()), (1, 0, 0));
        let sc = &m.scores[0];
        assert_eq!((sc.trace_id.as_str(), sc.span_id.as_deref(), sc.name.as_str(), sc.value), (hex(&TRACE).as_str(), Some(hex(&SPAN).as_str()), "Relevance", 0.75));
        assert_eq!((sc.label.as_deref(), sc.comment.as_deref(), sc.author_id.as_deref(), sc.at), (Some("relevant"), Some("on topic"), Some("opentelemetry.instrumentation.openai_v2"), 2));
        // A label only: a category. No name, or no value and no label, or no trace: refused.
        let mut label_only = e.clone();
        label_only.attributes.retain(|kv| kv.key != "gen_ai.evaluation.score.value");
        let mut no_name = e.clone();
        no_name.attributes.retain(|kv| kv.key != "gen_ai.evaluation.name");
        let mut nothing = e.clone();
        nothing.attributes.retain(|kv| !kv.key.starts_with("gen_ai.evaluation.score"));
        let mut no_trace = e;
        no_trace.trace_id.clear();
        let m = map(request(vec![label_only, no_name, nothing, no_trace]));
        assert_eq!(m.scores.len(), 1);
        assert!(m.scores[0].value.is_nan() && m.scores[0].label.as_deref() == Some("relevant"));
        assert_eq!(m.refused, BTreeMap::from([(Why::EvalNoTrace, 1), (Why::EvalBad, 2)]));
    }
}
