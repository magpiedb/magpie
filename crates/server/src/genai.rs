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
//!
//! And the text that four agent frameworks keep in names of their own (captured from each framework's own exporter,
//! `tests/samples/otlp-*.json`): Claude Code's traces (`user_prompt`, `tool_input`, `response.model_output`,
//! `new_context`, the `tool.output` event), Pydantic AI's agent span (`pydantic_ai.all_messages`, `final_result`),
//! LlamaIndex's events (`LLMChatStartEvent` and the others: `event_text`) and Mastra's own span types
//! (`mastra.<mastra.span.type>.input` and `.output`).
//!
//! Usage (cached and reasoning tokens, time to first token, cost): the names and the rules are at `usage`.
//!
//! And the names of the Langfuse SDK v5 (`langfuse.observation.*`, `langfuse.trace.tags`, `langfuse.environment`;
//! ANU-98), so its spans keep their input, output, model, usage, cost, kind and level: the rules are at `langfuse`.

use std::collections::{BTreeMap, BTreeSet};

use magpiedb::{Span, Status};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::Span as OtelSpan;
use serde_json::{json, Map, Value};

use text::{As, Read, Text};

mod text;

/// Bump when the same OTLP input would give a different Magpie span. 2: usage and cost. 3: the text of Claude Code,
/// Pydantic AI agent runs, LlamaIndex events and Mastra's own spans; an empty text or object in a message makes no
/// line, and `block_type`, `providerOptions` and `providerMetadata` of a message part are left out of its text.
/// 4: the names of the Langfuse SDK (ANU-98); the own cost of a span, `magpie.cost`, and a cost attribute on a tool or
/// retrieval span (ANU-101, `pricing.rs`); the arguments and the result of a tool keep every key, nested values are
/// indented, and `magpie.left_out` names what a message has and its text does not (F171, `text.rs`).
pub const MAPPING_VERSION: u32 = 4;
/// The attribute of a span that names the keys of its messages that had a value and are not in its input or output.
const LEFT_OUT: &str = "magpie.left_out";
/// The GenAI semantic-convention release this mapping follows.
pub const SEMCONV: &str = "semantic-conventions-genai v0.1.0";

pub(crate) type Attrs = Map<String, Value>;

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
// The parts of the two counts. The conventions say that they are INSIDE `gen_ai.usage.input_tokens` and
// `gen_ai.usage.output_tokens` (registry notes of GenAI v0.1.0: "SHOULD include cached tokens", "SHOULD be included
// in"), and Magpie keeps them so.
const CACHE_READ_TOKENS: &[&str] = &[
    "gen_ai.usage.cache_read.input_tokens",        // semconv 1.40 and later
    "gen_ai.usage.cache_read_input_tokens",        // OpenLLMetry, before the dotted names
    "llm.token_count.prompt_details.cache_read",   // OpenInference
    "ai.usage.inputTokenDetails.cacheReadTokens",  // Vercel AI SDK
    "ai.usage.cachedInputTokens",                  // Vercel AI SDK
];
const CACHE_WRITE_TOKENS: &[&str] = &[
    "gen_ai.usage.cache_write.input_tokens",       // GenAI conventions v0.1.0
    "gen_ai.usage.cache_creation.input_tokens",    // semconv 1.40 and 1.41
    "gen_ai.usage.cache_creation_input_tokens",    // OpenLLMetry, before the dotted names
    "llm.token_count.prompt_details.cache_write",  // OpenInference
    "ai.usage.inputTokenDetails.cacheWriteTokens", // Vercel AI SDK
];
const REASONING_TOKENS: &[&str] = &[
    "gen_ai.usage.reasoning.output_tokens",         // semconv 1.41 and later
    "gen_ai.usage.reasoning_tokens",                // OpenLLMetry
    "llm.token_count.completion_details.reasoning", // OpenInference
    "ai.usage.outputTokenDetails.reasoningTokens",  // Vercel AI SDK
    "ai.usage.reasoningTokens",                     // Vercel AI SDK
];
/// Time to first token in seconds (semconv 1.41 and later; the same value as the metric
/// `gen_ai.client.inference.time_to_first_chunk`).
const FIRST_TOKEN_SECONDS: &[&str] = &["gen_ai.response.time_to_first_chunk"];
/// The same in milliseconds: the Vercel AI SDK, on the span or on its `ai.stream.firstChunk` event.
const FIRST_TOKEN_MS: &[&str] = &["ai.response.msToFirstChunk", "ai.stream.msToFirstChunk"];
// Cost in US dollars. The GenAI conventions have no cost attribute. `gen_ai.usage.cost` is what Langfuse reads
// as the total and what OpenLIT sends; the `llm.cost.*` names are OpenInference's.
const COST: &[&str] = &["gen_ai.usage.cost", "llm.cost.total"];
const INPUT_COST: &[&str] = &["llm.cost.prompt"];
const OUTPUT_COST: &[&str] = &["llm.cost.completion"];
const MODEL: &[&str] = &["gen_ai.response.model", "gen_ai.request.model", "llm.model_name", "ai.response.model", "ai.model.id", "langfuse.observation.model.name"];
const USER: &[&str] = &["user.id", "enduser.id", "ai.telemetry.metadata.userId"];
const SESSION: &[&str] = &["session.id", "gen_ai.conversation.id", "ai.telemetry.metadata.sessionId"];
/// Input and output of one span, first found wins. The messages (`MESSAGES`) and `gen_ai.output.messages` are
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
    "langfuse.observation.input", // Langfuse SDK v5: a text, or JSON text
    "user_prompt",  // Claude Code: the prompt of an interaction (`<REDACTED>` without OTEL_LOG_USER_PROMPTS)
    "tool_input",   // Claude Code: the input of a tool, with the detailed tracing
    "full_command", // Claude Code: the command of a Bash tool, with OTEL_LOG_TOOL_DETAILS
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
    "langfuse.observation.output", // Langfuse SDK v5
    "response.model_output", // Claude Code: the answer of a model call, with the detailed tracing
    "final_result",          // Pydantic AI: the output of an agent run
];
/// The messages of a span, read with `gen_ai.system_instructions` in front: the GenAI conventions' input of a model
/// call, then every message of a Pydantic AI agent run as Pydantic AI records it (the answer last; the answer is
/// its output too). Mastra's input of its own spans comes after these (`mastra`).
const MESSAGES: &[&str] = &["gen_ai.input.messages", "pydantic_ai.all_messages"];
/// A text of this value is not text: Claude Code sends the prompt so without OTEL_LOG_USER_PROMPTS. It stays in the
/// attributes.
const REDACTED: &str = "<REDACTED>";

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

/// What one export request may become (D261): at most `spans` spans, and at most `bytes` bytes that the mapping
/// copies (`check`); and at most `items` items in one list (D271, counted before the decode: `budget`).
#[derive(Clone, Copy, Debug)]
pub struct Caps {
    pub spans: u64,
    pub bytes: u64,
    pub items: u64,
}

/// Refuses a request before any copy is made (D261). The mapping copies the attributes of a resource once per scope
/// (`Origin::with_scope`), and then into each span, with the scope's name and version (`map`): a small request with
/// a large resource and many spans or scopes becomes a large batch. `bytes` counts, as protobuf, each span, and for
/// each scope and each span the resource and the scope again. The memory of the mapped spans is some times that
/// (Rust and JSON values around the bytes; not measured). With checked sums: no overflow. Ok: `bytes`.
pub fn check(req: &ExportTraceServiceRequest, caps: Caps) -> Result<u64, String> {
    use prost::Message;
    let (mut spans, mut bytes) = (0u64, 0u64);
    for rs in &req.resource_spans {
        let resource = rs.resource.as_ref().map_or(0, |r| r.encoded_len() as u64);
        bytes = bytes.saturating_add(resource);
        for ss in &rs.scope_spans {
            let scope = ss.scope.as_ref().map_or(0, |s| (s.name.len() + s.version.len()) as u64);
            let each = resource.saturating_add(scope);
            let n = ss.spans.len() as u64;
            spans = spans.saturating_add(n);
            let own = ss.spans.iter().fold(0u64, |sum, s| sum.saturating_add(s.encoded_len() as u64));
            bytes = bytes.saturating_add(each).saturating_add(n.saturating_mul(each)).saturating_add(own);
        }
    }
    if spans > caps.spans {
        return Err(too_many_spans(spans, caps.spans));
    }
    if bytes > caps.bytes {
        return Err(format!(
            "MAPPED_TOO_LARGE: the spans of the request with a copy of their resource and scope each are {bytes} bytes, more than {} (--max-mapped-bytes). Send fewer spans in one request, or a smaller resource",
            caps.bytes
        ));
    }
    Ok(bytes)
}

/// The answer to a request with a list longer than `--max-list-items` (D271): 413 / RESOURCE_EXHAUSTED, which the
/// OTLP spec says not to send again (the same request would never fit).
pub fn list_too_long(items: u64, max: u64) -> String {
    format!("LIST_TOO_LONG: a list in the request has {items} items, more than {max} (--max-list-items): attributes, events, links, values or another list of one message. Send fewer in one list")
}

/// The answer to a request with more spans than `--max-spans-per-request` (also counted before the decode: D269).
pub fn too_many_spans(spans: u64, max: u64) -> String {
    format!("TOO_MANY_SPANS: the request has {spans} spans, more than {max} (--max-spans-per-request). Send fewer in one request")
}

/// The spans of a request that are refused: how many, and the first `KEEP` as lines (`span N: why`: the number in
/// the request, from 0, and the reason; never its name: D262). Only the first are made into text: a reason can be
/// long (the path of a deep value), and 100,000 copies of it took 191 MB (review of the branch, m1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refused {
    pub count: usize,
    pub first: Vec<String>,
}

impl Refused {
    /// The lines kept: the server's answer shows 5 (`MAX_REASONS`), an import keeps 10 problems.
    pub const KEEP: usize = 10;

    /// One more refused span, number `n` of the request.
    pub fn span(&mut self, n: usize, why: &dyn std::fmt::Display) {
        if self.first.len() < Self::KEEP {
            self.first.push(format!("span {n}: {why}"));
        }
        self.count += 1;
    }

    /// One more refused span, with a line of its own.
    pub fn line(&mut self, line: impl FnOnce() -> String) {
        if self.first.len() < Self::KEEP {
            self.first.push(line());
        }
        self.count += 1;
    }
}

/// Every span of one export request as Magpie spans, and the spans that are refused (`Refused`). The one way from an OTLP request to spans: live ingest (`lib.rs`) and the import of OTLP files
/// (`import.rs`) both call it, so a span from a file equals the span that live ingest makes from the same request.
pub fn spans(req: ExportTraceServiceRequest) -> (Vec<Span>, Refused) {
    spans_with(req, &[])
}

/// `spans`, with the spans that the reader of OTLP/JSON refused already (`otlp_json::Read::refused`: their number
/// in the request and why). They are not in `req`; their reasons take their places among the others, so every
/// span keeps its number.
pub fn spans_with(req: ExportTraceServiceRequest, refused_before: &[crate::otlp_json::Refusal]) -> (Vec<Span>, Refused) {
    let (mut spans, mut refused) = (Vec::new(), Refused::default());
    // One number at a time, with no copy of a reason (`Refused::span` makes text of the first only).
    let mut before = refused_before.iter().flat_map(|r| (r.first..r.first + r.count).map(move |n| (n, &*r.why))).peekable();
    // The refused spans whose number comes now.
    let mut flush = |spans: &Vec<Span>, refused: &mut Refused| {
        while let Some((n, why)) = before.next_if(|(n, _)| *n == spans.len() + refused.count) {
            refused.span(n, &why);
        }
    };
    for rs in req.resource_spans {
        let origin = Origin::new(rs.resource);
        for ss in rs.scope_spans {
            let origin = origin.with_scope(ss.scope.as_ref());
            for s in ss.spans {
                flush(&spans, &mut refused);
                let n = spans.len() + refused.count;
                match map(s, &origin) {
                    Ok(s) => spans.push(s),
                    Err(e) => refused.span(n, &e),
                }
            }
        }
    }
    flush(&spans, &mut refused);
    drop(flush);
    for (n, why) in before {
        refused.span(n, &why); // none: every number is below the count
    }
    (spans, refused)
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
    let lf = langfuse(&mut a);
    let events: Vec<Value> = events
        .into_iter()
        .map(|e| json!({"name": e.name, "time": ms(e.time_unix_nano), "attributes": obj(e.attributes)}))
        .collect();

    let kind = span_kind(&a, &name, kind);
    // Agent, workflow and framework spans report the sum of the model calls under them. Counting both would
    // count the same tokens twice in trace totals and sums, so tokens are taken from model calls only.
    // The same holds for the parts of the counts, the cost and the time to first token.
    let mut u = if matches!(kind.as_str(), "model_generation" | "embeddings") { usage(&mut a, &events)? } else { Usage::default() };
    if u.time_to_first_token_ms.is_none() && matches!(kind.as_str(), "model_generation" | "embeddings") {
        // Langfuse: the time of the first token, as a moment; Magpie keeps the time from the start.
        u.time_to_first_token_ms = lf.first_token_at.and_then(|t| u64::try_from(t - started_at).ok());
    }
    let (input_tokens, output_tokens) = (u.input_tokens, u.output_tokens);
    let model = take_str(&mut a, MODEL);
    let user_id = take_str(&mut a, USER).or_else(|| origin.user_id.clone());
    let session_id = take_str(&mut a, SESSION).or_else(|| origin.session_id.clone());
    let tool = kind == "tool_call";
    let (input, left_out) = input_text(&mut a, &events, &name, tool);
    let (output, more) = output_text(&mut a, &events, &name, tool);
    say_left_out(&mut a, left_out, more);

    let (code, message) = status.map_or((0, String::new()), |s| (s.code, s.message));
    let exception = events.iter().find_map(exception_text);
    // Langfuse's level ERROR is an error (with its status message), also when the OTel status is not set.
    let code = if code == 0 && lf.error { 2 } else { code };
    let message = if message.is_empty() { lf.status_message.clone().unwrap_or_default() } else { message };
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
        environment: lf.environment.or_else(|| origin.environment.clone()),
        tags: lf.tags,
        started_at,
        ended_at,
        input_tokens,
        output_tokens,
        cost: u.cost,
        status,
        error,
        input,
        output,
        attributes: Some(Value::Object(a)),
        events: (!events.is_empty()).then_some(Value::Array(events)),
        cache_read_tokens: u.cache_read_tokens,
        cache_write_tokens: u.cache_write_tokens,
        reasoning_tokens: u.reasoning_tokens,
        time_to_first_token_ms: u.time_to_first_token_ms,
        input_cost: u.input_cost,
        output_cost: u.output_cost,
        cost_computed: false, // the store sets it when it computes the cost from its price table
    })
}

/// What the Langfuse names of a span give that is not an attribute (`langfuse`).
#[derive(Default)]
struct Langfuse {
    tags: Vec<String>,
    environment: Option<String>,
    /// Level `ERROR`.
    error: bool,
    status_message: Option<String>,
    /// `langfuse.observation.completion_start_time`, Unix ms.
    first_token_at: Option<i64>,
}

/// The Langfuse SDK v5 names (`langfuse/_client/attributes.py`, 5.3.0), read in place of the GenAI names when those
/// are not set:
/// - `langfuse.observation.usage_details` (JSON text): the token counts. The Langfuse keys (`input`, `output`, and
///   their parts `input_cached_tokens`, `input_cache_read`, `input_cache_creation`, `output_reasoning_tokens`,
///   `output_reasoning`) are separate parts that Langfuse adds up, so a part is added to its count; an OpenAI usage
///   (`prompt_tokens`, `completion_tokens`, `input_tokens`, `output_tokens`, with `*_tokens_details`), which the
///   SDK's OpenAI wrapper passes on, has its parts inside the count. The attribute stays (it may hold more parts).
/// - `langfuse.observation.cost_details` (JSON text, dollars): `total`, or the sum of `input` and `output`.
/// - `langfuse.observation.level` `ERROR` and `.status_message`: an error. `langfuse.trace.tags`: the tags.
///   `langfuse.environment`: the environment. `.completion_start_time` (JSON text of a time): the first token.
/// - `.input`, `.output`, `.model.name` are in `INPUT`, `OUTPUT`, `MODEL`; `.type` in `span_kind`.
/// Usage and cost are read for the types `generation` and `embedding` only (the model calls).
fn langfuse(a: &mut Attrs) -> Langfuse {
    let mut lf = Langfuse::default();
    if !a.keys().any(|k| k.starts_with("langfuse.")) {
        return lf;
    }
    let json = |a: &Attrs, k: &str| a.get(k).and_then(|v| match v {
        Value::String(s) => parse_json(s),
        Value::Object(_) => Some(v.clone()),
        _ => None,
    });
    // Usage and cost only on a model call: the Langfuse SDK takes them for generations and embeddings.
    let model_call = matches!(a.get("langfuse.observation.type").and_then(Value::as_str), Some("generation" | "embedding"));
    if let Some(u) = json(a, "langfuse.observation.usage_details").filter(|u| model_call && u.is_object()) {
        let n = |keys: &[&str]| keys.iter().find_map(|k| u.get(*k).and_then(Value::as_u64));
        let nested = |outer: &[&str], inner: &str| outer.iter().find_map(|o| u.get(*o)?.get(inner)?.as_u64());
        let native = (n(&["input"]), n(&["output"]));
        let cache_read = n(&["input_cached_tokens", "input_cache_read", "cache_read_input_tokens"]).or_else(|| nested(&["prompt_tokens_details", "input_tokens_details"], "cached_tokens"));
        let cache_write = n(&["input_cache_creation", "cache_creation_input_tokens"]);
        let reasoning = n(&["output_reasoning_tokens", "output_reasoning"]).or_else(|| nested(&["completion_tokens_details", "output_tokens_details"], "reasoning_tokens"));
        let input = match native.0 {
            Some(i) => Some(i.saturating_add(cache_read.unwrap_or(0)).saturating_add(cache_write.unwrap_or(0))),
            None => n(&["prompt_tokens", "input_tokens"]),
        };
        let output = match native.1 {
            Some(o) => Some(o.saturating_add(reasoning.unwrap_or(0))),
            None => n(&["completion_tokens", "output_tokens"]),
        };
        for (name, v) in [
            ("gen_ai.usage.input_tokens", input),
            ("gen_ai.usage.output_tokens", output),
            ("gen_ai.usage.cache_read.input_tokens", cache_read),
            ("gen_ai.usage.cache_write.input_tokens", cache_write),
            ("gen_ai.usage.reasoning.output_tokens", reasoning),
        ] {
            if let Some(v) = v {
                a.entry(name.to_owned()).or_insert(v.into());
            }
        }
    }
    if let Some(c) = json(a, "langfuse.observation.cost_details").filter(|c| model_call && c.is_object()) {
        let d = |k: &str| c.get(k).and_then(Value::as_f64);
        let total = d("total").or_else(|| match (d("input"), d("output")) {
            (None, None) => None,
            (i, o) => Some(i.unwrap_or(0.0) + o.unwrap_or(0.0)),
        });
        for (name, v) in [("gen_ai.usage.cost", total), ("llm.cost.prompt", d("input")), ("llm.cost.completion", d("output"))] {
            if let Some(v) = v.and_then(serde_json::Number::from_f64) {
                a.entry(name.to_owned()).or_insert(Value::Number(v));
            }
        }
    }
    lf.error = a.get("langfuse.observation.level").and_then(Value::as_str).is_some_and(|l| l.eq_ignore_ascii_case("error"));
    if lf.error {
        lf.status_message = take_str(a, &["langfuse.observation.status_message"]);
    }
    lf.environment = take_str(a, &["langfuse.environment"]);
    if let Some(Value::Array(tags)) = a.remove("langfuse.trace.tags") {
        lf.tags = tags.into_iter().filter_map(|t| t.as_str().map(str::to_owned)).filter(|t| !t.is_empty()).collect();
    }
    // A JSON text of a time (`"\"2026-12-10T10:00:00.250000+00:00\""`), or the time itself.
    lf.first_token_at = a.get("langfuse.observation.completion_start_time").and_then(Value::as_str).and_then(|t| {
        let t = t.trim();
        let t = if t.starts_with('"') { magpiedb::internals::plain_json(t).ok()?.as_str()?.to_owned() } else { t.to_owned() };
        crate::auth::parse_end(&t).ok()
    });
    lf
}

/// What a model call says about its tokens, its cost and its first token.
#[derive(Default)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    reasoning_tokens: u64,
    time_to_first_token_ms: Option<u64>,
    cost: Option<f64>,
    input_cost: Option<f64>,
    output_cost: Option<f64>,
}

/// The usage of a model call, from its attributes (taken out of `a`) and events.
///
/// Tokens. Magpie's `input_tokens` is every input token, the cached ones too, and `output_tokens` is every output
/// token, the reasoning ones too: the rule of the conventions. A sender that follows it gives parts that are not
/// above their whole. When a part IS above its whole, the sender left the parts out of the count (Anthropic's API
/// reports its input tokens without the cached ones, Google's its output tokens without the thinking ones, and
/// some instrumentations pass that on). Then the parts are added to the count, and the count as it came stays in
/// the attributes as `magpie.usage.input_tokens_reported` / `magpie.usage.output_tokens_reported`. A sender that
/// leaves the parts out while they are smaller than the count cannot be told from one that follows the rule: its
/// counts are taken as they are.
///
/// Time to first token: seconds in `gen_ai.response.time_to_first_chunk`, milliseconds in the Vercel AI SDK's
/// names, on the span or on its `ai.stream.firstChunk` event. Kept as whole milliseconds.
///
/// Cost: dollars, when the sender gives one. A cost that is not a number from 0 to 1.8e10 is left in the
/// attributes and not taken. (With no cost, the store computes one from its price table, if it has one.)
fn usage(a: &mut Attrs, events: &[Value]) -> Result<Usage, String> {
    let mut u = Usage {
        input_tokens: take_count(a, INPUT_TOKENS).unwrap_or(0),
        output_tokens: take_count(a, OUTPUT_TOKENS).unwrap_or(0),
        cache_read_tokens: take_count(a, CACHE_READ_TOKENS).unwrap_or(0),
        cache_write_tokens: take_count(a, CACHE_WRITE_TOKENS).unwrap_or(0),
        reasoning_tokens: take_count(a, REASONING_TOKENS).unwrap_or(0),
        cost: take_dollars(a, COST),
        input_cost: take_dollars(a, INPUT_COST),
        output_cost: take_dollars(a, OUTPUT_COST),
        ..Default::default()
    };
    let too_big = || "the token counts do not fit in 64 bits".to_string();
    let cached = u.cache_read_tokens.checked_add(u.cache_write_tokens).ok_or_else(too_big)?;
    if cached > u.input_tokens {
        a.insert("magpie.usage.input_tokens_reported".into(), u.input_tokens.into());
        u.input_tokens = u.input_tokens.checked_add(cached).ok_or_else(too_big)?;
    }
    if u.reasoning_tokens > u.output_tokens {
        a.insert("magpie.usage.output_tokens_reported".into(), u.output_tokens.into());
        u.output_tokens = u.output_tokens.checked_add(u.reasoning_tokens).ok_or_else(too_big)?;
    }
    if u.input_tokens.checked_add(u.output_tokens).is_none() {
        return Err("input + output tokens do not fit in 64 bits".into());
    }
    // Whole milliseconds (the SDKs send fractions of them too). A time below 0 or not a number is not taken.
    let ms = |ms: f64| (0.0..1.8e19).contains(&ms).then(|| ms.round() as u64);
    u.time_to_first_token_ms = take_number(a, FIRST_TOKEN_SECONDS, |s| ms(s * 1000.0)).or_else(|| take_number(a, FIRST_TOKEN_MS, ms)).or_else(|| {
        let e = events.iter().find(|e| e["name"] == "ai.stream.firstChunk")?;
        FIRST_TOKEN_MS.iter().find_map(|k| e["attributes"].get(*k)?.as_f64().and_then(ms))
    });
    Ok(u)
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
    // Langfuse SDK v5: the type of an observation.
    if let Some(t) = a.get("langfuse.observation.type").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return match t {
            "generation" => "model_generation".into(),
            "embedding" => "embeddings".into(),
            "tool" => "tool_call".into(),
            "agent" => "agent_run".into(),
            _ => t.to_ascii_lowercase(), // span, chain, retriever, evaluator, guardrail, event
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

/// How the value of an attribute of `INPUT` or `OUTPUT` is read, on a tool span or another. The name says it where it
/// can: what is in a text (`ai.response.text`) is data, also when it looks like a message.
fn read_as(a: &Attrs, key: &str, tool: bool) -> As {
    match key {
        "gen_ai.prompt" | "gen_ai.completion" if !tool && a.contains_key("langsmith.span.kind") => As::Call,
        "ai.prompt" if !tool => As::Call,
        "ai.prompt.messages" => As::Messages,
        "ai.response.toolCalls" => As::Content,
        "gen_ai.tool.call.result" | "ai.toolCall.result" | "ai.toolCall.output" => As::Result,
        "gen_ai.tool.call.arguments" | "ai.toolCall.args" | "ai.toolCall.input" | "tool_input" | "full_command" => As::Data,
        "gen_ai.retrieval.query.text" | "ai.response.text" | "ai.response.object" | "final_result" | "user_prompt" => As::Data,
        "output.value" | "langfuse.observation.output" if tool => As::Result,
        _ if tool => As::Data,
        _ => As::Any,
    }
}

fn read(v: &Value, how: As) -> Read {
    Text::of(|t| t.add(v, how))
}

/// The input and the output of a run of LangSmith: of a tool (data), or another run (messages or data).
/// What is not in them goes into `attributes`.
pub(crate) fn run_texts(input: &Value, output: &Value, tool: bool, attributes: &mut Attrs) -> (String, String) {
    let (arguments, result) = if tool { (As::Data, As::Result) } else { (As::Call, As::Call) };
    let ((input, left_out), (output, more)) = (read(input, arguments), read(output, result));
    say_left_out(attributes, left_out, more);
    (input, output)
}

fn say_left_out(a: &mut Attrs, mut left_out: BTreeSet<String>, more: BTreeSet<String>) {
    left_out.extend(more);
    if !left_out.is_empty() {
        a.insert(LEFT_OUT.into(), left_out.into_iter().collect());
    }
}

fn input_text(a: &mut Attrs, events: &[Value], name: &str, tool: bool) -> Read {
    let msgs = take_any(a, MESSAGES).map(|v| (v, As::Messages)).or_else(|| mastra(a, "input"));
    let system = take_any(a, &["gen_ai.system_instructions"]);
    if msgs.is_some() || system.is_some() {
        return with_system(system, msgs);
    }
    if let Some((k, v)) = take_first(a, INPUT) {
        return read(&v, read_as(a, k, tool));
    }
    if let Some(mut v) = take_numbered(a, "gen_ai.prompt.") {
        // An attribute holds no list, so OpenLLMetry sends a content that is a list of parts as JSON text. The content of
        // a tool is its result: data.
        let said = v.as_array_mut().into_iter().flatten().filter(|m| !matches!(m["role"].as_str(), Some("tool" | "function")));
        for content in said.filter_map(|m| m.get_mut("content")) {
            if let Some(parts) = content.as_str().and_then(parse_json).filter(text::content_parts) {
                *content = parts;
            }
        }
        return read(&v, As::Messages);
    }
    // The text of an event, with nothing of `left_out`: the event stays on the span whole.
    let whole = events.iter().find_map(|e| {
        let at = &e["attributes"];
        Some(match e["name"].as_str().unwrap_or_default() {
            "gen_ai.client.inference.operation.details" => {
                let msgs = at.get("gen_ai.input.messages").cloned().map(|v| (v, As::Messages));
                with_system(at.get("gen_ai.system_instructions").cloned(), msgs).0
            }
            "gen_ai.content.prompt" => read(&at["gen_ai.prompt"], As::Any).0,
            n => {
                let (v, how) = event_text(n, at, false)?;
                read(&v, how).0
            }
        })
    });
    if let Some(text) = whole {
        return (text, BTreeSet::new());
    }
    let (text, _) = Text::of(|out| {
        for e in events {
            // semconv 1.27 to 1.36: one event per message
            if let Some(n @ ("gen_ai.system.message" | "gen_ai.user.message" | "gen_ai.assistant.message" | "gen_ai.tool.message")) = e["name"].as_str() {
                out.add_message(&e["attributes"], Some(&n["gen_ai.".len()..n.len() - ".message".len()]));
            }
        }
    });
    if text.is_empty() {
        if let Some(v) = claude_code_context(a, name, false) {
            return read(&v, As::Any);
        }
    }
    (text, BTreeSet::new())
}

fn output_text(a: &mut Attrs, events: &[Value], name: &str, tool: bool) -> Read {
    let found = take_any(a, &["gen_ai.output.messages"])
        .map(|v| (v, As::Messages))
        .or_else(|| take_first(a, OUTPUT).map(|(k, v)| (v, read_as(a, k, tool))))
        .or_else(|| mastra(a, "output"))
        .or_else(|| Some((take_numbered(a, "gen_ai.completion.")?, As::Messages)));
    if let Some((v, how)) = found {
        return read(&v, how);
    }
    for e in events {
        let at = &e["attributes"];
        let text = match e["name"].as_str().unwrap_or_default() {
            "gen_ai.client.inference.operation.details" => read(&at["gen_ai.output.messages"], As::Messages).0,
            "gen_ai.content.completion" => read(&at["gen_ai.completion"], As::Any).0,
            "gen_ai.choice" => Text::of(|t| t.add_message(at, None)).0,
            n => match event_text(n, at, true) {
                Some((v, how)) => read(&v, how).0,
                None => continue,
            },
        };
        return (text, BTreeSet::new());
    }
    claude_code_context(a, name, true).map(|v| read(&v, As::Result)).unwrap_or_default()
}

/// Mastra's exporter (`@mastra/otel-exporter`) keeps the input and output of its own span types (an agent run, a
/// step, a processor, ...) in `mastra.<mastra.span.type>.input` and `.output`, as text or as JSON text. Its model
/// call and tool spans have the GenAI names instead. The spans of an agent and a model have messages, or an answer with
/// no role (`{"text": "Hi", "files": []}`); a tool has data; a workflow step or a processor can have both.
fn mastra(a: &mut Attrs, part: &str) -> Option<(Value, As)> {
    let of = a.get("mastra.span.type")?.as_str()?.to_ascii_lowercase();
    let how = match of.as_str() {
        "agent_run" | "model_generation" | "model_step" | "model_chunk" => As::Messages,
        "tool_call" | "mcp_tool_call" if part == "output" => As::Result,
        "tool_call" | "mcp_tool_call" => As::Data,
        _ => As::Any,
    };
    Some((take_any(a, &[format!("mastra.{of}.{part}").as_str()])?, how))
}

/// The text of an event of LlamaIndex's own OpenTelemetry package (`llama-index-observability-otel`): one span
/// event per LlamaIndex event, named after its class, with its fields flattened with dots (`response.message.role`)
/// and a field that is not a plain value as JSON text (`null` for none). Also Claude Code's `tool.output` event
/// (the output of a tool). The input of a step (`output` false) or its output. The events stay on the span.
fn event_text(event: &str, at: &Value, output: bool) -> Option<(Value, As)> {
    let field = |keys: &[&str]| keys.iter().find_map(|k| at.get(*k).filter(|v| !matches!(v.as_str(), Some("" | "null")) && !v.is_null()).cloned());
    let any = |v| (v, As::Any);
    match (event, output) {
        ("LLMChatStartEvent", false) => field(&["messages"]).map(|v| (v, As::Messages)),
        ("LLMCompletionStartEvent", false) => field(&["prompt"]).map(any),
        ("QueryStartEvent" | "SynthesizeStartEvent", false) => field(&["query", "query.query_str"]).map(any),
        ("RetrievalStartEvent", false) => field(&["str_or_query_bundle", "str_or_query_bundle.query_str"]).map(any),
        // the answer's message, flattened: `response.message.role`, `response.message.blocks`, ...
        ("LLMChatEndEvent", true) => {
            let m: Attrs = at
                .as_object()?
                .iter()
                .filter_map(|(k, v)| Some((k.strip_prefix("response.message.")?.to_owned(), v.clone())))
                .filter(|(_, v)| !matches!(v.as_str(), Some("" | "null")))
                .collect();
            (!m.is_empty()).then_some((Value::Object(m), As::Messages))
        }
        ("LLMCompletionEndEvent", true) => field(&["response.text"]).map(any),
        ("LLMPredictEndEvent", true) => field(&["output"]).map(any),
        ("QueryEndEvent" | "SynthesizeEndEvent", true) => field(&["response.response"]).map(any),
        // Claude Code, with OTEL_LOG_TOOL_CONTENT: a Bash or MCP output, a file that was read or written, a diff
        ("tool.output", true) => field(&["output", "content", "diff"]).map(|v| (v, As::Result)),
        _ => None,
    }
}

/// Claude Code's `new_context` (with the detailed tracing) is what a step adds to the conversation: on a tool span
/// the tool's result (an output), on the others the prompt or the new messages of a model call (an input). Read
/// last: `user_prompt` and the `tool.output` event say the same in fewer words.
fn claude_code_context(a: &mut Attrs, name: &str, output: bool) -> Option<Value> {
    (name.starts_with("claude_code.") && (name == "claude_code.tool") == output).then(|| take_any(a, &["new_context"]))?
}

fn with_system(system: Option<Value>, msgs: Option<(Value, As)>) -> Read {
    let (system, mut left_out) = system.map(|v| read(&v, As::Content)).unwrap_or_default();
    let (msgs, more) = msgs.map(|(v, how)| read(&v, how)).unwrap_or_default();
    left_out.extend(more);
    let system = Some(system).filter(|s| !s.is_empty()).map(|s| format!("system: {s}"));
    ([system, Some(msgs).filter(|s| !s.is_empty())].into_iter().flatten().collect::<Vec<_>>().join("\n"), left_out)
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

/// A string that holds a JSON object or array (SDKs often send messages as a JSON string).
fn parse_json(s: &str) -> Option<Value> {
    let t = s.trim_start();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    magpiedb::internals::plain_json(s).ok().filter(|v| v.is_object() || v.is_array())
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

/// Removes and returns the first of `keys` that holds a number (also as a string) that `f` takes.
fn take_number<T>(a: &mut Attrs, keys: &[&str], f: impl Fn(f64) -> Option<T>) -> Option<T> {
    for k in keys {
        let n = match a.get(*k) {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        if let Some(v) = n.and_then(&f) {
            a.remove(*k);
            return Some(v);
        }
    }
    None
}

/// Removes and returns the first of `keys` that holds a cost the store takes: a number from 0 to 1.8e10 dollars.
fn take_dollars(a: &mut Attrs, keys: &[&str]) -> Option<f64> {
    take_number(a, keys, |c| (0.0..=1.8e10).contains(&c).then_some(c))
}

/// `take_first`, only the value.
fn take_any(a: &mut Attrs, keys: &[&str]) -> Option<Value> {
    take_first(a, keys).map(|(_, v)| v)
}

/// Removes and returns the first of `keys` that is set (not null, not ""). A `<REDACTED>` is left where it is.
fn take_first<'k>(a: &mut Attrs, keys: &[&'k str]) -> Option<(&'k str, Value)> {
    keys.iter().find_map(|k| match a.remove(*k)? {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) if s == REDACTED => {
            a.insert(k.to_string(), Value::String(s));
            None
        }
        v => Some((*k, v)),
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

    fn to_text(v: Value) -> String {
        read(&v, As::Any).0
    }

    fn data_text(v: Value) -> String {
        read(&v, As::Data).0
    }

    /// A JSON string of a client with a key that `serde_json` reads in its own way in this build (axum turns the
    /// feature `raw_value` on): the value is the value of the text.
    #[test]
    fn a_json_string_is_read_as_it_is() {
        let text = r#"[{"content":{"$serde_json::private::RawValue":"1"},"role":"user"},{"$serde_json::private::RawValue":"x {","k":2}]"#; // keys in order
        let v = parse_json(text).expect("a JSON list");
        assert_eq!(serde_json::to_string(&v).unwrap(), text);
    }

    /// A tool argument with an empty value keeps its own line: `new_string: old_string: foo` on one line would read
    /// as if `new_string` had the value `old_string: foo` (review of 24c5571b).
    #[test]
    fn an_empty_argument_keeps_its_own_line() {
        let args = json!(r#"{"file_path":"a.txt","new_string":"","old_string":"foo"}"#);
        assert_eq!(to_text(args), "file_path: a.txt\nnew_string: \nold_string: foo");
        assert_eq!(to_text(json!({"cursor": "", "query": "refund"})), "cursor: \nquery: refund");
        // An empty text part (a body key) still writes no line of its own.
        assert_eq!(to_text(json!([{"role": "user", "content": [{"text": ""}, {"text": "hi"}]}])), "user: hi");
    }

    /// The input and output of a tool call with these arguments and this result.
    fn tool(args: Value, result: Value) -> (String, String) {
        let s = map(span("execute_tool update", &[("gen_ai.tool.call.arguments", json!(args.to_string())), ("gen_ai.tool.call.result", json!(result.to_string()))]), &origin()).unwrap();
        (s.input, s.output)
    }

    /// F171: the arguments and the result of a tool are data, never a message. An object with a key `value` was taken
    /// for a message, so `id` went and two updates of different customers had the same input.
    #[test]
    fn a_tool_keeps_every_key_of_its_arguments_and_its_result() {
        let args = json!({"id": "orchard", "value": "Mumbai"});
        assert_eq!(tool(args.clone(), args.clone()), ("id: orchard\nvalue: Mumbai".into(), "id: orchard\nvalue: Mumbai".into()));
        // The keys of a message, which the old list left out or wrote without their name.
        let keys = "content parts text response result arguments value message messages prompt output input type id index finish_reason gen_ai.system gen_ai.provider.name block_type providerOptions providerMetadata role name tool_calls";
        for key in keys.split(' ') {
            let args = json!({(key): "Mumbai", "id": "orchard"});
            let want = if key == "id" { "id: orchard".to_owned() } else { args.as_object().unwrap().iter().map(|(k, v)| format!("{k}: {}", v.as_str().unwrap())).collect::<Vec<_>>().join("\n") };
            assert_eq!(tool(args.clone(), args), (want.clone(), want), "{key}");
        }
        // Nested objects and lists keep their keys and their order; nothing is dropped for being empty.
        let args = json!({
            "customer": {"id": "orchard", "address": {"city": "Mumbai", "zip": 400001}},
            "edits": [{"old_string": "a\nb", "new_string": ""}, {"old_string": "c", "new_string": "d"}],
            "dry_run": false, "note": null, "tags": ["vip", "eu"], "extra": {}, "steps": []
        });
        let want = "customer:\n  address:\n    city: Mumbai\n    zip: 400001\n  id: orchard\ndry_run: false\nedits:\n  - new_string: \n    old_string: a\n      b\n  - new_string: d\n    old_string: c\nextra: {}\nnote: null\nsteps: []\ntags: [\"vip\",\"eu\"]";
        assert_eq!(tool(args.clone(), args.clone()), (want.into(), want.into()));
        // The same when the SDK sends the arguments as a map and not as JSON text, and in the other names of a tool.
        for (name, attrs) in [
            ("execute_tool x", vec![("gen_ai.tool.call.arguments", json!(r#"{"id":"orchard","value":"Mumbai"}"#)), ("gen_ai.tool.call.result", json!(r#"{"id":"orchard","value":"Mumbai"}"#))]),
            ("ai.toolCall", vec![("ai.operationId", json!("ai.toolCall")), ("ai.toolCall.args", json!(r#"{"id":"orchard","value":"Mumbai"}"#)), ("ai.toolCall.result", json!(r#"{"id":"orchard","value":"Mumbai"}"#))]),
            ("x", vec![("openinference.span.kind", json!("TOOL")), ("input.value", json!(r#"{"id":"orchard","value":"Mumbai"}"#)), ("output.value", json!(r#"{"id":"orchard","value":"Mumbai"}"#))]),
            ("x", vec![("langfuse.observation.type", json!("tool")), ("langfuse.observation.input", json!(r#"{"id":"orchard","value":"Mumbai"}"#)), ("langfuse.observation.output", json!(r#"{"id":"orchard","value":"Mumbai"}"#))]),
            ("claude_code.tool", vec![("gen_ai.operation.name", json!("execute_tool")), ("tool_input", json!(r#"{"id":"orchard","value":"Mumbai"}"#)), ("new_context", json!(r#"{"id":"orchard","value":"Mumbai"}"#))]),
        ] {
            let s = map(span(name, &attrs), &origin()).unwrap();
            assert_eq!((s.input.as_str(), s.output.as_str()), ("id: orchard\nvalue: Mumbai", "id: orchard\nvalue: Mumbai"), "{attrs:?}");
        }
    }

    /// What an MCP server gives a tool: a list of text parts. The text is the result; the rest of the answer stays.
    #[test]
    fn the_result_of_an_mcp_tool_reads_as_its_text() {
        let text = json!([{"type": "text", "text": "72 degrees"}]);
        assert_eq!(tool(json!({}), text.clone()), ("{}".into(), "72 degrees".into()));
        assert_eq!(tool(json!({"text": "hi"}), json!({"content": text, "isError": false})), ("text: hi".into(), "content:\n  * 72 degrees\nisError: false".into()));
        let parts = json!([{"type": "text", "text": "72 degrees"}, {"type": "text", "text": "city: Mumbai"}]);
        assert_eq!(tool(json!({}), parts).1, "* 72 degrees\n* |\n  city: Mumbai");
        // One more key, and it is data. And it is the result only at its top.
        assert_eq!(tool(json!({}), json!({"answer": [{"type": "text", "text": "x"}]})).1, "answer:\n  - text: x\n    type: text");
        assert_eq!(tool(json!([1, 2]), json!([{"type": "text", "text": "x", "id": "orchard"}])).1, "- id: orchard\n  text: x\n  type: text");
    }

    /// The same data inside messages: the arguments and the result of a tool call, and a content that is JSON.
    #[test]
    fn data_inside_a_message_keeps_its_keys() {
        let data = json!({"id": "orchard", "value": "Mumbai"});
        let text = |messages: Value| map(span("chat m", &[("gen_ai.input.messages", json!(messages.to_string()))]), &origin()).unwrap();
        let s = text(json!([
            {"role": "user", "parts": [{"type": "text", "content": "move them"}]},
            {"role": "assistant", "parts": [{"type": "tool_call", "id": "call_1", "name": "update", "arguments": data}], "finish_reason": "tool_call"},
            {"role": "tool", "parts": [{"type": "tool_call_response", "id": "call_1", "response": data}]},
            {"role": "assistant", "parts": [{"type": "text", "content": data.to_string()}], "finish_reason": "length"},
        ]));
        assert_eq!(
            s.input,
            "user: move them\nassistant: id: orchard\nvalue: Mumbai\nname: update\ntool: id: orchard\nvalue: Mumbai\nassistant: id: orchard\nvalue: Mumbai\nfinish_reason: length"
        );
        // The random ids of the calls are not in the text. The span says so.
        assert_eq!(attr(&s, "magpie.left_out"), Some(&json!(["id"])));
        // OpenAI's chat format (Langfuse and OpenInference send it), Anthropic's and the AI SDK's.
        let s = text(json!([
            {"role": "assistant", "content": null, "refusal": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "update", "arguments": data.to_string()}}]},
            {"role": "tool", "tool_call_id": "call_1", "content": data.to_string()},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "update", "input": data}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": [{"type": "text", "text": "done"}]}]},
            {"role": "tool", "content": [{"type": "tool-result", "toolCallId": "c1", "toolName": "update", "output": {"type": "json", "value": data}}]},
        ]));
        assert_eq!(
            s.input,
            "assistant: id: orchard\nvalue: Mumbai\nname: update\ntool: id: orchard\nvalue: Mumbai\ntool_call_id: call_1\nassistant: id: orchard\nvalue: Mumbai\nname: update\nuser: done\ntool_use_id: toolu_1\ntool: id: orchard\nvalue: Mumbai\ntoolCallId: c1\ntoolName: update"
        );
    }

    /// A content that is an object, and no part of a message: the result of a tool, or an answer that the SDK has parsed.
    #[test]
    fn an_object_as_content_keeps_its_keys() {
        let text = |role: &str, content: Value| read(&json!([{"role": role, "content": content}]), As::Messages).0;
        for role in ["tool", "assistant"] {
            assert_eq!(text(role, json!({"id": "orchard", "text": "Mumbai", "note": null})), format!("{role}: id: orchard\nnote: null\ntext: Mumbai"));
        }
        let call = json!({"type": "tool_call", "name": "edit", "id": "orchard"});
        assert_eq!(text("assistant", json!([{"type": "text", "text": call}])), "assistant: id: orchard\nname: edit\ntype: tool_call");
        assert_eq!(text("tool", json!([{"id": "orchard", "text": "Mumbai"}])), "tool: - id: orchard\n  text: Mumbai");
        assert_eq!(text("tool", json!([{"type": "text", "text": "Mumbai"}])), "tool: Mumbai");
        assert_eq!(text("user", json!({"parts": [{"text": "hi"}]})), "user: hi");
    }

    /// An attribute that can hold messages or data of any kind (`input.value`, `langfuse.observation.input`, ...): a
    /// message is known by its whole shape, not by one key.
    #[test]
    fn data_with_the_keys_of_a_message_is_data() {
        let text = |v: Value| map(span("step", &[("openinference.span.kind", json!("CHAIN")), ("input.value", json!(v.to_string()))]), &origin()).unwrap().input;
        for (v, want) in [
            (json!({"id": "orchard", "value": "Mumbai"}), "id: orchard\nvalue: Mumbai"),
            (json!({"type": "refund", "index": 3, "output": {"id": "orchard"}}), "index: 3\noutput:\n  id: orchard\ntype: refund"),
            (json!({"type": "text", "id": "orchard", "value": "Mumbai"}), "id: orchard\ntype: text\nvalue: Mumbai"),
            (json!({"role": "admin", "name": "Ana"}), "name: Ana\nrole: admin"),
            (json!({"finish_reason": "stop", "text": "Mumbai"}), "finish_reason: stop\ntext: Mumbai"),
            (json!([{"id": 1, "text": "a"}, {"id": 2, "text": "b"}]), "- id: 1\n  text: a\n- id: 2\n  text: b"),
            // Messages in an envelope (the state of a LangGraph run), and a raw answer of a model.
            (json!({"messages": [{"role": "user", "content": "hi"}, {"type": "ai", "content": "hello", "id": "run-1"}], "thread_id": "t-9"}), "user: hi\nai: hello\nthread_id: t-9"),
            (
                json!({"id": "chatcmpl-1", "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "hi"}, "finish_reason": "stop"}], "usage": {"total_tokens": 3}}),
                "assistant: hi\nid: chatcmpl-1\nmodel: m\ntotal_tokens: 3",
            ),
            (json!({"input": [{"role": "user", "content": "a"}], "output": [{"role": "assistant", "content": "b"}]}), "input:\nuser: a\noutput:\nassistant: b"),
        ] {
            assert_eq!(text(v.clone()), want, "{v}");
        }
    }

    /// A part that is no plain text says what it is, and a part of a kind that we do not know keeps every key.
    #[test]
    fn a_part_of_a_message_says_its_kind() {
        let text = |part: Value| to_text(json!([{"role": "assistant", "parts": [part, {"type": "text", "content": "end"}]}]));
        for (part, want) in [
            (json!({"type": "reasoning", "content": "think first"}), "assistant: reasoning: think first\nend"),
            (json!({"type": "thinking", "thinking": "think first"}), "assistant: thinking: think first\nend"),
            (json!({"type": "refusal", "content": "no"}), "assistant: refusal: no\nend"),
            (json!({"type": "uri", "modality": "image", "uri": "https://a.example/b.png"}), "assistant: modality: image\nuri: https://a.example/b.png\nend"),
            (json!({"type": "widget", "id": "w-1", "content": "hello"}), "assistant: content: hello\nid: w-1\ntype: widget\nend"),
            (json!({"type": "tool-result", "toolName": "t", "output": {"type": "error-text", "value": "no such id"}}), "assistant: * error: no such id\ntoolName: t\nend"),
        ] {
            assert_eq!(text(part.clone()), want, "{part}");
        }
    }

    /// The review of F171, point 1: an answer of a model that is JSON text is data, also when it looks like a part of a
    /// message. The OpenAI SDK sends it with the old events and with `gen_ai.output.messages`.
    #[test]
    fn a_text_answer_that_looks_like_a_tool_call_is_data() {
        let answer = |id: &str| json!({"type": "tool_call", "name": "edit", "id": id, "args": {"column": "city"}}).to_string();
        let output = |answer: String| {
            let new = json!([{"role": "assistant", "parts": [{"type": "text", "content": answer}], "finish_reason": "stop"}]).to_string();
            let chat = json!({"id": "chatcmpl-1", "choices": [{"index": 0, "message": {"role": "assistant", "content": answer}, "finish_reason": "stop"}]}).to_string();
            let mut old = span("chat m", &[("gen_ai.operation.name", json!("chat"))]);
            let message = json!({"role": "assistant", "content": answer}).to_string();
            old.events = vec![Event { name: "gen_ai.choice".into(), attributes: vec![kv("index", json!(0)), kv("finish_reason", json!("stop")), kv("message", json!(message))], ..Default::default() }];
            [
                span("chat m", &[("gen_ai.output.messages", json!(new))]),
                span("ai.generateText.doGenerate", &[("ai.operationId", json!("ai.generateText.doGenerate")), ("ai.response.text", json!(answer))]),
                span("chat m", &[("gen_ai.completion.0.role", json!("assistant")), ("gen_ai.completion.0.content", json!(answer))]),
                span("chat m", &[("openinference.span.kind", json!("LLM")), ("output.value", json!(chat))]),
                span("chat m", &[("langfuse.observation.type", json!("generation")), ("langfuse.observation.output", json!(answer))]),
                old,
            ]
            .map(|s| map(s, &origin()).unwrap())
        };
        for (a, b) in output(answer("orchard")).iter().zip(&output(answer("harbour"))) {
            assert!(a.output.contains("orchard") && b.output.contains("harbour") && a.output != b.output, "{}\n{:?}", a.output, a.attributes);
            assert!(a.output.contains("type: tool_call"), "{}", a.output);
        }
    }

    /// Point 2: `{"type": "text", "text": ..}` in the arguments of a tool is an argument. Only the result of an MCP
    /// server is unwrapped, at its top.
    #[test]
    fn a_text_part_in_the_arguments_of_a_tool_is_an_argument() {
        let inputs = |args: Value| {
            let call = json!([{"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "find", "input": args}]}]).to_string();
            let gemini = json!([{"role": "model", "parts": [{"functionCall": {"name": "find", "args": args}}]}]).to_string();
            let answer = json!({"id": "msg_1", "type": "message", "role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "find", "input": args}], "stop_reason": "tool_use"}).to_string();
            let args = args.to_string();
            [
                span("execute_tool find", &[("gen_ai.tool.call.arguments", json!(args))]),
                span("find", &[("openinference.span.kind", json!("TOOL")), ("input.value", json!(args))]),
                span("find", &[("langfuse.observation.type", json!("tool")), ("langfuse.observation.input", json!(args))]),
                span("find", &[("langfuse.observation.type", json!("span")), ("langfuse.observation.input", json!(args))]),
                span("chat m", &[("gen_ai.input.messages", json!(call))]),
                span("chat m", &[("gen_ai.input.messages", json!(gemini))]),
                span("chat m", &[("openinference.span.kind", json!("LLM")), ("input.value", json!(answer))]),
            ]
            .map(|s| map(s, &origin()).unwrap().input)
            .into_iter()
            .chain([run_texts(&serde_json::from_str(&args).unwrap(), &Value::Null, true, &mut Attrs::new()).0])
            .collect::<Vec<_>>()
        };
        for (one, other) in [
            (json!({"query": {"type": "text", "text": "orchard"}}), json!({"query": "orchard"})),
            (json!({"query": [{"type": "text", "text": "orchard"}]}), json!({"query": "orchard"})),
            (json!({"role": "user", "content": "orchard", "id": "a"}), json!({"role": "user", "content": "orchard", "id": "b"})),
            (json!([{"type": "text", "text": "orchard"}]), json!(["orchard"])),
        ] {
            for (i, (a, b)) in inputs(one.clone()).iter().zip(&inputs(other.clone())).enumerate() {
                // Messages alone are messages, in a span that can hold them.
                if i == 3 && one.get("role").is_some() {
                    continue;
                }
                assert_ne!(a, b, "{i}: {one} and {other}");
            }
        }
    }

    /// Point 3: what the SDK did not set is not in the text of an answer. Anthropic's SDK over OpenInference sends the
    /// answer whole, with its usage.
    #[test]
    fn unset_fields_around_an_answer_are_not_in_its_text() {
        let answer = json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-x", "content": [{"type": "text", "text": "30 days.", "citations": null}],
            "container": null, "stop_details": null, "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"cache_creation": null, "cache_creation_input_tokens": null, "cache_read_input_tokens": null, "inference_geo": null, "input_tokens": 12, "output_tokens": 5, "server_tool_use": null, "service_tier": "standard"}
        });
        let s = map(span("messages", &[("openinference.span.kind", json!("LLM")), ("output.value", json!(answer.to_string()))]), &origin()).unwrap();
        for word in ["cache", "inference", "null", "usage", "server", "sequence", "container", "citations"] {
            assert!(!s.output.contains(word), "{word} is in:\n{}", s.output);
        }
        assert!(s.output.starts_with("assistant: 30 days.\n") && s.output.contains("input_tokens: 12"), "{}", s.output);
    }

    /// The limit of every number in JSON here: an id of 20 digits or more keeps its first 17 digits. Send it as a text.
    #[test]
    fn a_number_keeps_the_digits_that_the_reader_of_json_gives() {
        assert_eq!(data_text(json!(r#"{"id": 18446744073709551615}"#)), "id: 18446744073709551615");
        assert_eq!(data_text(json!(r#"{"id": 12345678901234567890123}"#)), "id: 1.2345678901234568e+22");
        assert_eq!(data_text(json!(r#"{"id": "12345678901234567890123"}"#)), "id: 12345678901234567890123");
    }

    /// JSON in a text in JSON, many times: the text is written as it is after some levels, so the threads of the server
    /// (2 MiB of stack) are enough for what the body limit lets in.
    #[test]
    fn json_in_json_in_json_does_not_need_a_deep_stack() {
        let mut json = "1".to_owned();
        for level in 0..16 {
            json = format!("{}{}{}", "[".repeat(120), if level == 0 { json } else { serde_json::to_string(&json).unwrap() }, "]".repeat(120));
        }
        for how in [As::Data, As::Any, As::Messages] {
            let json = json!(json);
            let (text, _) = std::thread::Builder::new().stack_size(2 << 20).spawn(move || read(&json, how)).unwrap().join().unwrap();
            assert!(text.contains("[[["), "{}", &text[..200]);
        }
    }

    /// The shapes of the messages that the SDKs send beside the conventions: LangChain, OpenAI's two APIs, Gemini.
    #[test]
    fn the_messages_of_the_sdks_read_well() {
        let text = |v: Value| to_text(json!(v.to_string()));
        for (v, want) in [
            // LangChain: `message_to_dict`, a list of lists, a tool call and its result.
            (json!({"messages": [[{"type": "system", "data": {"content": "Be brief.", "type": "system"}}, {"type": "human", "data": {"content": "hi", "additional_kwargs": {}, "type": "human"}}]]}), "system: Be brief.\nhuman: hi"),
            (
                json!({"messages": [{"type": "ai", "content": "", "tool_calls": [{"name": "update", "args": {"id": "orchard"}, "id": "c1", "type": "tool_call"}]}, {"type": "tool", "content": "{\"id\":\"orchard\"}", "name": "update", "tool_call_id": "c1", "status": "success"}]}),
                "ai: id: orchard\nname: update\ntool: id: orchard\nname: update\nstatus: success\ntool_call_id: c1",
            ),
            // OpenAI: the Responses API, and a function call of the first API.
            (
                json!([{"type": "reasoning", "id": "rs_1", "summary": [{"type": "summary_text", "text": "look it up"}]}, {"type": "function_call", "call_id": "c1", "name": "update", "arguments": "{\"id\":\"orchard\"}"}, {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "done", "annotations": []}]}]),
                "reasoning: look it up\nid: orchard\ncall_id: c1\nname: update\nassistant: done\nstatus: completed",
            ),
            (json!([{"role": "assistant", "content": null, "function_call": {"name": "update", "arguments": "{\"id\":\"orchard\"}"}}]), "assistant: id: orchard\nname: update"),
            // Gemini and Bedrock: parts with no type.
            (json!([{"role": "user", "parts": [{"text": "hi"}]}, {"role": "model", "parts": [{"functionCall": {"name": "update", "args": {"id": "orchard"}}}]}]), "user: hi\nmodel: id: orchard\nname: update"),
            (json!([{"role": "user", "content": [{"text": "hi"}, {"toolResult": {"toolUseId": "t1", "content": [{"json": {"id": "orchard"}}]}}]}]), "user: hi\n- json:\n    id: orchard\ntoolUseId: t1"),
            // An answer that is JSON text (a structured output) is data, also with one key.
            (json!([{"role": "assistant", "content": "{\"text\":\"hi\",\"id\":\"orchard\"}"}]), "assistant: id: orchard\ntext: hi"),
            (json!([{"role": "assistant", "content": "{\"text\":\"hi\"}"}]), "assistant: text: hi"),
        ] {
            assert_eq!(text(v.clone()), want, "{v}");
        }
    }

    /// What LangChain (1.9.1 of Python, 1.5.4 of JavaScript) and LangGraph write of one run, by its name: the input and
    /// the output.
    const LANGCHAIN_TEXTS: &[(&str, &str, &str)] = &[
        ("plain chat", "human: Where?", "ai: In Mumbai."),
        ("streamed chat", "human: Where?", "AIMessageChunk: In Mumbai.\nchunk_position: last"),
        ("tool call", "system: Be brief.\nhuman: Is it warm?", "ai: city: Mumbai\nname: weather"),
        (
            "after the tool",
            "system: Be brief.\nhuman: Is it warm?\nai: city: Mumbai\nname: weather\ntool: degrees: 31\nname: weather\nstatus: success\ntool_call_id: call_7",
            "ai: It is 31.\nfinish_reason: stop\nmodel_name: fake\ninput_tokens: 12\noutput_tokens: 5\ntotal_tokens: 17",
        ),
        ("an answer of parts", "system: Be brief.\nhuman: Is it warm?", "ai: Yes, warm."),
        ("chain", "past:\nhuman: Hi\nai: Hello.\nquestion: Where?\nwhat: cities", "In Mumbai."),
        ("ChatPromptTemplate", "past:\nhuman: Hi\nai: Hello.\nquestion: Where?\nwhat: cities", "system: You know cities.\nhuman: Hi\nai: Hello.\nhuman: Where?"),
        ("StrOutputParser", "ai: In Mumbai.", "In Mumbai."),
        ("PromptTemplate", "what: it", "Where is it?"),
        ("FakeListLLM", "Where is it?", "In Mumbai."),
        ("text in, text out", "Where?", "In Mumbai."),
        ("graph", "user: Where?", "human: Where?\nai: In Mumbai."),
        ("graph 2", "user: Where?", "human: Where?\nai: In Mumbai."),
        ("answer", "human: Where?", "ai: In Mumbai."),
    ];

    /// The third review of F171, point 1: the runs of LangChain and LangGraph with fake models, as LangSmith's exporter
    /// for OpenTelemetry sends them (`otlp-langchain.json`) and as LangSmith keeps them (`langsmith-langchain.jsonl`,
    /// captured 2026-12-13 with no key; only the metadata is taken out). Their envelopes are messages: a plain chat has
    /// no word of them (`tool`, `kwargs`, `null`).
    #[test]
    fn langchain_runs_are_messages() {
        let mut runs: Vec<(String, String, String, String)> = Vec::new();
        for s in sample(include_str!("../tests/samples/otlp-langchain.json")).into_iter().flatten().filter(|s| s.kind != "tool_call") {
            runs.push(("OTLP".into(), s.name, s.input, s.output));
        }
        for line in include_str!("../tests/samples/langsmith-langchain.jsonl").lines() {
            let run: Value = serde_json::from_str(line).unwrap();
            if run["run_type"] != "tool" {
                let (input, output) = run_texts(&run["inputs"], &run["outputs"], false, &mut Attrs::new());
                runs.push((run["tags"][0].as_str().unwrap().into(), run["name"].as_str().unwrap().into(), input, output));
            }
        }
        let mut seen = BTreeMap::new();
        for (from, name, input, output) in &runs {
            *seen.entry(from.as_str()).or_insert(0) += 1;
            match LANGCHAIN_TEXTS.iter().find(|(n, ..)| n == name) {
                // The chain of JavaScript has no history, and the result of its tool has its version.
                Some((_, i, o)) if from != "javascript" || !matches!(name.as_str(), "chain" | "ChatPromptTemplate" | "after the tool") => assert_eq!((input.as_str(), output.as_str()), (*i, *o), "{from}: {name}"),
                _ => assert!(!input.is_empty() && !output.is_empty(), "{from}: {name}"),
            }
            for word in ["kwargs", "constructor", "null", "invalid", "LLMResult", "[]", "{}"] {
                assert!(!input.contains(word) && !output.contains(word), "{from}: {name}: {word}\n{input}\n{output}");
            }
            assert!(!output.contains("tool") && (!input.contains("tool") || name == "after the tool"), "{from}: {name}\n{input}\n{output}");
        }
        assert_eq!(seen, BTreeMap::from([("OTLP", 21), ("python", 21), ("javascript", 11)]));
    }

    /// An envelope of LangChain loses nothing: a text that is not the content of its message, a call that LangChain could
    /// not read, why the answer ended. And what only looks like one, or is the result of a tool, is data.
    #[test]
    fn a_langchain_envelope_loses_nothing() {
        let message = |kwargs: Value| json!({"lc": 1, "type": "constructor", "id": ["langchain", "schema", "messages", "AIMessage"], "kwargs": kwargs});
        let answer = |g: Value| json!({"generations": [[g]], "llm_output": {"token_usage": {"total_tokens": 17}}, "run": null, "type": "LLMResult"});
        let hi = || message(json!({"type": "ai", "content": "hi", "tool_calls": []}));
        for (v, want) in [
            (answer(json!({"type": "ChatGeneration", "text": "other", "generation_info": {"finish_reason": "length"}, "message": hi()})), "ai: hi\nfinish_reason: length\ntext: other\ntotal_tokens: 17"),
            (
                answer(json!({"type": "ChatGeneration", "text": "", "generation_info": null, "message": message(json!({"type": "ai", "content": "", "invalid_tool_calls": [{"type": "invalid_tool_call", "id": "c8", "name": "weather", "args": "{city: ", "error": "not JSON"}]}))})),
                "ai: args: {city: \nerror: not JSON\nid: c8\nname: weather\ntype: invalid_tool_call\ntotal_tokens: 17",
            ),
            (answer(json!({"text": "other", "message": {"role": "assistant", "tool_calls": [{"name": "t", "args": {}, "id": "c1", "type": "tool_call"}]}})), "assistant: {}\nname: t\ntext: other\ntotal_tokens: 17"),
            // The texts of a content are one text, as LangChain says it: a word can go over the end of a part.
            (answer(json!({"type": "ChatGeneration", "text": "In Mumbai.", "message": message(json!({"type": "ai", "content": [{"type": "text", "text": "In Mum"}, {"type": "text", "text": "bai."}]}))})), "ai: In Mumbai.\ntotal_tokens: 17"),
            (answer(json!({"type": "ChatGeneration", "text": "In Mum\nbai.", "message": message(json!({"type": "ai", "content": "In Mum\nbai."}))})), "ai: In Mum\nbai.\ntotal_tokens: 17"),
            (
                answer(json!({"type": "ChatGeneration", "text": "In Mumbai.", "message": message(json!({"type": "ai", "content": ["In Mum", {"type": "tool_use", "id": "c1", "name": "t", "input": {"city": "Pune"}}, "bai."]}))})),
                "ai: In Mumbai.\ncity: Pune\nname: t\ntotal_tokens: 17",
            ),
            // An answer that is JSON text is data, in the message too.
            (answer(json!({"type": "ChatGeneration", "text": "{\"tool_calls\":[]}", "message": message(json!({"type": "ai", "content": "{\"tool_calls\":[]}"}))})), "ai: tool_calls: []\ntotal_tokens: 17"),
            // As OpenInference writes the history of a chain.
            (
                json!({"question": "Where?", "past": [{"type": "ai", "data": {"content": "hi", "additional_kwargs": {}, "response_metadata": {}, "type": "ai", "id": "lc_1", "name": null, "tool_calls": [], "usage_metadata": null}}]}),
                "past:\nai: hi\nquestion: Where?",
            ),
            // Two lists of messages: their keys say which is which.
            (json!({"input": [hi()], "history": [hi()]}), "history:\nai: hi\ninput:\nai: hi"),
        ] {
            assert_eq!(to_text(json!(v.to_string())), want, "{v}");
        }
        // The answer of a model in the result of a tool, and a list of two texts in data.
        let (_, result) = tool(json!({}), json!({"output": hi()}));
        assert!(result.contains("kwargs:") && result.contains("tool_calls: []"), "{result}");
        assert_eq!(data_text(json!({"messages": [["user", "bob"]]})), "messages:\n  - [\"user\",\"bob\"]");
        assert_eq!(to_text(json!({"members": [["user", "bob"]]})), "members:\n  - [\"user\",\"bob\"]");
    }

    /// The object that an SDK puts around what was said is not in the text, and the span says so. What was said is a text:
    /// JSON in it is data, also when it looks like a message.
    #[test]
    fn what_an_sdk_puts_around_a_call_is_named() {
        let run = |input: Value, output: Value| {
            let mut a = Attrs::new();
            let (input, output) = run_texts(&input, &output, false, &mut a);
            (input, output, a.remove("magpie.left_out").unwrap_or_default())
        };
        assert_eq!(run(json!({"input": "Where?"}), json!({"output": "In Mumbai."})), ("Where?".into(), "In Mumbai.".into(), json!(["input", "output"])));
        assert_eq!(run(json!({"input": "Where?", "lang": "en"}), json!({"output": null})), ("input: Where?\nlang: en".into(), "".into(), Value::Null));
        // A step that gave an empty list, an empty object, or nothing: three outputs.
        assert_eq!([json!([]), json!({}), json!(null)].map(|x| run(json!({"input": "Where?"}), json!({"output": x})).1), ["output: []", "output: {}", ""]);
        // JavaScript: a message with no random id. Its class is named.
        let hi = json!({"lc": 1, "type": "constructor", "id": ["langchain_core", "messages", "HumanMessage"], "kwargs": {"content": "hi", "additional_kwargs": {}}});
        assert_eq!(run(json!({"messages": [[hi]]}), Value::Null), ("human: hi".into(), "".into(), json!(["id"])));
        let answer = json!([{"role": "assistant", "id": "orchard", "content": "hi"}]).to_string();
        assert_eq!(run(Value::Null, json!({"output": answer})).1, "- content: hi\n  id: orchard\n  role: assistant");

        let sdk = |prompt: Value| {
            let s = map(span("ai.generateText", &[("ai.operationId", json!("ai.generateText")), ("ai.prompt", json!(prompt.to_string()))]), &origin()).unwrap();
            (s.input.clone(), attr(&s, "magpie.left_out").cloned())
        };
        assert_eq!(sdk(json!({"prompt": "Where?"})), ("Where?".into(), Some(json!(["prompt"]))));
        assert_eq!(sdk(json!({"system": "Be brief.", "prompt": "Where?"})), ("Where?\nsystem: Be brief.".into(), Some(json!(["prompt"]))));
        assert_eq!(sdk(json!({"system": "Be brief.", "messages": [{"role": "user", "content": "Where?"}]})), ("user: Where?\nsystem: Be brief.".into(), None));
    }

    /// Point 2: OpenLLMetry sends every content as text. The content of a tool is its result: data, also when it looks
    /// like a part of a message; and the content of the others is a list of parts only when every one is of a kind that
    /// it writes there.
    #[test]
    fn a_numbered_content_is_parts_only_when_the_sdk_wrote_them() {
        let input = |role: &str, content: Value| {
            let s = span("chat m", &[("gen_ai.prompt.0.role", json!("user")), ("gen_ai.prompt.0.content", json!("hi")), ("gen_ai.prompt.2.role", json!(role)), ("gen_ai.prompt.2.content", json!(content.to_string()))]);
            map(s, &origin()).unwrap().input
        };
        let call = |id: &str| json!([{"type": "tool_call", "name": "edit", "id": id, "args": {"column": "city"}}]);
        for role in ["tool", "user", "assistant"] {
            let (a, b) = (input(role, call("orchard")), input(role, call("harbour")));
            assert_eq!(a, format!("user: hi\n{role}: - args:\n    column: city\n  id: orchard\n  name: edit\n  type: tool_call"));
            assert_eq!(a.replace("orchard", "harbour"), b);
        }
        let image = json!({"type": "image_url", "image_url": {"url": "https://a.example/b.png"}});
        assert_eq!(input("user", json!([{"type": "text", "text": "Is it warm?"}, image])), "user: hi\nuser: Is it warm?\nimage_url:\n  url: https://a.example/b.png");
        // One other item, and all of it is data.
        assert!(input("user", json!([{"type": "text", "text": "Is it warm?"}, {"type": "row", "id": "orchard"}])).contains("- text: Is it warm?\n  type: text\n- id: orchard"));
        // The result of a tool: the texts of an MCP server, and no other part.
        assert_eq!(input("tool", json!([{"type": "text", "text": "72 degrees"}])), "user: hi\ntool: 72 degrees");
        assert!(input("tool", json!([image])).contains("type: image_url"));
    }

    /// Point 3: a tool of the AI SDK that threw `not found` and one that gave `{"error": "not found"}` are two results.
    #[test]
    fn an_error_of_the_ai_sdk_is_not_a_key_of_data() {
        let next = |kind: &str, value: Value| {
            let result = json!({"type": "tool-result", "toolCallId": "c1", "toolName": "t", "output": {"type": kind, "value": value}});
            map(span("ai.generateText.doGenerate", &[("ai.operationId", json!("ai.generateText.doGenerate")), ("ai.prompt.messages", json!(json!([{"role": "tool", "content": [result]}]).to_string()))]), &origin()).unwrap().input
        };
        let end = "toolCallId: c1\ntoolName: t";
        assert_eq!(next("error-text", json!("not found")), format!("tool: * error: not found\n{end}"));
        assert_eq!(next("json", json!({"error": "not found"})), format!("tool: error: not found\n{end}"));
        assert_eq!(next("error-json", json!({"code": 7})), format!("tool: * error:\n  code: 7\n{end}"));
        assert_eq!(next("json", json!({"error": {"code": 7}})), format!("tool: error:\n  code: 7\n{end}"));
        assert_eq!(next("json", json!({"* error": "not found"})), format!("tool: \"* error\": not found\n{end}"));
    }

    /// Point 4: a text goes through as it is, and not line by line: many short lines cost what one long line costs. (The
    /// best of ten, and a wide limit: it was more than 8 times.)
    #[test]
    fn a_text_of_many_lines_goes_through_as_it_is() {
        let lines = "a line\r\n\n  of text\n".repeat(250_000);
        assert!(data_text(json!(lines)) == lines);
        let one = "a".repeat(lines.len());
        let (lines, one) = (json!(lines), json!(one));
        let best = |v: &Value| (0..10).map(|_| { let t = std::time::Instant::now(); assert!(read(v, As::Data).0.len() > 1_000_000); t.elapsed() }).min().unwrap();
        let (many, one) = (best(&lines), best(&one));
        println!("{many:?} and {one:?}");
        assert!(many < one * 8, "{many:?} for many lines, {one:?} for one");
    }

    /// The text of JSON is not much longer than the JSON: a small request must not become a large span (D261). The
    /// indent of a deep value is what could do it.
    #[test]
    fn the_text_of_deep_data_stays_small() {
        let deep = |inner: &str, n: usize| format!("{}{inner}{}", "[".repeat(n), "]".repeat(n));
        let items = |one: &str, n: usize| vec![one; n].join(",");
        for json in [
            deep(&items("{}", 50_000), 60),
            deep(&items("1", 50_000), 60),
            deep(&items(r#""""#, 50_000), 60),
            deep(&items(r#"{"a":1}"#, 50_000), 60),
            deep(&format!("\"a\\nb\",{}", items(r#""""#, 50_000)), 60),
            format!("{}1{}", r#"{"a":"#.repeat(100), "}".repeat(100)),
        ] {
            let text = data_text(json!(json));
            assert!(text.len() <= 4 * json.len() + 1024, "{} bytes of text from {} of JSON: {}", text.len(), json.len(), &json[..80]);
        }
    }

    fn kv(k: &str, v: Value) -> KeyValue {
        let value = match v {
            Value::String(s) => Av::StringValue(s),
            Value::Bool(b) => Av::BoolValue(b),
            Value::Number(n) if n.is_i64() => Av::IntValue(n.as_i64().unwrap()),
            Value::Number(n) => Av::DoubleValue(n.as_f64().unwrap()),
            // A list of strings (the Langfuse SDK sends `langfuse.trace.tags` so).
            Value::Array(items) => Av::ArrayValue(opentelemetry_proto::tonic::common::v1::ArrayValue {
                values: items.into_iter().map(|i| AnyValue { value: Some(Av::StringValue(i.as_str().unwrap().into())) }).collect(),
            }),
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

    fn chat(attrs: &[(&str, Value)]) -> Span {
        let mut all = vec![("gen_ai.operation.name", json!("chat"))];
        all.extend(attrs.iter().cloned());
        map(span("chat m", &all), &Origin::default()).unwrap()
    }

    /// What `usage` took: input, cache read, cache write, output, reasoning tokens.
    fn tokens(s: &Span) -> (u64, u64, u64, u64, u64) {
        (s.input_tokens, s.cache_read_tokens, s.cache_write_tokens, s.output_tokens, s.reasoning_tokens)
    }

    /// The names of the GenAI conventions v0.1.0, with the numbers of the registry's own examples: the note of
    /// `gen_ai.usage.input_tokens` (100 text tokens of which 40 cached, and 200 image tokens: 300 and 40), and the
    /// example values of the other attributes (cache write 25, output 180, reasoning 50, first chunk after 0.5 s).
    #[test]
    fn usage_of_the_current_conventions() {
        let s = chat(&[
            ("gen_ai.usage.input_tokens", json!(300)),
            ("gen_ai.usage.cache_read.input_tokens", json!(40)),
            ("gen_ai.usage.text.input_tokens", json!(100)),
            ("gen_ai.usage.text.cache_read.input_tokens", json!(40)),
            ("gen_ai.usage.image.input_tokens", json!(200)),
            ("gen_ai.usage.cache_write.input_tokens", json!(25)),
            ("gen_ai.usage.output_tokens", json!(180)),
            ("gen_ai.usage.reasoning.output_tokens", json!(50)),
            ("gen_ai.request.stream", json!(true)),
            ("gen_ai.response.time_to_first_chunk", json!(0.5)),
        ]);
        // The parts are inside the counts: nothing is added.
        assert_eq!(tokens(&s), (300, 40, 25, 180, 50));
        assert_eq!(s.time_to_first_token_ms, Some(500));
        assert_eq!((s.cost, s.input_cost, s.output_cost, s.cost_computed), (None, None, None, false));
        for k in ["gen_ai.usage.cache_read.input_tokens", "gen_ai.usage.cache_write.input_tokens", "gen_ai.usage.reasoning.output_tokens", "gen_ai.response.time_to_first_chunk"] {
            assert_eq!(attr(&s, k), None, "{k}");
        }
        // Not mapped (tokens by kind of content): kept as attributes.
        assert_eq!(attr(&s, "gen_ai.usage.image.input_tokens"), Some(&json!(200)));
        assert_eq!(attr(&s, "magpie.usage.input_tokens_reported"), None);
        s.validate().unwrap();

        // OpenAI's reasoning guide shows this usage of a Responses call: input 75, output 1186 of which 1024
        // reasoning, total 1261. The reasoning tokens are in the output count once.
        let s = chat(&[("gen_ai.usage.input_tokens", json!(75)), ("gen_ai.usage.output_tokens", json!(1186)), ("gen_ai.usage.reasoning.output_tokens", json!(1024))]);
        assert_eq!((tokens(&s), s.input_tokens + s.output_tokens), ((75, 0, 0, 1186, 1024), 1261));
    }

    /// A sender that leaves the parts out of the counts (Anthropic's API reports input tokens without the cached
    /// ones, Google's output tokens without the thinking ones; the numbers here are made up). A part above its
    /// whole shows it: the parts are added, and the count as it came stays in the attributes.
    #[test]
    fn usage_with_the_parts_left_out_of_the_counts() {
        let s = chat(&[
            ("gen_ai.usage.input_tokens", json!(12)),
            ("gen_ai.usage.cache_read.input_tokens", json!(2000)),
            ("gen_ai.usage.cache_creation.input_tokens", json!(300)), // the name of semconv 1.40 and 1.41
            ("gen_ai.usage.output_tokens", json!(20)),
            ("gen_ai.usage.reasoning.output_tokens", json!(100)),
        ]);
        assert_eq!(tokens(&s), (2312, 2000, 300, 120, 100));
        assert_eq!(attr(&s, "magpie.usage.input_tokens_reported"), Some(&json!(12)));
        assert_eq!(attr(&s, "magpie.usage.output_tokens_reported"), Some(&json!(20)));
        s.validate().unwrap();
        // Parts as large as the whole are inside it: all of the input came from the cache.
        let s = chat(&[("gen_ai.usage.input_tokens", json!(500)), ("gen_ai.usage.cache_read.input_tokens", json!(500))]);
        assert_eq!((tokens(&s), attr(&s, "magpie.usage.input_tokens_reported")), ((500, 500, 0, 0, 0), None));
        // Counts that do not fit are refused, not wrapped.
        let big = span("chat m", &[("gen_ai.usage.cache_read.input_tokens", json!("18446744073709551615")), ("gen_ai.usage.cache_write.input_tokens", json!(1))]);
        assert!(map(big, &Origin::default()).unwrap_err().contains("64 bits"));
        let big = span("chat m", &[("gen_ai.usage.input_tokens", json!(5)), ("gen_ai.usage.cache_read.input_tokens", json!("18446744073709551615"))]);
        assert!(map(big, &Origin::default()).unwrap_err().contains("64 bits"));
    }

    /// The names of other instrumentations, as their public sources give them: OpenLLMetry's names with
    /// underscores, OpenInference's `llm.token_count.*` and `llm.cost.*`, the Vercel AI SDK's `ai.usage.*` and
    /// `ai.response.msToFirstChunk`, and `gen_ai.usage.cost`.
    #[test]
    fn usage_names_of_other_instrumentations() {
        let s = chat(&[
            ("gen_ai.usage.input_tokens", json!(1000)),
            ("gen_ai.usage.output_tokens", json!(200)),
            ("gen_ai.usage.cache_read_input_tokens", json!(600)),
            ("gen_ai.usage.cache_creation_input_tokens", json!(100)),
            ("gen_ai.usage.reasoning_tokens", json!(64)),
            ("gen_ai.usage.cost", json!(0.0042)),
        ]);
        assert_eq!((tokens(&s), s.cost, s.input_cost), ((1000, 600, 100, 200, 64), Some(0.0042), None));
        assert_eq!(attr(&s, "gen_ai.usage.cost"), None);

        let s = map(
            span(
                "ChatCompletion",
                &[
                    ("openinference.span.kind", json!("LLM")),
                    ("llm.token_count.prompt", json!(1000)),
                    ("llm.token_count.prompt_details.cache_read", json!(600)),
                    ("llm.token_count.prompt_details.cache_write", json!(100)),
                    ("llm.token_count.completion", json!(200)),
                    ("llm.token_count.completion_details.reasoning", json!(64)),
                    ("llm.cost.prompt", json!(0.0015)),
                    ("llm.cost.completion", json!(0.003)),
                    ("llm.cost.total", json!(0.0045)),
                ],
            ),
            &Origin::default(),
        )
        .unwrap();
        assert_eq!(tokens(&s), (1000, 600, 100, 200, 64));
        assert_eq!((s.cost, s.input_cost, s.output_cost), (Some(0.0045), Some(0.0015), Some(0.003)));

        let ai = |extra: &[(&str, Value)]| {
            let mut a = vec![
                ("ai.operationId", json!("ai.streamText.doStream")),
                ("ai.usage.inputTokens", json!(1000)),
                ("ai.usage.outputTokens", json!(200)),
                ("ai.usage.cachedInputTokens", json!(600)),
                ("ai.usage.inputTokenDetails.cacheReadTokens", json!(600)),
                ("ai.usage.inputTokenDetails.cacheWriteTokens", json!(100)),
                ("ai.usage.reasoningTokens", json!(64)),
            ];
            a.extend(extra.iter().cloned());
            span("ai.streamText.doStream", &a)
        };
        let s = map(ai(&[("ai.response.msToFirstChunk", json!(312.4))]), &Origin::default()).unwrap();
        assert_eq!((s.kind.as_str(), tokens(&s), s.time_to_first_token_ms), ("model_generation", (1000, 600, 100, 200, 64), Some(312)));
        // The time on the event of the first chunk, when the span has none.
        let mut o = ai(&[]);
        o.events = vec![Event { name: "ai.stream.firstChunk".into(), attributes: vec![kv("ai.response.msToFirstChunk", json!(87))], ..Default::default() }];
        assert_eq!(map(o, &Origin::default()).unwrap().time_to_first_token_ms, Some(87));
    }

    /// Usage is taken from model calls only (an agent span repeats the sums of the calls under it), and a value
    /// that is not a count, a cost or a time is left where it is.
    #[test]
    fn usage_that_is_not_taken() {
        let s = map(
            span(
                "invoke_agent support",
                &[
                    ("gen_ai.operation.name", json!("invoke_agent")),
                    ("gen_ai.usage.input_tokens", json!(500)),
                    ("gen_ai.usage.cache_read.input_tokens", json!(400)),
                    ("gen_ai.usage.cost", json!(1.5)),
                    ("gen_ai.response.time_to_first_chunk", json!(0.2)),
                ],
            ),
            &Origin::default(),
        )
        .unwrap();
        assert_eq!((tokens(&s), s.cost, s.time_to_first_token_ms), ((0, 0, 0, 0, 0), None, None));
        assert_eq!(attr(&s, "gen_ai.usage.cache_read.input_tokens"), Some(&json!(400)));
        assert_eq!(attr(&s, "gen_ai.usage.cost"), Some(&json!(1.5)));

        let s = chat(&[
            ("gen_ai.usage.cost", json!(-1.0)),
            ("llm.cost.prompt", json!("a lot")),
            ("llm.cost.completion", json!(2e10)),
            ("gen_ai.response.time_to_first_chunk", json!(-0.5)),
            ("gen_ai.usage.reasoning.output_tokens", json!(1.5)),
        ]);
        assert_eq!((s.cost, s.input_cost, s.output_cost, s.time_to_first_token_ms, s.reasoning_tokens), (None, None, None, None, 0));
        for k in ["gen_ai.usage.cost", "llm.cost.prompt", "llm.cost.completion", "gen_ai.response.time_to_first_chunk", "gen_ai.usage.reasoning.output_tokens"] {
            assert!(attr(&s, k).is_some(), "{k}");
        }
        s.validate().unwrap();
        // A time to first chunk of whole seconds, and one that rounds to whole milliseconds.
        assert_eq!(chat(&[("gen_ai.response.time_to_first_chunk", json!(2))]).time_to_first_token_ms, Some(2000));
        assert_eq!(chat(&[("gen_ai.response.time_to_first_chunk", json!(0.0004))]).time_to_first_token_ms, Some(0));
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

    /// The spans of a captured sample (`tests/samples/otlp-*.json`: one OTLP/JSON request per line, as a framework's
    /// own exporter sent it on 2026-12-06, with a fake model and made-up words: `zorblax` in the prompt, `frobnitz` in
    /// the answer, `quaxle` in the tool result), by trace in the order of the file.
    fn sample(text: &str) -> Vec<Vec<Span>> {
        let mut runs: Vec<Vec<Span>> = Vec::new();
        for line in text.lines() {
            let r = crate::otlp_json::read(line.as_bytes()).unwrap();
            assert!(r.refused.is_empty());
            let (spans, refused) = spans_with(r.req, &r.refused);
            assert_eq!(refused.count, 0);
            for s in spans {
                match runs.iter_mut().find(|run| run[0].trace_id == s.trace_id) {
                    Some(run) => run.push(s),
                    None => runs.push(vec![s]),
                }
            }
        }
        runs
    }

    fn named<'a>(run: &'a [Span], name: &str) -> Vec<&'a Span> {
        run.iter().filter(|s| s.name == name).collect()
    }

    fn one<'a>(run: &'a [Span], name: &str) -> &'a Span {
        let found = named(run, name);
        assert_eq!(found.len(), 1, "{name}");
        found[0]
    }

    fn text(s: &Span) -> (&str, &str) {
        (s.input.as_str(), s.output.as_str())
    }

    /// Claude Code's traces (beta): the CLI 2.1.337 in the Claude Agent SDK 0.2.190 for Python, one prompt, one Bash
    /// call. Run 1 with `OTEL_LOG_USER_PROMPTS`, `OTEL_LOG_TOOL_DETAILS` and `OTEL_LOG_TOOL_CONTENT`; run 2 with these
    /// and the detailed tracing (`ENABLE_BETA_TRACING_DETAILED`); run 3 with none of the three.
    #[test]
    fn claude_code_traces() {
        let runs = sample(include_str!("../tests/samples/otlp-claude-code.json"));
        assert_eq!(runs.iter().map(Vec::len).collect::<Vec<_>>(), [6, 6, 6]);

        let run = &runs[0];
        let agent = one(run, "claude_code.interaction");
        assert_eq!((agent.kind.as_str(), text(agent)), ("agent_run", ("Where is my zorblax parcel?", "")));
        let tool = one(run, "claude_code.tool");
        // the command (`full_command`) in, the output of the `tool.output` event out
        assert_eq!((tool.kind.as_str(), text(tool)), ("tool_call", ("echo the quaxle tool result", "the quaxle tool result")));
        for llm in named(run, "claude_code.llm_request") {
            assert_eq!((llm.kind.as_str(), text(llm), llm.input_tokens, llm.output_tokens), ("model_generation", ("", ""), 30, 12));
        }

        // The detailed tracing adds `new_context` (on the interaction: the prompt again; on a model call: the new
        // messages; on a tool: its result), `tool_input` and `response.model_output`.
        let run = &runs[1];
        let agent = one(run, "claude_code.interaction");
        assert_eq!(text(agent), ("Where is my zorblax parcel?", ""));
        assert_eq!(attr(agent, "new_context"), Some(&json!("[USER PROMPT]\nWhere is my zorblax parcel?")), "the prompt is taken once");
        let llm = named(run, "claude_code.llm_request");
        assert_eq!(text(llm[0]), ("[USER]\nWhere is my zorblax parcel?", ""));
        assert!(llm[1].input.starts_with("[TOOL RESULT: toolu_") && llm[1].input.contains("\nthe quaxle tool result\n"), "{}", llm[1].input);
        assert_eq!(llm[1].output, "the frobnitz answer");
        let tool = one(run, "claude_code.tool");
        assert_eq!(text(tool), ("[TOOL INPUT: Bash]\n{\"command\":\"echo the quaxle tool result\",\"description\":\"Print a word\"}", "the quaxle tool result"));
        // the better sources won; the others stay where they were
        assert_eq!(attr(tool, "full_command"), Some(&json!("echo the quaxle tool result")));
        assert!(attr(tool, "new_context").is_some_and(|v| v.as_str().unwrap().starts_with("[TOOL RESULT: Bash]")));

        // Without OTEL_LOG_USER_PROMPTS the prompt is `<REDACTED>`: not an input.
        let run = &runs[2];
        let agent = one(run, "claude_code.interaction");
        assert_eq!((text(agent), attr(agent, "user_prompt")), (("", ""), Some(&json!("<REDACTED>"))));
        assert!(run.iter().all(|s| s.input.is_empty() && s.output.is_empty()));
    }

    /// Pydantic AI 2.79.0, `Agent.instrument_all()` (instrumentation version 5), `TestModel`, one tool. The chat and
    /// tool spans follow the GenAI conventions; the agent span has the run's messages and its result in names of
    /// its own.
    #[test]
    fn pydantic_ai_agent_run() {
        let runs = sample(include_str!("../tests/samples/otlp-pydantic-ai.json"));
        let run = &runs[0];
        let agent = one(run, "invoke_agent zorblax_agent");
        assert_eq!(agent.kind, "agent_run");
        // `pydantic_ai.all_messages`: every message of the run, as Pydantic AI records it (the answer last), after
        // the system instructions; `final_result`: the output.
        assert_eq!(
            text(agent),
            (
                "system: Be brief.\nuser: Where is my zorblax parcel?\nassistant: code: a\nname: lookup_part\nuser: name: lookup_part\nthe quaxle tool result\nassistant: the frobnitz answer",
                "the frobnitz answer"
            )
        );
        assert_eq!((attr(agent, "pydantic_ai.all_messages"), attr(agent, "final_result")), (None, None));
        assert_eq!((agent.input_tokens, attr(agent, "gen_ai.aggregated_usage.input_tokens")), (0, Some(&json!(114))));
        let chat = named(run, "chat test");
        assert_eq!(text(chat[0]), ("system: Be brief.\nuser: Where is my zorblax parcel?", "assistant: code: a\nname: lookup_part"));
        assert_eq!(chat[1].output, "assistant: the frobnitz answer");
        assert_eq!(text(one(run, "execute_tool lookup_part")), ("code: a", "the quaxle tool result"));
        assert_eq!(run.iter().map(|s| s.input_tokens).sum::<u64>(), 114, "tokens of the model calls only");
    }

    /// LlamaIndex's own OpenTelemetry package (`llama-index-observability-otel` 0.8.0, core 0.14.26): the text is in
    /// span events named after LlamaIndex's events, with their fields flattened (`response.message.blocks`).
    #[test]
    fn llamaindex_events() {
        let runs = sample(include_str!("../tests/samples/otlp-llamaindex.json"));
        let all: Vec<Span> = runs.into_iter().flatten().collect();
        assert_eq!(all.len(), 22);
        let chat = one(&all, "FixedLLM.chat");
        assert_eq!(text(chat), ("system: Be brief.\nuser: Where is my zorblax parcel?", "assistant: the frobnitz answer"));
        assert_eq!(chat.events.as_ref().unwrap().as_array().unwrap().len(), 2, "the events are kept");
        let complete = named(&all, "FixedLLM.complete");
        assert_eq!(text(complete[0]), ("system: Be brief.\nuser: Where is my zorblax parcel?\nassistant: ", "the frobnitz answer"));
        assert!(complete[1].input.contains("The quaxle depot ships parts on Mondays.") && complete[1].input.contains("Query: When does the zorblax depot ship?"));
        assert_eq!(complete[1].output, "the frobnitz answer");
        let q = "When does the zorblax depot ship?";
        assert_eq!(text(one(&all, "RetrieverQueryEngine.query")), (q, "the frobnitz answer"));
        assert_eq!(text(one(&all, "CompactAndRefine.synthesize")), (q, "the frobnitz answer"));
        assert_eq!(text(one(&all, "VectorIndexRetriever.retrieve")), (q, ""));
        assert_eq!(text(one(&all, "FixedLLM.predict")), ("", "the frobnitz answer"));
    }

    /// Mastra's exporter (`@mastra/otel-exporter` 1.6.3, `@mastra/core` 1.87.0, AI SDK 7.1.1 `MockLanguageModelV3`),
    /// one agent run with one tool: the chat and tool spans follow the GenAI conventions, the other spans have
    /// `mastra.<mastra.span.type>.input` and `.output`.
    #[test]
    fn mastra_spans() {
        let runs = sample(include_str!("../tests/samples/otlp-mastra.json"));
        let run = &runs[0];
        assert_eq!(run.len(), 15);
        let agent = one(run, "invoke_agent parcel-agent");
        assert_eq!((agent.kind.as_str(), text(agent)), ("agent_run", ("system: Be brief.\nWhere is my zorblax parcel?", "the frobnitz answer")));
        let generation = one(run, "model_generation mock-model-id");
        assert_eq!(
            text(generation),
            ("system: Be brief.\nuser: Where is my zorblax parcel?", "the frobnitz answer\ncode: a\ntoolCallId: call-1\ntoolName: lookupPart")
        );
        let steps = named(run, "agent_step parcel-agent");
        assert_eq!(text(steps[0]), ("system: Be brief.\nuser: Where is my zorblax parcel?", "code: a\ntoolCallId: call-1\ntoolName: lookupPart"));
        assert_eq!(steps[1].output, "the frobnitz answer");
        assert!(steps[1].input.ends_with("assistant: [tool: lookupPart]\ntool: [tool-result: lookupPart]"), "{}", steps[1].input);
        let processors = named(run, "processor_run Provider History Compat");
        assert_eq!(text(processors[0]), ("system: Be brief.\nuser: Where is my zorblax parcel?\nretryCount: 0\nstepNumber: 0", "shortCircuited: false"));
        assert!(processors[1].input.contains("the quaxle tool result"), "{}", processors[1].input);
        let chunks: Vec<&str> = named(run, "model_chunk parcel-agent").iter().map(|s| s.output.as_str()).collect();
        assert_eq!(chunks, ["toolCallId: call-1\ncode: a\ntoolName: lookupPart", "", "the frobnitz answer"]);
        assert_eq!(text(one(run, "generic parcel-agent")), ("", "toolCount: 1"));
        // Tokens stay on the two chat spans: the run is counted once.
        assert_eq!((agent.input_tokens, generation.input_tokens), (0, 0));
        let tokens: Vec<(&str, u64, u64)> = run.iter().filter(|s| s.input_tokens > 0).map(|s| (s.name.as_str(), s.input_tokens, s.output_tokens)).collect();
        assert_eq!(tokens, [("chat mock-model-id", 30, 12), ("chat mock-model-id", 30, 12)]);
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

    /// The Langfuse SDK v5 names (ANU-98), as `langfuse/_client/attributes.py` 5.3.0 writes them: the input and
    /// output as JSON text, the model, the usage and cost details, the type, user, session, tags, environment, level.
    #[test]
    fn langfuse_names_are_read() {
        let o = span(
            "llm-call",
            &[
                ("langfuse.observation.type", json!("generation")),
                ("langfuse.observation.input", json!(r#"[{"role":"user","content":"where is parcel 4471"}]"#)),
                ("langfuse.observation.output", json!(r#"{"role":"assistant","content":"out for delivery"}"#)),
                ("langfuse.observation.model.name", json!("gpt-4o-mini")),
                ("langfuse.observation.usage_details", json!(r#"{"input": 11, "output": 7, "input_cached_tokens": 4}"#)),
                ("langfuse.observation.cost_details", json!(r#"{"input": 0.0011, "output": 0.0007}"#)),
                ("langfuse.observation.completion_start_time", json!(r#""2023-11-14T22:13:20.250000+00:00""#)),
                ("langfuse.observation.metadata.plan", json!(r#""pro""#)),
                ("user.id", json!("user-1")),
                ("session.id", json!("session-1")),
                ("langfuse.trace.tags", json!(["switch-test", "manual"])),
                ("langfuse.environment", json!("staging")),
            ],
        );
        let s = map(o, &Origin::default()).unwrap();
        assert_eq!(s.kind, "model_generation");
        assert_eq!(s.input, "user: where is parcel 4471");
        assert_eq!(s.output, "assistant: out for delivery");
        assert_eq!(s.model.as_deref(), Some("gpt-4o-mini"));
        // Langfuse's own keys are parts that add up: 11 + 4 cached is the input.
        assert_eq!(tokens(&s), (15, 4, 0, 7, 0));
        assert_eq!((s.input_cost, s.output_cost), (Some(0.0011), Some(0.0007)));
        assert!((s.cost.unwrap() - 0.0018).abs() < 1e-12, "{:?}", s.cost);
        assert_eq!((s.user_id.as_deref(), s.session_id.as_deref(), s.environment.as_deref()), (Some("user-1"), Some("session-1"), Some("staging")));
        assert_eq!(s.tags, ["switch-test", "manual"]);
        // `span()` starts at 1_700_000_000_000 ms: the first token came 250 ms after the start.
        assert_eq!(s.time_to_first_token_ms, Some(127), "the span starts at .123 s, the first token at .250 s");
        assert_eq!(attr(&s, "langfuse.observation.metadata.plan"), Some(&json!(r#""pro""#)), "metadata stays an attribute");

        // The SDK's OpenAI wrapper passes OpenAI's usage on: its parts are inside its counts.
        let s = map(span("OpenAI-generation", &[("langfuse.observation.type", json!("generation")), ("langfuse.observation.usage_details", json!(r#"{"prompt_tokens": 120, "completion_tokens": 30, "total_tokens": 150, "prompt_tokens_details": {"cached_tokens": 100}, "completion_tokens_details": {"reasoning_tokens": 20}}"#))]), &Origin::default()).unwrap();
        assert_eq!(tokens(&s), (120, 100, 0, 30, 20));
        // The GenAI names win when both are there.
        let s = map(span("x", &[("langfuse.observation.type", json!("generation")), ("gen_ai.usage.input_tokens", json!(5)), ("langfuse.observation.usage_details", json!(r#"{"input": 11}"#))]), &Origin::default()).unwrap();
        assert_eq!(s.input_tokens, 5);
    }

    /// The other types, and the level ERROR as an error with its status message; WARNING is not an error.
    #[test]
    fn langfuse_types_and_levels() {
        let kind = |t: &str| map(span("x", &[("langfuse.observation.type", json!(t))]), &Origin::default()).unwrap().kind;
        assert_eq!([kind("tool"), kind("agent"), kind("embedding"), kind("span"), kind("retriever"), kind("guardrail")], ["tool_call", "agent_run", "embeddings", "span", "retriever", "guardrail"]);
        let s = map(span("lookup", &[("langfuse.observation.type", json!("tool")), ("langfuse.observation.level", json!("ERROR")), ("langfuse.observation.status_message", json!("order not found"))]), &Origin::default()).unwrap();
        assert_eq!((s.status, s.error.as_deref()), (Status::Error, Some("order not found")));
        let s = map(span("lookup", &[("langfuse.observation.level", json!("WARNING")), ("langfuse.observation.status_message", json!("slow"))]), &Origin::default()).unwrap();
        assert_eq!((s.status, s.error.clone()), (Status::Unset, None));
        assert_eq!(attr(&s, "langfuse.observation.status_message"), Some(&json!("slow")));
        // Tokens of an agent are not taken (they are the sum of its calls).
        let s = map(span("agent", &[("langfuse.observation.type", json!("agent")), ("langfuse.observation.usage_details", json!(r#"{"input": 11}"#))]), &Origin::default()).unwrap();
        assert_eq!(s.input_tokens, 0);
    }
}
