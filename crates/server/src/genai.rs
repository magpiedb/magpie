//! OpenTelemetry span -> Magpie span.
//!
//! Follows the OpenTelemetry GenAI semantic conventions, repository `open-telemetry/semantic-conventions-genai`,
//! release v0.1.0 (2026-11-21; schema `semconv-genai-dev/0.1.0-dev`, on core semantic conventions 1.45.0).
//! These conventions are still marked "Development" and names can change, so the mapping is in this one module
//! and has its own version. Every span it writes has `magpie.mapping: MAPPING_VERSION` in its attributes.
//!
//! Also read: the older GenAI names (`gen_ai.prompt`, `gen_ai.completion`, `gen_ai.usage.prompt_tokens`, the
//! message events), OpenLLMetry's numbered `gen_ai.prompt.N.*`, and clear names of two other instrumentations:
//! Vercel AI SDK (`ai.*`) and OpenInference (`input.value`, `llm.*`). The table is in the server README.

use std::collections::BTreeMap;

use magpie_core::{Span, Status};
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::Span as OtelSpan;
use serde_json::{json, Map, Value};

/// Bump when the same OTLP input would give a different Magpie span.
pub const MAPPING_VERSION: u32 = 1;
/// The GenAI semantic-convention release this mapping follows.
pub const SEMCONV: &str = "semantic-conventions-genai v0.1.0";

type Attrs = Map<String, Value>;

const INPUT_TOKENS: &[&str] = &[
    "gen_ai.usage.input_tokens",
    "gen_ai.usage.prompt_tokens", // before semconv 1.27
    "llm.token_count.prompt",     // OpenInference
    "ai.usage.inputTokens",       // Vercel AI SDK 5
    "ai.usage.promptTokens",      // Vercel AI SDK 4
    "ai.usage.tokens",            // Vercel AI SDK, embeddings
];
const OUTPUT_TOKENS: &[&str] =
    &["gen_ai.usage.output_tokens", "gen_ai.usage.completion_tokens", "llm.token_count.completion", "ai.usage.outputTokens", "ai.usage.completionTokens"];
const MODEL: &[&str] = &["gen_ai.response.model", "gen_ai.request.model", "llm.model_name", "ai.response.model", "ai.model.id"];
const USER: &[&str] = &["user.id", "enduser.id", "ai.telemetry.metadata.userId"];
const SESSION: &[&str] = &["session.id", "gen_ai.conversation.id", "ai.telemetry.metadata.sessionId"];
/// Input and output of one span, first found wins. `gen_ai.input.messages` and `gen_ai.output.messages` are
/// read before these, and the numbered `gen_ai.prompt.N.*` / span events after them.
const INPUT: &[&str] = &[
    "gen_ai.tool.call.arguments",
    "gen_ai.retrieval.query.text",
    "gen_ai.prompt",
    "ai.prompt.messages",
    "ai.prompt",
    "ai.toolCall.args",
    "ai.toolCall.input",
    "input.value",
];
const OUTPUT: &[&str] = &[
    "gen_ai.tool.call.result",
    "gen_ai.completion",
    "ai.response.text",
    "ai.response.object",
    "ai.toolCall.result",
    "ai.toolCall.output",
    "ai.response.toolCalls",
    "output.value",
];

/// What spans take from their resource (the process that sent them) and instrumentation scope.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    service: Option<String>,
    environment: Option<String>,
    user_id: Option<String>,
    session_id: Option<String>,
    /// Goes into every span's attributes: resource attributes not mapped to a field (under `resource`), the
    /// scope (`otel.scope.name`, `otel.scope.version`), and `magpie.mapping`.
    extra: Attrs,
}

impl Origin {
    pub fn new(resource: Option<Resource>) -> Origin {
        let mut r = obj(resource.map(|r| r.attributes).unwrap_or_default());
        let mut o = Origin {
            service: take_str(&mut r, &["service.name"]),
            environment: take_str(&mut r, &["deployment.environment.name", "deployment.environment"]),
            user_id: take_str(&mut r, USER),
            session_id: take_str(&mut r, SESSION),
            extra: Attrs::new(),
        };
        if !r.is_empty() {
            o.extra.insert("resource".into(), Value::Object(r));
        }
        o.extra.insert("magpie.mapping".into(), MAPPING_VERSION.into());
        o
    }

    pub fn with_scope(&self, scope: Option<&InstrumentationScope>) -> Origin {
        let mut o = self.clone();
        for (k, v) in scope.map(|s| [("otel.scope.name", &s.name), ("otel.scope.version", &s.version)]).into_iter().flatten() {
            if !v.is_empty() {
                o.extra.insert(k.into(), v.clone().into());
            }
        }
        o
    }
}

/// One OTel span as a Magpie span, or the reason it is refused.
pub fn map(s: OtelSpan, origin: &Origin) -> Result<Span, String> {
    let OtelSpan { trace_id, span_id, parent_span_id, name, kind, start_time_unix_nano, end_time_unix_nano, attributes, events, status, .. } = s;
    let trace_id = hex_id(&trace_id, 16).ok_or("traceId must be 16 bytes and not all zero")?;
    let span_id = hex_id(&span_id, 8).ok_or("spanId must be 8 bytes and not all zero")?;
    let parent_span_id = if parent_span_id.iter().all(|b| *b == 0) {
        None // empty or all zero: a root span
    } else {
        Some(hex_id(&parent_span_id, 8).ok_or("parentSpanId must be 8 bytes")?)
    };
    if start_time_unix_nano == 0 {
        return Err("startTimeUnixNano is not set".into());
    }
    let started_at = ms(start_time_unix_nano);
    let ended_at = (end_time_unix_nano != 0).then(|| ms(end_time_unix_nano));
    if ended_at.is_some_and(|e| e < started_at) {
        return Err("endTimeUnixNano is before startTimeUnixNano".into());
    }

    let mut a = obj(attributes);
    let events: Vec<Value> = events
        .into_iter()
        .map(|e| json!({"name": e.name, "time": ms(e.time_unix_nano), "attributes": obj(e.attributes)}))
        .collect();

    let kind = span_kind(&a, &name, kind);
    // Agent, workflow and framework spans report the sum of the model calls under them. Counting both would
    // count the same tokens twice in trace totals and sums, so tokens are taken from model calls only.
    let (input_tokens, output_tokens) = if matches!(kind.as_str(), "model_generation" | "embeddings") {
        (take_count(&mut a, INPUT_TOKENS).unwrap_or(0), take_count(&mut a, OUTPUT_TOKENS).unwrap_or(0))
    } else {
        (0, 0)
    };
    if input_tokens.checked_add(output_tokens).is_none() {
        return Err("input + output tokens do not fit in 64 bits".into());
    }
    let model = take_str(&mut a, MODEL);
    let user_id = take_str(&mut a, USER).or_else(|| origin.user_id.clone());
    let session_id = take_str(&mut a, SESSION).or_else(|| origin.session_id.clone());
    let input = input_text(&mut a, &events);
    let output = output_text(&mut a, &events);

    let (code, message) = status.map_or((0, String::new()), |s| (s.code, s.message));
    let exception = events.iter().find_map(exception_text);
    let (status, error) = match code {
        2 => {
            let fallback = || a.get("error.type").and_then(Value::as_str).map(str::to_owned);
            (Status::Error, Some(message).filter(|m| !m.is_empty()).or(exception).or_else(fallback))
        }
        1 => (Status::Ok, None),
        _ => (Status::Unset, exception),
    };

    for (k, v) in &origin.extra {
        a.entry(k.clone()).or_insert_with(|| v.clone()); // the span's own attribute wins
    }
    Ok(Span {
        trace_id,
        span_id,
        parent_span_id,
        name,
        kind,
        model,
        user_id,
        session_id,
        service: origin.service.clone(),
        environment: origin.environment.clone(),
        tags: Vec::new(),
        started_at,
        ended_at,
        input_tokens,
        output_tokens,
        cost: None,
        status,
        error,
        input,
        output,
        attributes: Some(Value::Object(a)),
        events: (!events.is_empty()).then_some(Value::Array(events)),
    })
}

/// `gen_ai.operation.name` (or the first word of the span name, the convention's `{operation} {model}`), else
/// the span kind of OpenInference or the Vercel AI SDK, else the OTel span kind.
fn span_kind(a: &Attrs, name: &str, otel_kind: i32) -> String {
    let named = |op: &str| match op {
        "chat" | "generate_content" | "text_completion" | "realtime_inference" => Some("model_generation"),
        "execute_tool" => Some("tool_call"),
        "invoke_agent" => Some("agent_run"),
        _ => None,
    };
    if let Some(op) = a.get("gen_ai.operation.name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return named(op).unwrap_or(op).to_owned(); // embeddings, retrieval, invoke_workflow, ... as they are
    }
    if let Some(k) = name.split(' ').next().and_then(named) {
        return k.to_owned();
    }
    if let Some(k) = a.get("openinference.span.kind").and_then(Value::as_str) {
        return match k.to_ascii_uppercase().as_str() {
            "LLM" => "model_generation".into(),
            "TOOL" => "tool_call".into(),
            "AGENT" => "agent_run".into(),
            "EMBEDDING" => "embeddings".into(),
            _ => k.to_ascii_lowercase(),
        };
    }
    if let Some(id) = a.get("ai.operationId").and_then(Value::as_str) {
        return match id {
            _ if id.ends_with(".doGenerate") || id.ends_with(".doStream") => "model_generation".into(),
            _ if id.ends_with(".doEmbed") => "embeddings".into(),
            "ai.toolCall" => "tool_call".into(),
            _ => id.to_owned(), // ai.generateText, ai.streamText, ...: the call around the model calls
        };
    }
    match otel_kind {
        2 => "server",
        3 => "client",
        4 => "producer",
        5 => "consumer",
        _ => "internal",
    }
    .into()
}

fn input_text(a: &mut Attrs, events: &[Value]) -> String {
    let msgs = take_any(a, &["gen_ai.input.messages"]);
    let system = take_any(a, &["gen_ai.system_instructions"]);
    if msgs.is_some() || system.is_some() {
        return with_system(system, msgs);
    }
    if let Some(v) = take_any(a, INPUT).or_else(|| take_numbered(a, "gen_ai.prompt.")) {
        return to_text(v);
    }
    let mut out = String::new();
    for e in events {
        let at = &e["attributes"];
        match e["name"].as_str().unwrap_or_default() {
            "gen_ai.client.inference.operation.details" => {
                return with_system(at.get("gen_ai.system_instructions").cloned(), at.get("gen_ai.input.messages").cloned())
            }
            "gen_ai.content.prompt" => return to_text(at["gen_ai.prompt"].clone()),
            // semconv 1.27 to 1.36: one event per message
            n @ ("gen_ai.system.message" | "gen_ai.user.message" | "gen_ai.assistant.message" | "gen_ai.tool.message") => {
                let role = &n["gen_ai.".len()..n.len() - ".message".len()];
                out.push_str(&format!("{role}: {}\n", to_text(at.clone())));
            }
            _ => {}
        }
    }
    out.truncate(out.trim_end().len());
    out
}

fn output_text(a: &mut Attrs, events: &[Value]) -> String {
    if let Some(v) = take_any(a, &["gen_ai.output.messages"]).or_else(|| take_any(a, OUTPUT)).or_else(|| take_numbered(a, "gen_ai.completion.")) {
        return to_text(v);
    }
    for e in events {
        let at = &e["attributes"];
        match e["name"].as_str().unwrap_or_default() {
            "gen_ai.client.inference.operation.details" => return to_text(at["gen_ai.output.messages"].clone()),
            "gen_ai.content.completion" => return to_text(at["gen_ai.completion"].clone()),
            "gen_ai.choice" => return to_text(at.clone()),
            _ => {}
        }
    }
    String::new()
}

fn with_system(system: Option<Value>, msgs: Option<Value>) -> String {
    let system = system.map(to_text).filter(|s| !s.is_empty()).map(|s| format!("system: {s}"));
    [system, msgs.map(to_text)].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// `exception.type: exception.message` of an exception event.
fn exception_text(e: &Value) -> Option<String> {
    let at = &e["attributes"];
    let get = |k: &str| at.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    match (get("exception.type"), get("exception.message")) {
        (Some(t), Some(m)) => Some(format!("{t}: {m}")),
        (Some(x), None) | (None, Some(x)) => Some(x.to_owned()),
        (None, None) => (e["name"] == "exception").then(|| "exception".to_owned()),
    }
}

/// Keys of message structure, not content: left out of the text of a message or a message part.
const SKIP: &[&str] = &["type", "id", "index", "finish_reason", "gen_ai.system", "gen_ai.provider.name"];
/// Keys whose value is the content itself: written without the key in front.
const BODY: &[&str] = &["content", "parts", "text", "response", "result", "arguments", "value", "message", "messages", "prompt", "output", "input"];

/// Readable text from a prompt, a response or tool arguments, for `Span.input` / `Span.output`. GenAI messages
/// (`[{"role":"user","parts":[{"type":"text","content":"Hi"}]}]`, also as a JSON string) become `user: Hi`.
///
/// Not JSON on purpose: in JSON a line break inside a string is the two characters `\n`, and the index would
/// read `\nRefund` as the word `nrefund`, so the word after every line break could not be found.
pub fn to_text(v: Value) -> String {
    let mut out = String::new();
    write_text(&v, &mut out);
    out.truncate(out.trim_end().len());
    out
}

fn write_text(v: &Value, out: &mut String) {
    let line = |out: &mut String, s: &str| {
        out.push_str(s);
        out.push('\n');
    };
    match v {
        Value::Null => {}
        Value::String(s) => match parse_json(s) {
            Some(j) => write_text(&j, out),
            None => line(out, s),
        },
        Value::Bool(_) | Value::Number(_) => line(out, &v.to_string()),
        Value::Array(a) => a.iter().for_each(|x| write_text(x, out)),
        Value::Object(m) => {
            if let Some(role) = m.get("role").and_then(Value::as_str) {
                out.push_str(role);
                out.push_str(": ");
            }
            // A message or a message part. Other objects (tool arguments) keep every key.
            let wrapper = m.contains_key("role") || BODY.iter().any(|k| m.contains_key(*k));
            for (k, x) in m {
                if k == "role" || (wrapper && SKIP.contains(&k.as_str())) {
                    continue;
                }
                let scalar = !(x.is_array() || x.is_object() || x.is_null() || x.as_str().is_some_and(|s| parse_json(s).is_some()));
                if scalar && !BODY.contains(&k.as_str()) {
                    out.push_str(k);
                    out.push_str(": ");
                }
                write_text(x, out);
            }
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
}

/// A string that holds a JSON object or array (SDKs often send messages as a JSON string).
fn parse_json(s: &str) -> Option<Value> {
    let t = s.trim_start();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    serde_json::from_str::<Value>(s).ok().filter(|v| v.is_object() || v.is_array())
}

pub(crate) fn obj(kvs: Vec<KeyValue>) -> Attrs {
    kvs.into_iter().map(|kv| (kv.key, json_value(kv.value))).collect()
}

fn json_value(v: Option<AnyValue>) -> Value {
    match v.and_then(|v| v.value) {
        None => Value::Null,
        Some(Av::StringValue(s)) => Value::String(s),
        Some(Av::BoolValue(b)) => b.into(),
        Some(Av::IntValue(i)) => i.into(),
        // JSON has no NaN or infinity: keep them as the strings OTLP/JSON uses
        Some(Av::DoubleValue(d)) => serde_json::Number::from_f64(d).map_or_else(
            || Value::String(if d.is_nan() { "NaN" } else if d > 0.0 { "Infinity" } else { "-Infinity" }.into()),
            Value::Number,
        ),
        Some(Av::ArrayValue(a)) => Value::Array(a.values.into_iter().map(|v| json_value(Some(v))).collect()),
        Some(Av::KvlistValue(kv)) => Value::Object(obj(kv.values)),
        Some(Av::BytesValue(b)) => Value::String(hex(&b)),
        Some(Av::StringValueStrindex(_)) => Value::Null, // an index into a profiles string table; not used in traces
    }
}

/// Removes and returns the first of `keys` that holds a string, number or bool. An empty string is dropped.
fn take_str(a: &mut Attrs, keys: &[&str]) -> Option<String> {
    for k in keys {
        match a.remove(*k) {
            Some(Value::String(s)) if !s.is_empty() => return Some(s),
            Some(v @ (Value::Number(_) | Value::Bool(_))) => return Some(v.to_string()),
            Some(Value::String(_)) | Some(Value::Null) | None => {}
            Some(other) => {
                a.insert(k.to_string(), other);
            }
        }
    }
    None
}

/// Removes and returns the first of `keys` that holds a count (a whole number >= 0, also as a string).
fn take_count(a: &mut Attrs, keys: &[&str]) -> Option<u64> {
    for k in keys {
        let n = match a.get(*k) {
            Some(Value::Number(n)) => n.as_u64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && (0.0..1.8e19).contains(f)).map(|f| f as u64)),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        if n.is_some() {
            a.remove(*k);
            return n;
        }
    }
    None
}

/// Removes and returns the first of `keys` that is set (not null, not "").
fn take_any(a: &mut Attrs, keys: &[&str]) -> Option<Value> {
    keys.iter().find_map(|k| match a.remove(*k) {
        Some(Value::Null) | None => None,
        Some(Value::String(s)) if s.is_empty() => None,
        v => v,
    })
}

/// OpenLLMetry's flat messages: `gen_ai.prompt.0.role`, `gen_ai.prompt.0.content`, ... -> `[{"role", "content"}]`.
fn take_numbered(a: &mut Attrs, prefix: &str) -> Option<Value> {
    let index = |k: &str| k.strip_prefix(prefix)?.split_once('.').and_then(|(i, rest)| Some((i.parse::<u32>().ok()?, rest.to_owned())));
    let keys: Vec<String> = a.keys().filter(|k| index(k).is_some()).cloned().collect();
    if keys.is_empty() {
        return None;
    }
    let mut items: BTreeMap<u32, Attrs> = BTreeMap::new();
    for k in keys {
        let (i, field) = index(&k)?;
        let v = a.remove(&k)?;
        items.entry(i).or_default().insert(field, v);
    }
    Some(Value::Array(items.into_values().map(Value::Object).collect()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hex_id(b: &[u8], len: usize) -> Option<String> {
    (b.len() == len && b.iter().any(|x| *x != 0)).then(|| hex(b))
}

fn ms(ns: u64) -> i64 {
    (ns / 1_000_000) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry_proto::tonic::trace::v1::{span::Event, Status as OtelStatus};

    fn kv(k: &str, v: Value) -> KeyValue {
        let value = match v {
            Value::String(s) => Av::StringValue(s),
            Value::Bool(b) => Av::BoolValue(b),
            Value::Number(n) if n.is_i64() => Av::IntValue(n.as_i64().unwrap()),
            Value::Number(n) => Av::DoubleValue(n.as_f64().unwrap()),
            other => panic!("test helper: {other}"),
        };
        KeyValue { key: k.into(), value: Some(AnyValue { value: Some(value) }), ..Default::default() }
    }

    fn span(name: &str, attrs: &[(&str, Value)]) -> OtelSpan {
        OtelSpan {
            trace_id: vec![0xab; 16],
            span_id: vec![1, 2, 3, 4, 5, 6, 7, 8],
            name: name.into(),
            kind: 3,
            start_time_unix_nano: 1_700_000_000_123_456_789,
            end_time_unix_nano: 1_700_000_001_000_000_000,
            attributes: attrs.iter().map(|(k, v)| kv(k, v.clone())).collect(),
            ..Default::default()
        }
    }

    fn origin() -> Origin {
        let resource = Resource {
            attributes: vec![
                kv("service.name", json!("support-bot")),
                kv("deployment.environment.name", json!("prod")),
                kv("host.name", json!("box-1")),
            ],
            ..Default::default()
        };
        Origin::new(Some(resource)).with_scope(Some(&InstrumentationScope { name: "my-lib".into(), version: "1.2".into(), ..Default::default() }))
    }

    fn attr<'a>(s: &'a Span, k: &str) -> Option<&'a Value> {
        s.attributes.as_ref().unwrap().get(k)
    }

    #[test]
    fn chat_span_with_current_conventions() {
        let msgs = r#"[{"role":"user","parts":[{"type":"text","content":"Hello\nWhat is the refund policy?"}]}]"#;
        let out = r#"[{"role":"assistant","parts":[{"type":"text","content":"30 days."}],"finish_reason":"stop"}]"#;
        let s = map(
            span(
                "chat gpt-4o",
                &[
                    ("gen_ai.operation.name", json!("chat")),
                    ("gen_ai.provider.name", json!("openai")),
                    ("gen_ai.request.model", json!("gpt-4o")),
                    ("gen_ai.response.model", json!("gpt-4o-2024-08-06")),
                    ("gen_ai.usage.input_tokens", json!(120)),
                    ("gen_ai.usage.output_tokens", json!(7)),
                    ("gen_ai.input.messages", json!(msgs)),
                    ("gen_ai.system_instructions", json!(r#"[{"type":"text","content":"Be brief."}]"#)),
                    ("gen_ai.output.messages", json!(out)),
                    ("gen_ai.conversation.id", json!("conv-9")),
                    ("user.id", json!("u-1")),
                ],
            ),
            &origin(),
        )
        .unwrap();
        assert_eq!(s.trace_id, "ab".repeat(16));
        assert_eq!(s.span_id, "0102030405060708");
        assert_eq!(s.parent_span_id, None);
        assert_eq!((s.started_at, s.ended_at), (1_700_000_000_123, Some(1_700_000_001_000)));
        assert_eq!(s.kind, "model_generation");
        assert_eq!(s.model.as_deref(), Some("gpt-4o-2024-08-06"));
        assert_eq!((s.input_tokens, s.output_tokens), (120, 7));
        assert_eq!(s.session_id.as_deref(), Some("conv-9"));
        assert_eq!(s.user_id.as_deref(), Some("u-1"));
        assert_eq!((s.service.as_deref(), s.environment.as_deref()), (Some("support-bot"), Some("prod")));
        // a real line break, so "What" is its own word in the index
        assert_eq!(s.input, "system: Be brief.\nuser: Hello\nWhat is the refund policy?");
        assert_eq!(s.output, "assistant: 30 days.");
        assert_eq!(s.status, Status::Unset);
        // not mapped: kept
        assert_eq!(attr(&s, "gen_ai.request.model"), Some(&json!("gpt-4o")));
        assert_eq!(attr(&s, "gen_ai.provider.name"), Some(&json!("openai")));
        assert_eq!(attr(&s, "gen_ai.operation.name"), Some(&json!("chat")));
        assert_eq!(attr(&s, "resource"), Some(&json!({"host.name": "box-1"})));
        assert_eq!(attr(&s, "otel.scope.name"), Some(&json!("my-lib")));
        assert_eq!(attr(&s, "magpie.mapping"), Some(&json!(MAPPING_VERSION)));
        // mapped: gone from attributes
        for k in ["gen_ai.response.model", "gen_ai.usage.input_tokens", "gen_ai.input.messages", "user.id", "gen_ai.conversation.id"] {
            assert_eq!(attr(&s, k), None, "{k}");
        }
    }

    #[test]
    fn failing_tool_call_with_exception_event() {
        let mut o = span("execute_tool lookup_order", &[("gen_ai.operation.name", json!("execute_tool")), ("gen_ai.tool.name", json!("lookup_order")), ("gen_ai.tool.call.arguments", json!(r#"{"order_id":"A-17"}"#))]);
        o.parent_span_id = vec![9; 8];
        o.status = Some(OtelStatus { code: 2, message: String::new() });
        o.events = vec![Event {
            time_unix_nano: 1_700_000_000_500_000_000,
            name: "exception".into(),
            attributes: vec![kv("exception.type", json!("TimeoutError")), kv("exception.message", json!("orders API timed out"))],
            ..Default::default()
        }];
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!(s.kind, "tool_call");
        assert_eq!(s.parent_span_id.as_deref(), Some("0909090909090909"));
        assert_eq!(s.status, Status::Error);
        assert_eq!(s.error.as_deref(), Some("TimeoutError: orders API timed out"));
        assert_eq!(s.input, "order_id: A-17");
        assert_eq!(attr(&s, "gen_ai.tool.name"), Some(&json!("lookup_order")));
        let ev = &s.events.unwrap()[0];
        assert_eq!((ev["name"].as_str(), ev["time"].as_i64()), (Some("exception"), Some(1_700_000_000_500)));
        assert_eq!(ev["attributes"]["exception.type"], "TimeoutError");
    }

    #[test]
    fn status_message_wins_and_ok_status_is_not_an_error() {
        let mut o = span("x", &[]);
        o.status = Some(OtelStatus { code: 2, message: "rate limited".into() });
        assert_eq!(map(o, &Origin::default()).unwrap().error.as_deref(), Some("rate limited"));
        let mut o = span("x", &[]);
        o.status = Some(OtelStatus { code: 1, message: String::new() });
        o.events = vec![Event { name: "exception".into(), attributes: vec![kv("exception.message", json!("handled"))], ..Default::default() }];
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.status, s.error), (Status::Ok, None));
        // unset status with an exception event: failed
        let mut o = span("x", &[]);
        o.events = vec![Event { name: "exception".into(), attributes: vec![kv("exception.type", json!("ValueError"))], ..Default::default() }];
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.status, s.error.as_deref(), s.has_error()), (Status::Unset, Some("ValueError"), true));
        // error status with nothing else: error.type
        let mut o = span("x", &[("error.type", json!("timeout"))]);
        o.status = Some(OtelStatus { code: 2, message: String::new() });
        assert_eq!(map(o, &Origin::default()).unwrap().error.as_deref(), Some("timeout"));
    }

    #[test]
    fn prompts_in_events() {
        let mut o = span("chat m", &[]);
        o.parent_span_id = vec![0; 8]; // all zero: no parent
        o.events = vec![Event {
            name: "gen_ai.client.inference.operation.details".into(),
            attributes: vec![
                kv("gen_ai.input.messages", json!(r#"[{"role":"user","parts":[{"type":"text","content":"ping"}]}]"#)),
                kv("gen_ai.output.messages", json!(r#"[{"role":"assistant","parts":[{"type":"text","content":"pong"}]}]"#)),
            ],
            ..Default::default()
        }];
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.parent_span_id, s.input.as_str(), s.output.as_str()), (None, "user: ping", "assistant: pong"));
        let mut o = span("chat m", &[]);
        o.events = vec![
            Event { name: "gen_ai.content.prompt".into(), attributes: vec![kv("gen_ai.prompt", json!("old prompt"))], ..Default::default() },
            Event { name: "gen_ai.content.completion".into(), attributes: vec![kv("gen_ai.completion", json!("old answer"))], ..Default::default() },
        ];
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.input.as_str(), s.output.as_str()), ("old prompt", "old answer"));
    }

    #[test]
    fn agent_span_tokens_are_not_counted_twice() {
        let s = map(span("invoke_agent support", &[("gen_ai.operation.name", json!("invoke_agent")), ("gen_ai.usage.input_tokens", json!(500))]), &Origin::default()).unwrap();
        assert_eq!(s.kind, "agent_run");
        assert_eq!(s.input_tokens, 0);
        assert_eq!(attr(&s, "gen_ai.usage.input_tokens"), Some(&json!(500)));
    }

    #[test]
    fn older_genai_names() {
        let s = map(
            span(
                "openai.chat",
                &[
                    ("gen_ai.operation.name", json!("chat")),
                    ("gen_ai.prompt.0.role", json!("user")),
                    ("gen_ai.prompt.0.content", json!("first question")),
                    ("gen_ai.prompt.1.role", json!("assistant")),
                    ("gen_ai.prompt.1.content", json!("an answer")),
                    ("gen_ai.completion.0.content", json!("final answer")),
                    ("gen_ai.usage.prompt_tokens", json!(10)),
                    ("gen_ai.usage.completion_tokens", json!("3")),
                    ("gen_ai.prompt.name", json!("support-template")), // a prompt template name, not a message
                ],
            ),
            &Origin::default(),
        )
        .unwrap();
        assert_eq!(s.input, "user: first question\nassistant: an answer");
        assert_eq!(s.output, "final answer");
        assert_eq!((s.input_tokens, s.output_tokens), (10, 3));
        assert_eq!(attr(&s, "gen_ai.prompt.name"), Some(&json!("support-template")));

        let mut o = span("chat m", &[]);
        o.events = vec![
            Event { name: "gen_ai.user.message".into(), attributes: vec![kv("content", json!("hi there"))], ..Default::default() },
            Event { name: "gen_ai.choice".into(), attributes: vec![kv("index", json!(0)), kv("message", json!(r#"{"role":"assistant","content":"hello"}"#))], ..Default::default() },
        ];
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.kind.as_str(), s.input.as_str(), s.output.as_str()), ("model_generation", "user: hi there", "assistant: hello"));
        assert_eq!(s.events.unwrap().as_array().unwrap().len(), 2); // events are kept as well
    }

    #[test]
    fn vercel_ai_sdk() {
        let inner = map(
            span(
                "ai.generateText.doGenerate",
                &[
                    ("ai.operationId", json!("ai.generateText.doGenerate")),
                    ("ai.model.id", json!("claude-x")),
                    ("ai.prompt.messages", json!(r#"[{"role":"user","content":[{"type":"text","text":"Where is my parcel?"}]}]"#)),
                    ("ai.response.text", json!("On its way.")),
                    ("ai.usage.promptTokens", json!(12)),
                    ("ai.usage.completionTokens", json!(4)),
                    ("ai.telemetry.metadata.userId", json!("u-7")),
                ],
            ),
            &Origin::default(),
        )
        .unwrap();
        assert_eq!(inner.kind, "model_generation");
        assert_eq!(inner.model.as_deref(), Some("claude-x"));
        assert_eq!((inner.input.as_str(), inner.output.as_str()), ("user: Where is my parcel?", "On its way."));
        assert_eq!((inner.input_tokens, inner.output_tokens, inner.user_id.as_deref()), (12, 4, Some("u-7")));
        let outer = map(span("ai.generateText", &[("ai.operationId", json!("ai.generateText")), ("ai.usage.promptTokens", json!(12))]), &Origin::default()).unwrap();
        assert_eq!((outer.kind.as_str(), outer.input_tokens), ("ai.generateText", 0));
        let tool = map(span("ai.toolCall", &[("ai.operationId", json!("ai.toolCall")), ("ai.toolCall.args", json!(r#"{"id":"P-1","carrier":"dhl"}"#))]), &Origin::default()).unwrap();
        assert_eq!((tool.kind.as_str(), tool.input.as_str()), ("tool_call", "carrier: dhl\nid: P-1"));
    }

    #[test]
    fn openinference() {
        let s = map(
            span(
                "ChatCompletion",
                &[
                    ("openinference.span.kind", json!("LLM")),
                    ("llm.model_name", json!("gpt-x")),
                    ("input.value", json!("plain question")),
                    ("output.value", json!("plain answer")),
                    ("llm.token_count.prompt", json!(5)),
                    ("llm.token_count.completion", json!(2)),
                    ("session.id", json!("s-1")),
                ],
            ),
            &Origin::default(),
        )
        .unwrap();
        assert_eq!((s.kind.as_str(), s.model.as_deref(), s.session_id.as_deref()), ("model_generation", Some("gpt-x"), Some("s-1")));
        assert_eq!((s.input.as_str(), s.output.as_str(), s.input_tokens, s.output_tokens), ("plain question", "plain answer", 5, 2));
        let chain = map(span("chain", &[("openinference.span.kind", json!("CHAIN"))]), &Origin::default()).unwrap();
        assert_eq!(chain.kind, "chain");
    }

    #[test]
    fn plain_otel_spans() {
        let mut o = span("GET /orders", &[("http.request.method", json!("GET"))]);
        o.kind = 2;
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.kind.as_str(), s.input.as_str(), s.model.as_deref()), ("server", "", None));
        assert_eq!(attr(&s, "http.request.method"), Some(&json!("GET")));
        let mut o = span("work", &[]);
        o.kind = 0;
        o.end_time_unix_nano = 0; // still running
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!((s.kind.as_str(), s.ended_at), ("internal", None));
    }

    #[test]
    fn refused_spans() {
        let refuse = |f: &dyn Fn(&mut OtelSpan)| {
            let mut o = span("x", &[]);
            f(&mut o);
            map(o, &Origin::default()).unwrap_err()
        };
        assert!(refuse(&|o| o.trace_id = vec![1; 8]).contains("traceId"));
        assert!(refuse(&|o| o.trace_id = vec![0; 16]).contains("traceId"));
        assert!(refuse(&|o| o.span_id = vec![]).contains("spanId"));
        assert!(refuse(&|o| o.parent_span_id = vec![1; 3]).contains("parentSpanId"));
        assert!(refuse(&|o| o.start_time_unix_nano = 0).contains("startTimeUnixNano"));
        assert!(refuse(&|o| o.end_time_unix_nano = 1).contains("before"));
        let big = span("chat m", &[("gen_ai.usage.input_tokens", json!("18446744073709551615")), ("gen_ai.usage.output_tokens", json!(1))]);
        assert!(map(big, &Origin::default()).unwrap_err().contains("tokens"));
    }

    #[test]
    fn any_value_kinds() {
        let list = AnyValue {
            value: Some(Av::ArrayValue(opentelemetry_proto::tonic::common::v1::ArrayValue {
                values: vec![AnyValue { value: Some(Av::DoubleValue(f64::NAN)) }, AnyValue { value: Some(Av::BytesValue(vec![0xde, 0xad])) }],
            })),
        };
        let a = obj(vec![KeyValue { key: "k".into(), value: Some(list), ..Default::default() }, KeyValue { key: "empty".into(), value: None, ..Default::default() }]);
        assert_eq!(Value::Object(a), json!({"k": ["NaN", "dead"], "empty": null}));
    }
}
