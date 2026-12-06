//! Deterministic GenAI spans, as an OpenTelemetry SDK sends them, and the span each one must become in the store.
//!
//! A span is a function of (run tag, trace number, span number): the read-back regenerates the expected span from
//! the ids the store gives back, so no copy of what was sent is kept (a run of 100 M spans needs no ledger of texts).
//! The trace id is the run tag (8 bytes) then the trace number (8 bytes, big endian); the span id is 4 bytes of a
//! hash of the trace number then the span number + 1 (4 bytes, big endian). The text is lower-case words of the
//! letters a..y: it never holds a needle of `bench/gen.mjs` (all start with `zq`) or a word of `--needle`.

use crate::common::mix;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use serde_json::{json, Value};
use std::sync::Arc;

pub const MODELS: [&str; 4] = ["proof-model-a", "proof-model-b", "proof-model-c", "proof-model-d"];

/// How the text is sent. `Plain`: a string attribute (`input.value`, `gen_ai.prompt`), stored as it is. `Messages`:
/// the GenAI conventions' `gen_ai.input.messages` / `gen_ai.output.messages` JSON, which the server turns into
/// `role: text` lines (crates/server/README.md "Mapping").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Plain,
    Messages,
}

#[derive(Clone)]
pub struct Gen {
    pub tag: u64,
    pub span_bytes: usize,
    pub spans_per_trace: u32,
    pub base_ms: u64,
    pub users: u64,
    pub shape: Shape,
    pool: Arc<Vec<u8>>,
}

pub struct SpanV {
    pub trace_no: u64,
    pub span_no: u32,
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub parent: Option<[u8; 8]>,
    pub name: &'static str,
    pub op: &'static str,
    pub kind: &'static str,
    pub model: Option<&'static str>,
    pub start_ms: u64,
    pub end_ms: u64,
    pub in_tok: u64,
    pub out_tok: u64,
    pub user: String,
    pub input: String,
    pub output: String,
}

pub fn hex(b: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push(H[(x >> 4) as usize] as char);
        s.push(H[(x & 15) as usize] as char);
    }
    s
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// A word list of 20,000 words of 3 to 9 letters from a..y, and an 8 MiB text of them (Zipf-like: word k with
/// weight 1/(k+1)), made the same way on every machine.
fn pool() -> Vec<u8> {
    let mut words: Vec<Vec<u8>> = Vec::with_capacity(20_000);
    for i in 0..20_000u64 {
        let h = mix(i ^ 0x5EED);
        let len = 3 + (h % 7) as usize;
        words.push((0..len).map(|j| b'a' + (mix(h.wrapping_add(j as u64)) % 25) as u8).collect());
    }
    // cumulative weights for a Zipf-like pick
    let mut cum = Vec::with_capacity(words.len());
    let mut t = 0f64;
    for k in 0..words.len() {
        t += 1.0 / (k as f64 + 1.0);
        cum.push(t);
    }
    let mut out = Vec::with_capacity(8 << 20);
    let mut i = 0u64;
    while out.len() < (8 << 20) {
        let u = (mix(i ^ 0xA11CE) >> 11) as f64 / (1u64 << 53) as f64 * t;
        let k = cum.partition_point(|&c| c < u).min(words.len() - 1);
        out.extend_from_slice(&words[k]);
        out.push(b' ');
        i += 1;
    }
    out
}

impl Gen {
    pub fn new(seed: u64, span_bytes: usize, spans_per_trace: u32, base_ms: u64, shape: Shape) -> Gen {
        Gen { tag: mix(seed ^ 0x7A6_0F_5EED) | 1, span_bytes, spans_per_trace: spans_per_trace.max(1), base_ms, users: 1000, shape, pool: Arc::new(pool()) }
    }

    pub fn trace_id(&self, t: u64) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&self.tag.to_be_bytes());
        b[8..].copy_from_slice(&t.to_be_bytes());
        b
    }
    pub fn span_id(&self, t: u64, s: u32) -> [u8; 8] {
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&((mix(t) as u32) | 1).to_be_bytes());
        b[4..].copy_from_slice(&(s + 1).to_be_bytes());
        b
    }
    /// The (trace number, span number) of ids that this generator made; None for any other id.
    pub fn decode(&self, trace_hex: &str, span_hex: &str) -> Option<(u64, u32)> {
        let t = unhex(trace_hex)?;
        let s = unhex(span_hex)?;
        if t.len() != 16 || s.len() != 8 || t[..8] != self.tag.to_be_bytes() {
            return None;
        }
        let tn = u64::from_be_bytes(t[8..].try_into().ok()?);
        let sn = u32::from_be_bytes(s[4..].try_into().ok()?).checked_sub(1)?;
        (s[..4] == ((mix(tn) as u32) | 1).to_be_bytes()).then_some((tn, sn))
    }

    /// `len` bytes (at most; it ends at a word) of words, chosen by `h`. Starts and ends with a letter.
    pub fn text(&self, h: u64, len: usize) -> String {
        let p = &self.pool;
        let half = p.len() / 2;
        let mut out: Vec<u8> = Vec::with_capacity(len);
        let mut k = 0u64;
        // each round appends one run of whole words from the pool, cut to fit; a word is at most 9 letters
        while len.saturating_sub(out.len()) > 10 {
            let sep = usize::from(!out.is_empty());
            let take = (len - out.len() - sep).min(half - 32);
            let mut o = (mix(h.wrapping_add(k)) % half as u64) as usize;
            while p[o] != b' ' {
                o += 1;
            }
            o += 1; // the first letter of a word
            let mut end = o + take; // at most half + 10 + half - 32 < len of the pool
            while end > o && p[end] != b' ' {
                end -= 1; // p[o..end] ends with a letter, before a space
            }
            if end == o {
                break;
            }
            if sep == 1 {
                out.push(b' ');
            }
            out.extend_from_slice(&p[o..end]);
            k += 1;
        }
        String::from_utf8(out).expect("ascii")
    }

    /// Span `s` of trace `t`, its text `bytes` long in all (input half, output half).
    pub fn span_sized(&self, t: u64, s: u32, bytes: usize) -> SpanV {
        let h = mix(t.wrapping_mul(0x1_0000_0001).wrapping_add(s as u64) ^ self.tag);
        let (name, op, kind, model) = match s {
            0 => ("agent run", "invoke_agent", "agent_run", None),
            s if s % 2 == 1 => ("chat", "chat", "model_generation", Some(MODELS[(h % 4) as usize])),
            _ => ("tool search", "execute_tool", "tool_call", None),
        };
        let start_ms = self.base_ms + t * 7 + s as u64;
        let (in_tok, out_tok) = if kind == "model_generation" { (50 + h % 2000, 10 + (h >> 20) % 500) } else { (0, 0) };
        let in_len = bytes / 2;
        SpanV {
            trace_no: t,
            span_no: s,
            trace_id: self.trace_id(t),
            span_id: self.span_id(t, s),
            parent: (s > 0).then(|| self.span_id(t, 0)),
            name,
            op,
            kind,
            model,
            start_ms,
            end_ms: start_ms + 1 + (h >> 8) % 3000,
            in_tok,
            out_tok,
            user: format!("proof_user_{}", t % self.users),
            input: self.text(h, in_len),
            output: self.text(h ^ 0xFFFF, bytes - in_len),
        }
    }
    pub fn span(&self, t: u64, s: u32) -> SpanV {
        self.span_sized(t, s, self.span_bytes)
    }
    /// Every span of traces `first .. first + n`.
    pub fn traces(&self, first: u64, n: u64) -> Vec<SpanV> {
        (first..first + n).flat_map(|t| (0..self.spans_per_trace).map(move |s| (t, s))).map(|(t, s)| self.span(t, s)).collect()
    }

    /// The text the store must hold for a text that was sent (the server's mapping, README "Mapping").
    pub fn stored_input(&self, v: &SpanV) -> String {
        match self.shape {
            Shape::Plain => v.input.clone(),
            Shape::Messages => format!("user: {}", v.input),
        }
    }
    pub fn stored_output(&self, v: &SpanV) -> String {
        match self.shape {
            Shape::Plain => v.output.clone(),
            Shape::Messages => format!("assistant: {}", v.output),
        }
    }

    /// The span as the store must give it back (`POST /v1/export`, `GET /v1/traces/:id`): the fields compared.
    pub fn expected(&self, v: &SpanV) -> Value {
        json!({
            "traceId": hex(&v.trace_id),
            "spanId": hex(&v.span_id),
            "parentSpanId": v.parent.map(|p| hex(&p)),
            "name": v.name,
            "kind": v.kind,
            "model": v.model,
            "startedAt": v.start_ms,
            "endedAt": v.end_ms,
            "inputTokens": v.in_tok,
            "outputTokens": v.out_tok,
            "userId": v.user,
            "input": self.stored_input(v),
            "output": self.stored_output(v),
        })
    }
}

fn kv(k: &str, v: any_value::Value) -> KeyValue {
    KeyValue { key: k.into(), value: Some(AnyValue { value: Some(v) }), ..Default::default() }
}
fn s(x: &str) -> any_value::Value {
    any_value::Value::StringValue(x.into())
}

fn messages(role: &str, text: &str) -> String {
    json!([{"role": role, "parts": [{"type": "text", "content": text}]}]).to_string()
}

/// The span's OTLP attributes, as (key, value) with the value as JSON (a string or an integer).
fn attributes(g: &Gen, v: &SpanV) -> Vec<(&'static str, Value)> {
    let mut a: Vec<(&'static str, Value)> = vec![("gen_ai.operation.name", json!(v.op)), ("user.id", json!(v.user))];
    match (v.kind, g.shape) {
        ("model_generation", Shape::Plain) => {
            a.push(("gen_ai.prompt", json!(v.input)));
            a.push(("gen_ai.completion", json!(v.output)));
        }
        (_, Shape::Plain) => {
            a.push(("input.value", json!(v.input)));
            a.push(("output.value", json!(v.output)));
        }
        (_, Shape::Messages) => {
            a.push(("gen_ai.input.messages", json!(messages("user", &v.input))));
            a.push(("gen_ai.output.messages", json!(messages("assistant", &v.output))));
        }
    }
    if let Some(m) = v.model {
        a.push(("gen_ai.request.model", json!(m)));
        a.push(("gen_ai.usage.input_tokens", json!(v.in_tok)));
        a.push(("gen_ai.usage.output_tokens", json!(v.out_tok)));
    }
    if v.kind == "tool_call" {
        a.push(("gen_ai.tool.name", json!("search")));
    }
    a
}

/// One OTLP request: one resource, one scope, these spans.
pub fn to_proto(g: &Gen, spans: &[SpanV]) -> ExportTraceServiceRequest {
    let spans = spans
        .iter()
        .map(|v| Span {
            trace_id: v.trace_id.to_vec(),
            span_id: v.span_id.to_vec(),
            parent_span_id: v.parent.map(|p| p.to_vec()).unwrap_or_default(),
            name: v.name.into(),
            kind: 1,
            start_time_unix_nano: v.start_ms * 1_000_000,
            end_time_unix_nano: v.end_ms * 1_000_000,
            attributes: attributes(g, v)
                .into_iter()
                .map(|(k, x)| match x {
                    Value::String(t) => kv(k, any_value::Value::StringValue(t)),
                    Value::Number(n) => kv(k, any_value::Value::IntValue(n.as_i64().expect("int"))),
                    _ => unreachable!(),
                })
                .collect(),
            ..Default::default()
        })
        .collect();
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource { attributes: vec![kv("service.name", s("magpie-proof"))], ..Default::default() }),
            scope_spans: vec![ScopeSpans { scope: Some(InstrumentationScope { name: "magpie-proof".into(), ..Default::default() }), spans, ..Default::default() }],
            ..Default::default()
        }],
    }
}

/// The same request as OTLP/JSON (ids as hex, 64-bit numbers as text).
pub fn to_json(g: &Gen, spans: &[SpanV]) -> String {
    let spans: Vec<Value> = spans
        .iter()
        .map(|v| {
            let attrs: Vec<Value> = attributes(g, v)
                .into_iter()
                .map(|(k, x)| match x {
                    Value::String(t) => json!({"key": k, "value": {"stringValue": t}}),
                    Value::Number(n) => json!({"key": k, "value": {"intValue": n.to_string()}}),
                    _ => unreachable!(),
                })
                .collect();
            let mut o = json!({
                "traceId": hex(&v.trace_id), "spanId": hex(&v.span_id), "name": v.name, "kind": 1,
                "startTimeUnixNano": (v.start_ms * 1_000_000).to_string(), "endTimeUnixNano": (v.end_ms * 1_000_000).to_string(),
                "attributes": attrs,
            });
            if let Some(p) = v.parent {
                o["parentSpanId"] = json!(hex(&p));
            }
            o
        })
        .collect();
    json!({"resourceSpans": [{
        "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "magpie-proof"}}]},
        "scopeSpans": [{"scope": {"name": "magpie-proof"}, "spans": spans}]
    }]})
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_refuse_others() {
        let g = Gen::new(7, 1000, 10, 1_800_000_000_000, Shape::Plain);
        let v = g.span(123_456_789, 9);
        assert_eq!(g.decode(&hex(&v.trace_id), &hex(&v.span_id)), Some((123_456_789, 9)));
        let other = Gen::new(8, 1000, 10, 0, Shape::Plain);
        assert_eq!(other.decode(&hex(&v.trace_id), &hex(&v.span_id)), None);
        assert_eq!(g.decode("51ae14076884e5134d3afcdee845fadb", "05dfd164a0f529a9"), None);
    }

    #[test]
    fn text_is_deterministic_words_without_needles() {
        let g = Gen::new(1, 1000, 10, 0, Shape::Plain);
        let a = g.span(5, 3);
        let b = g.span(5, 3);
        assert_eq!((a.input.clone(), a.output.clone()), (b.input, b.output));
        assert!(a.input.len() <= 500 && a.input.len() > 400, "{}", a.input.len());
        assert!(!a.input.starts_with(' ') && !a.input.ends_with(' '));
        assert!(!a.input.contains('z') && !a.output.contains('z'));
        let big = g.text(99, 20 << 20);
        assert!(big.len() <= 20 << 20 && big.len() > (20 << 20) - 64);
        assert!(!big.contains("  "));
    }
}
