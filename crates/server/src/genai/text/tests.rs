//! What D675 promises, with values made by a machine (F171): two different values of data have two different texts; what
//! differs between two messages is in the text or has its name in `magpie.left_out`; and the messages of the SDKs have
//! no word that 0.1.0 did not show, but the ones of `KEPT`.

use std::collections::{BTreeSet, HashMap};

use opentelemetry_proto::tonic::trace::v1::Span as OtelSpan;
use serde_json::{json, Map, Value};

use super::{As, Read, Text};
use crate::genai::{input_text, obj, output_text, parse_json, run_texts, span_kind};

fn read(v: &Value, how: As) -> Read {
    Text::of(|t| t.add(v, how))
}

/// xorshift64*.
struct R(u64);

impl R {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
    }

    fn of(&mut self, from: &[&'static str]) -> &'static str {
        from[self.below(from.len())]
    }
}

/// Texts that look like the lines of another value, or like JSON.
const TEXTS: &[&str] = &[
    "", "a", "b", "1", "null", "{}", "[]", "a: b", "a:", "- a", "- ", "-", "|", "a\nb", "a\n  b", "a\nb: a", "a\n- b", "\n", "a\n", " a", "a ", "\"a\"", "{a", "[a: b", "[\"a\"]", "{\"a\":\"b\"}", "a\n\nb", "|\na", "a: |", "* a",
    "a\r\nb",
];
const KEYS: &[&str] = &["a", "b", "id", "type", "text", "content", "role", "", "a: b", "a:", "- a", "\"a\"", "{a", "a\nb", " a", "|", "-", "a ", "* a"];

fn plain(r: &mut R) -> Value {
    match r.below(8) {
        0 => json!(r.below(3)),
        1 => json!(r.below(2) == 0),
        2 => Value::Null,
        3 => json!(1.5),
        _ => json!(r.of(TEXTS)),
    }
}

/// Data that looks like messages, their parts, tool calls, the result of an MCP server, the answer of a model, or JSON
/// in a text, at every depth.
fn look_alike(r: &mut R, depth: usize) -> Value {
    if depth == 0 || r.below(5) == 0 {
        return plain(r);
    }
    let id = r.of(&["orchard", "harbour"]);
    let (n, x) = (r.below(4), look_alike(r, depth - 1));
    match r.below(18) {
        0..=2 => Value::Array((0..n).map(|_| look_alike(r, depth - 1)).collect()),
        3..=5 => Value::Object((0..n).map(|_| (r.of(KEYS).to_owned(), look_alike(r, depth - 1))).collect()),
        6 | 7 => json!(x.to_string()),
        8 => json!({"type": "text", "text": x}),
        9 => (0..1 + n / 2).map(|i| json!({"type": "text", "text": if i == 0 { x.clone() } else { look_alike(r, 0) }})).collect(),
        10 => json!({"content": (0..1 + n / 2).map(|_| json!({"type": "text", "text": look_alike(r, depth - 1)})).collect::<Value>(), "isError": false}),
        11 => json!({"type": r.of(&["tool_call", "tool_use", "function_call"]), "name": "edit", "id": id, "arguments": x}),
        12 => json!({"role": r.of(&["user", "assistant", "tool"]), "id": id, "content": x}),
        13 => json!({"type": r.of(&["json", "text", "content", "error-json"]), "value": x}),
        14 => json!({"id": id, "choices": [{"index": 0, "message": {"role": "assistant", "content": x}, "finish_reason": "stop"}]}),
        15 => json!({"functionCall": {"name": "edit", "args": x}}),
        16 => json!([{"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": x}]}]),
        // Deeper than `LEVELS`.
        _ => (0..r.below(12)).fold(x, |x, _| if r.below(2) == 0 { json!([x]) } else { json!({(r.of(KEYS)): x}) }),
    }
}

/// The value without the two things that its text does not say: a text and the plain value that is written the same
/// (`"1"` and `1`), and a text that is JSON and that JSON.
fn same(v: &Value) -> Value {
    match v {
        Value::String(s) => match parse_json(s) {
            Some(v) => same(&v),
            None => v.clone(),
        },
        Value::Array(a) => a.iter().map(same).collect(),
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), same(v))).collect()),
        v => json!(v.to_string()),
    }
}

/// The texts of many values: no two different values have the same one.
#[derive(Default)]
struct Texts(HashMap<String, String>, BTreeSet<String>);

impl Texts {
    fn add(&mut self, text: String, v: &Value) {
        let value = same(v).to_string();
        self.1.insert(value.clone());
        if let Some(other) = self.0.get(&text) {
            assert!(*other == value, "two values, one text:\n{other}\n{value}\n{text}");
        }
        self.0.insert(text, value);
    }
}

/// Every list of up to two and every object of up to two keys over `TEXTS`, `KEYS` and the plain values; those in
/// another value; and made ones that look like what a message has.
fn values() -> Vec<Value> {
    let one: Vec<Value> = TEXTS.iter().map(|s| json!(s)).chain([json!(1), json!(true), Value::Null, json!([]), json!({})]).collect();
    let mut all = vec![json!([]), json!({})];
    for a in &one {
        all.push(json!([a]));
        all.extend(one.iter().map(|b| json!([a, b])));
        for (i, k) in KEYS.iter().enumerate() {
            all.push(json!({(*k): a}));
            all.extend(KEYS[i + 1..].iter().flat_map(|l| one.iter().map(move |b| json!({(*k): a, (*l): b}))));
        }
    }
    let mut r = R(0x9E37_79B9_7F4A_7C15);
    for _ in 0..20_000 {
        let (a, b) = (all[r.below(all.len())].clone(), all[r.below(all.len())].clone());
        all.push(match r.below(4) {
            0 => json!([a, b]),
            1 => json!({"a": a, "b": b}),
            2 => json!({(r.of(KEYS)): a}),
            _ => json!([a, plain(&mut r)]),
        });
    }
    while all.len() < 450_000 {
        let v = look_alike(&mut r, 5);
        if v.is_array() || v.is_object() {
            all.push(v);
        }
    }
    all
}

/// The arguments and the result of a tool and the JSON answer of a model, wherever they come from: a difference is a
/// difference of the text. A lost `id` once made two runs with two customers the same run.
#[test]
fn different_data_has_a_different_text() {
    let (mut data, mut results, mut few, mut mcp) = (Texts::default(), Texts::default(), Texts::default(), 0);
    for (i, v) in values().into_iter().enumerate() {
        let json = v.to_string();
        let (text, left_out) = read(&json!(json), As::Data);
        assert!(left_out.is_empty(), "{json}");
        assert!(text.len() <= 4 * json.len() + 1024, "{} bytes of text from {} of JSON: {json}", text.len(), json.len());

        // A result has the same text, but for the texts of an MCP server at its top: there the span names `type`.
        let (result, left_out) = read(&json!(json), As::Result);
        mcp += left_out.len();
        assert!(left_out.iter().all(|k| k == "type") && (result == text || !left_out.is_empty()), "{json}");
        match v.as_array().map(Vec::as_slice) {
            // Its one text is plain text: that text, as it is.
            Some([one]) if !left_out.is_empty() && parse_json(one["text"].as_str().unwrap()).is_none() => assert_eq!(one["text"], json!(result)),
            _ => results.add(format!("{left_out:?} {result}"), &v),
        }
        // The same wherever it comes from: an answer that is JSON text, the arguments of a call, the result in a message.
        if i % 5 == 0 {
            let messages = |m: Value| read(&json!(json!([m]).to_string()), As::Messages);
            assert_eq!(messages(json!({"role": "tool", "content": json})), (format!("tool: {result}"), left_out));
            let said = format!("assistant: {text}");
            assert_eq!(messages(json!({"role": "assistant", "content": json})), (said.clone(), BTreeSet::new()));
            assert_eq!(messages(json!({"role": "assistant", "parts": [{"type": "text", "content": json}]})).0, said);
            assert_eq!(messages(json!({"role": "assistant", "content": [{"type": "text", "text": json}]})).0, said);
            let call = format!("{said}\nname: edit");
            for (key, part) in [
                ("tool_calls", json!({"id": "c1", "type": "function", "function": {"name": "edit", "arguments": json}})),
                ("content", json!({"type": "tool_use", "id": "c1", "name": "edit", "input": v})),
                ("parts", json!({"type": "tool_call", "id": "c1", "name": "edit", "arguments": v})),
                ("parts", json!({"functionCall": {"name": "edit", "args": v}})),
                ("content", json!({"toolUse": {"name": "edit", "input": v}})),
            ] {
                assert_eq!(messages(json!({"role": "assistant", (key): [part]})).0, call, "{part}");
            }
            // In an attribute that can hold messages too, in an object that is none.
            let asked = json!({"query": v});
            assert_eq!(read(&asked, As::Any), read(&asked, As::Data));
        }
        data.add(text, &v);
        few.add(Text::with(super::FEW, &|t| t.add(&v, As::Data)).unwrap().0, &v);
    }
    println!("{} different values, {} of them the texts of an MCP server", data.1.len(), mcp);
    assert!(data.1.len() > 300_000 && mcp > 1_000, "{} {mcp}", data.1.len());
}

/// The words of data are in its text as they are, and in their order, so a search finds them: every key and every value
/// of a tool and of a chain.
#[test]
fn every_word_of_data_is_in_its_text() {
    fn value(r: &mut R, n: &mut u32, depth: usize, keys: &[&'static str]) -> Value {
        *n += 1;
        match r.below(if depth > 5 { 5 } else { 9 }) {
            0 => json!(*n),
            1 => json!(r.below(2) == 0),
            2 => Value::Null,
            3 => json!(format!("w{n} text")),
            4 => json!(format!("w{n}\nline {n}")),
            5 => Value::Array((0..r.below(4)).map(|_| value(r, n, depth + 1, keys)).collect()),
            6 => json!(value(r, n, depth + 1, keys).to_string()), // JSON in a text
            _ => Value::Object((0..r.below(5)).map(|_| (r.of(keys).to_owned(), value(r, n, depth + 1, keys))).collect()),
        }
    }
    /// Every key and every value of `v`, in the order of the text.
    fn all(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| all(x, out)),
            Value::Object(m) => m.iter().for_each(|(k, x)| {
                out.push(k.clone());
                all(x, out);
            }),
            Value::String(s) => match parse_json(s) {
                Some(j) => all(&j, out),
                None => out.extend(s.split(['\n', ' ']).map(str::to_owned)),
            },
            x => out.push(x.to_string()),
        }
    }
    let keys = ["id", "value", "type", "index", "message", "output", "input", "finish_reason", "arguments", "result", "response", "city", "role", "content", "text", "parts", "messages", "prompt", "block_type"];
    let mut r = R(0x9E37_79B9_7F4A_7C15);
    for round in 0..4_000 {
        let mut n = 0;
        // An attribute of a chain can hold a message: not with the keys that make one.
        let (how, keys) = if round % 2 == 0 { (As::Any, &keys[..12]) } else { (As::Data, &keys[..]) };
        let v = Value::Object((0..1 + r.below(4)).map(|_| (r.of(keys).to_owned(), value(&mut r, &mut n, 0, keys))).collect());
        let (text, _) = read(&v, how);
        let (mut want, mut at) = (Vec::new(), 0);
        all(&v, &mut want);
        for w in &want {
            match text[at..].find(w.as_str()) {
                Some(i) => at += i + w.len(),
                None => panic!("{w:?} is not in the text, in its order:\n{text}\nof {v}"),
            }
        }
    }
}

/// What the SDKs send, with their fields that are not set: the name, how the attribute is read, and the value.
fn shapes() -> Vec<(&'static str, As, Value)> {
    let args = json!({"city": "Mumbai"});
    let arguments = args.to_string();
    let call = json!({"id": "call_7", "type": "function", "function": {"name": "weather", "arguments": arguments}});
    vec![
        (
            "the GenAI conventions",
            As::Messages,
            json!([
                {"role": "user", "parts": [{"type": "text", "content": "Is it warm?"}, {"type": "uri", "modality": "image", "mime_type": "image/png", "uri": "https://a.example/b.png"}]},
                {"role": "assistant", "parts": [{"type": "reasoning", "content": "look it up"}, {"type": "tool_call", "id": "call_7", "name": "weather", "arguments": args}], "finish_reason": "tool_call"},
                {"role": "tool", "parts": [{"type": "tool_call_response", "id": "call_7", "response": {"degrees": 31}}]},
                {"role": "assistant", "parts": [{"type": "text", "content": "It is 31"}], "finish_reason": "length"}
            ]),
        ),
        (
            "the Chat Completions API of OpenAI, an answer",
            As::Any,
            json!({
                "id": "chatcmpl-9", "object": "chat.completion", "created": 1_700_000_000, "model": "gpt-x", "service_tier": "default", "system_fingerprint": null,
                "choices": [{"index": 0, "finish_reason": "stop", "logprobs": null, "message": {"role": "assistant", "content": "It is 31", "refusal": null, "annotations": [], "audio": null, "function_call": null, "tool_calls": null}}],
                "usage": {"prompt_tokens": 12, "completion_tokens": 5, "total_tokens": 17, "prompt_tokens_details": {"cached_tokens": 3, "audio_tokens": null}, "completion_tokens_details": {"reasoning_tokens": 2, "accepted_prediction_tokens": null}}
            }),
        ),
        (
            "the Chat Completions API of OpenAI, a tool call",
            As::Any,
            json!({"id": "chatcmpl-9", "object": "chat.completion", "model": "gpt-x", "choices": [{"index": 0, "finish_reason": "tool_calls", "logprobs": null, "message": {"role": "assistant", "content": null, "refusal": null, "tool_calls": [call]}}], "usage": null}),
        ),
        (
            "the Chat Completions API of OpenAI, a request",
            As::Any,
            json!([
                {"role": "system", "content": "Be brief"},
                {"role": "user", "content": [{"type": "text", "text": "Is it warm?"}, {"type": "image_url", "image_url": {"url": "https://a.example/b.png", "detail": "low"}}]},
                {"role": "assistant", "content": null, "tool_calls": [call]},
                {"role": "tool", "tool_call_id": "call_7", "content": "{\"degrees\": 31}"}
            ]),
        ),
        (
            "the Responses API of OpenAI, an answer",
            As::Any,
            json!({
                "id": "resp_9", "object": "response", "created_at": 1_700_000_000, "status": "completed", "error": null, "incomplete_details": null, "instructions": null, "max_output_tokens": null, "model": "gpt-x",
                "output": [
                    {"type": "reasoning", "id": "rs_9", "summary": [], "encrypted_content": null, "status": null},
                    {"type": "function_call", "id": "fc_9", "call_id": "call_7", "name": "weather", "arguments": arguments, "status": "completed"},
                    {"type": "message", "id": "msg_9", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "It is 31", "annotations": [], "logprobs": []}]}
                ],
                "parallel_tool_calls": true, "previous_response_id": null, "reasoning": {"effort": null, "summary": null}, "temperature": 1.0, "tool_choice": "auto", "truncation": "disabled", "metadata": {}, "user": null,
                "usage": {"input_tokens": 12, "input_tokens_details": {"cached_tokens": 3}, "output_tokens": 5, "output_tokens_details": {"reasoning_tokens": 2}, "total_tokens": 17}
            }),
        ),
        ("the Responses API of OpenAI, a tool call alone", As::Any, json!([{"type": "function_call", "id": "fc_9", "call_id": "call_7", "name": "weather", "arguments": arguments, "status": "completed"}])),
        (
            "the Responses API of OpenAI, a request",
            As::Any,
            json!([
                {"role": "user", "content": [{"type": "input_text", "text": "Is it warm?"}]},
                {"type": "reasoning", "id": "rs_9", "summary": [{"type": "summary_text", "text": "look it up"}]},
                {"type": "function_call", "id": "fc_9", "call_id": "call_7", "name": "weather", "arguments": arguments},
                {"type": "function_call_output", "call_id": "call_7", "output": "{\"degrees\": 31}"}
            ]),
        ),
        (
            "Anthropic, an answer",
            As::Any,
            json!({
                "id": "msg_9", "type": "message", "role": "assistant", "model": "claude-x", "container": null, "stop_details": null, "stop_reason": "end_turn", "stop_sequence": null,
                "content": [{"type": "thinking", "thinking": "look it up", "signature": "c2ln"}, {"type": "text", "text": "It is 31", "citations": null}, {"type": "tool_use", "id": "toolu_7", "name": "weather", "input": args, "caller": {"type": "direct"}}],
                "usage": {"cache_creation": null, "cache_creation_input_tokens": null, "cache_read_input_tokens": null, "inference_geo": null, "input_tokens": 12, "output_tokens": 5, "server_tool_use": null, "service_tier": "standard"}
            }),
        ),
        (
            "Anthropic, a request",
            As::Any,
            json!([
                {"role": "user", "content": [{"type": "text", "text": "Is it warm?", "cache_control": {"type": "ephemeral"}}]},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_7", "name": "weather", "input": args}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_7", "is_error": false, "content": [{"type": "text", "text": "31 degrees"}], "cache_control": {"type": "ephemeral"}}]}
            ]),
        ),
        (
            "the AI SDK, the messages",
            As::Messages,
            json!([
                {"role": "system", "content": "Be brief", "providerOptions": {"anthropic": {"cacheControl": {"type": "ephemeral"}}}},
                {"role": "user", "content": [{"type": "text", "text": "Is it warm?"}]},
                {"role": "assistant", "content": [{"type": "reasoning", "text": "look it up", "providerOptions": {"anthropic": {"signature": "c2ln"}}}, {"type": "tool-call", "toolCallId": "call_7", "toolName": "weather", "input": args}]},
                {"role": "tool", "content": [{"type": "tool-result", "toolCallId": "call_7", "toolName": "weather", "output": {"type": "json", "value": {"degrees": 31}}}]},
                {"role": "tool", "content": [{"type": "tool-result", "toolCallId": "call_8", "toolName": "weather", "output": {"type": "error-text", "value": "no such city"}}]}
            ]),
        ),
        ("the AI SDK, the tool calls of an answer", As::Content, json!([{"type": "tool-call", "toolCallId": "call_7", "toolName": "weather", "input": arguments, "providerMetadata": {"openai": {"itemId": "fc_9"}}}])),
        (
            "LangChain, the state of a graph",
            As::Any,
            json!({"messages": [
                {"type": "human", "id": "run-1", "content": "Is it warm?", "additional_kwargs": {}, "response_metadata": {}, "name": null, "example": false},
                {"type": "ai", "id": "run-2", "content": "", "additional_kwargs": {"tool_calls": [call], "refusal": null}, "response_metadata": {"token_usage": {"total_tokens": 17, "prompt_tokens_details": null}, "model_name": "gpt-x", "finish_reason": "tool_calls", "logprobs": null}, "name": null, "example": false, "tool_calls": [{"name": "weather", "args": args, "id": "call_7", "type": "tool_call"}], "invalid_tool_calls": [], "usage_metadata": {"input_tokens": 12, "input_token_details": {"cache_read": 0}}},
                {"type": "tool", "id": null, "content": "{\"degrees\": 31}", "additional_kwargs": {}, "response_metadata": {}, "name": "weather", "tool_call_id": "call_7", "artifact": null, "status": "success"}
            ]}),
        ),
        (
            "Gemini, a request",
            As::Any,
            json!([
                {"role": "user", "parts": [{"text": "Is it warm?"}]},
                {"role": "model", "parts": [{"functionCall": {"name": "weather", "args": args}, "thoughtSignature": "c2ln"}]},
                {"role": "user", "parts": [{"functionResponse": {"name": "weather", "response": {"degrees": 31}}}]}
            ]),
        ),
        (
            "Gemini, an answer",
            As::Any,
            json!({
                "candidates": [{"content": {"parts": [{"text": "It is 31", "thought": null}], "role": "model"}, "finishReason": "STOP", "index": 0, "safetyRatings": null, "citationMetadata": null}],
                "usageMetadata": {"promptTokenCount": 12, "candidatesTokenCount": 5, "totalTokenCount": 17, "cachedContentTokenCount": null}, "modelVersion": "gemini-x", "responseId": "r-9", "promptFeedback": null
            }),
        ),
        (
            "Bedrock",
            As::Any,
            json!([
                {"role": "user", "content": [{"text": "Is it warm?"}]},
                {"role": "assistant", "content": [{"toolUse": {"toolUseId": "tooluse_7", "name": "weather", "input": args}}]},
                {"role": "user", "content": [{"toolResult": {"toolUseId": "tooluse_7", "status": "success", "content": [{"json": {"degrees": 31}}]}}]}
            ]),
        ),
        ("Mastra, the answer of an agent", As::Messages, json!({"text": "It is 31", "files": [], "reasoning": [], "sources": [], "warnings": [], "toolCalls": [{"toolCallId": "call_7", "toolName": "weather", "args": args}]})),
    ]
}

/// A plain chat of each SDK, with no tool: what it sends around `Where?` and `In Mumbai.`
fn plain_chats() -> Vec<(&'static str, As, Value)> {
    vec![
        ("OpenAI", As::Any, json!([{"role": "user", "content": "Where?"}])),
        (
            "OpenAI",
            As::Any,
            json!({
                "id": "chatcmpl-9", "object": "chat.completion", "created": 1_700_000_000, "model": "gpt-x", "moderation": null, "service_tier": "default", "system_fingerprint": null,
                "choices": [{"index": 0, "finish_reason": "stop", "logprobs": null, "message": {"role": "assistant", "content": "In Mumbai.", "refusal": null, "annotations": [], "audio": null, "function_call": null, "tool_calls": null}}],
                "usage": {"prompt_tokens": 12, "completion_tokens": 5, "total_tokens": 17, "prompt_tokens_details": {"cached_tokens": 0, "audio_tokens": null}}
            }),
        ),
        (
            "OpenAI, Responses",
            As::Any,
            json!({
                "id": "resp_9", "object": "response", "created_at": 1_700_000_000, "status": "completed", "error": null, "incomplete_details": null, "model": "gpt-x", "tools": [], "parallel_tool_calls": true, "tool_choice": "auto", "max_tool_calls": null, "prompt_cache_key": null,
                "output": [{"type": "message", "id": "msg_9", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "In Mumbai.", "annotations": [], "logprobs": []}]}],
                "usage": {"input_tokens": 12, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 5}
            }),
        ),
        (
            "Anthropic",
            As::Any,
            json!({
                "id": "msg_9", "type": "message", "role": "assistant", "model": "claude-x", "container": null, "stop_reason": "end_turn", "stop_sequence": null, "content": [{"type": "text", "text": "In Mumbai.", "citations": null}],
                "usage": {"cache_creation": null, "cache_read_input_tokens": null, "input_tokens": 12, "output_tokens": 5, "server_tool_use": null}
            }),
        ),
        ("the AI SDK", As::Messages, json!([{"role": "system", "content": "Be brief.", "providerOptions": {"anthropic": {"cacheControl": {"type": "ephemeral"}}}}, {"role": "user", "content": [{"type": "text", "text": "Where?"}]}])),
        ("the AI SDK, its arguments", As::Call, json!({"system": "Be brief.", "prompt": "Where?"})),
        ("the AI SDK, its arguments", As::Call, json!({"system": "Be brief.", "messages": [{"role": "user", "content": "Where?"}]})),
        ("Gemini", As::Any, json!([{"role": "user", "parts": [{"text": "Where?"}]}])),
        (
            "Gemini",
            As::Any,
            json!({"candidates": [{"content": {"parts": [{"text": "In Mumbai.", "functionCall": null, "thought": null}], "role": "model"}, "finishReason": "STOP", "index": 0}], "usageMetadata": {"promptTokenCount": 12, "toolUsePromptTokenCount": null}, "modelVersion": "gemini-x", "automaticFunctionCallingHistory": []}),
        ),
        ("Bedrock", As::Any, json!([{"role": "user", "content": [{"text": "Where?"}]}, {"role": "assistant", "content": [{"text": "In Mumbai."}]}])),
        ("Mastra", As::Messages, json!({"text": "In Mumbai.", "files": [], "reasoning": [], "sources": [], "warnings": [], "toolCalls": [], "toolResults": []})),
        ("Mastra", As::Messages, json!({"messages": [{"role": "user", "content": "Where?"}], "schema": null, "tools": null})),
        ("Langfuse", As::Any, json!({"role": "assistant", "content": "In Mumbai.", "tool_calls": null, "function_call": null, "refusal": null, "audio": null})),
    ]
}

/// A plain chat has no word that its SDK puts around it and that 0.1.0 did not show.
#[test]
fn a_plain_chat_has_no_word_of_its_envelope() {
    let mut new = BTreeSet::new();
    for (name, how, v) in plain_chats() {
        let mut before = String::new();
        old(&v, &mut before);
        let (before, text) = (words(&before), read(&json!(v.to_string()), how).0);
        new.extend(words(&text).into_iter().filter(|w| !before.contains(w)).map(|w| (name, w)));
    }
    assert_eq!(new, BTreeSet::new());
}

/// One value of a whole message at a time, changed or taken out: the text says it, or `left_out` has the name of a key
/// on the way to it. Every name of a key too.
#[test]
fn what_a_message_does_not_say_has_its_name_in_left_out() {
    /// `v` with one change at a time, the keys on the way to it, what the change was, and if it is one of a key.
    fn changed(v: &Value, way: &[String], out: &mut Vec<(Value, Vec<String>, String, bool)>) {
        let in_object = |m: &serde_json::Map<String, Value>, k: &String, out: &mut Vec<_>| {
            let way: Vec<String> = way.iter().cloned().chain([k.clone()]).collect();
            let mut inner = Vec::new();
            changed(&m[k], &way, &mut inner);
            out.extend(inner.into_iter().map(|(x, way, what, key)| {
                let mut m = m.clone();
                m.insert(k.clone(), x);
                (Value::Object(m), way, what, key)
            }));
            let mut less = m.clone();
            let x = less.remove(k).unwrap();
            out.push((Value::Object(less.clone()), way.clone(), format!("without {k}"), true));
            less.insert(format!("{k}zz"), x);
            out.push((Value::Object(less), way, format!("{k}zz"), true));
        };
        match v {
            Value::Object(m) => m.keys().for_each(|k| in_object(m, k, out)),
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    let mut inner = Vec::new();
                    changed(x, way, &mut inner);
                    out.extend(inner.into_iter().map(|(x, way, what, key)| {
                        let mut a = a.clone();
                        a[i] = x;
                        (Value::Array(a), way, what, key)
                    }));
                }
            }
            Value::String(s) => out.push((json!(format!("{s}zz")), way.to_vec(), format!("{s}zz"), false)),
            Value::Number(_) => out.push((json!(987_654), way.to_vec(), "a number".into(), false)),
            Value::Bool(b) => out.push((json!(!b), way.to_vec(), "a bool".into(), false)),
            Value::Null => out.push((json!("zz"), way.to_vec(), "not null".into(), false)),
        }
    }
    let mut checked = 0;
    for (name, how, v) in shapes() {
        let of = |v: &Value| read(&json!(v.to_string()), how);
        let before = of(&v);
        let mut all = Vec::new();
        changed(&v, &[], &mut all);
        for (x, way, what, key) in all {
            let after = of(&x);
            checked += 1;
            if before != after || way.iter().any(|k| before.1.contains(k)) {
                continue;
            }
            // With nothing lost: the place of a choice, no kind at all for a part that shows it, an answer that ended as
            // usual and does not say so, and the name of a key with no value.
            let last = way.last().unwrap().as_str();
            assert!(last == "index" || (key && (matches!(last, "type" | "finish_reason" | "finishReason") || blank_at(&v, &way))), "{name}: {what} at {way:?} is not said:\n{}\n{:?}", after.0, after.1);
        }
    }
    println!("{checked} changes of whole messages");
    assert!(checked > 1_000, "{checked}");
}

/// Is every value at this way of keys (through any item of a list) empty?
fn blank_at(v: &Value, way: &[String]) -> bool {
    match (v, way) {
        (Value::Array(a), [_, ..]) => a.iter().any(|x| blank_at(x, way)),
        (Value::Object(m), [k, rest @ ..]) => m.get(k).is_some_and(|x| blank_at(x, rest)),
        (v, []) => super::blank(v),
        _ => false,
    }
}

/// The text rule of 0.1.0 (`genai.rs` of the tag `v0.1.0`, `to_text`), as it was.
fn old(v: &Value, out: &mut String) {
    const SKIP: &[&str] = &["type", "id", "index", "finish_reason", "gen_ai.system", "gen_ai.provider.name", "block_type", "providerOptions", "providerMetadata"];
    const BODY: &[&str] = &["content", "parts", "text", "response", "result", "arguments", "value", "message", "messages", "prompt", "output", "input"];
    match v {
        Value::Null => {}
        Value::String(s) if s.is_empty() => {}
        Value::String(s) => match parse_json(s) {
            Some(j) => old(&j, out),
            None => out.push_str(&format!("{s}\n")),
        },
        Value::Bool(_) | Value::Number(_) => out.push_str(&format!("{v}\n")),
        Value::Array(a) => a.iter().for_each(|x| old(x, out)),
        Value::Object(m) => {
            if let Some(role) = m.get("role").and_then(Value::as_str) {
                out.push_str(&format!("{role}: "));
            }
            let wrapper = m.contains_key("role") || BODY.iter().any(|k| m.contains_key(*k));
            for (k, x) in m {
                if k == "role" || (wrapper && SKIP.contains(&k.as_str())) {
                    continue;
                }
                let scalar = !(x.is_array() || x.is_object() || x.is_null() || x.as_str().is_some_and(|s| parse_json(s).is_some()));
                if scalar && !BODY.contains(&k.as_str()) {
                    out.push_str(&format!("{k}: "));
                }
                old(x, out);
                out.push('\n');
            }
        }
    }
}

fn words(text: &str) -> BTreeSet<String> {
    let (mut analyzer, mut out) = (magpiedb::internals::analyzer(), BTreeSet::new());
    analyzer.token_stream(text).process(&mut |t| {
        out.insert(t.text.clone());
    });
    out
}

/// The runs of LangChain have every word that 0.1.0 showed, but the names of the envelope: the class of a message, and
/// the type and the random id of a call.
#[test]
fn langchain_runs_keep_their_words() {
    let mut lost = BTreeSet::new();
    for line in include_str!("../../../tests/samples/langsmith-langchain.jsonl").lines() {
        let run: Value = serde_json::from_str(line).unwrap();
        let mut before = String::new();
        old(&run["inputs"], &mut before);
        old(&run["outputs"], &mut before);
        let (input, output) = run_texts(&run["inputs"], &run["outputs"], run["run_type"] == "tool", &mut Map::new());
        let now = words(&[input, output].join("\n"));
        lost.extend(words(&before).into_iter().filter(|w| !now.contains(w)));
    }
    let envelope = [
        "lc", "1", "constructor", "type", "id", "langchain", "core", "schema", "messages", "prompt", "values", "humanmessage", "aimessage", "systemmessage", "toolmessage", "chatpromptvalue", "llmresult", "tool", "call", "7",
    ];
    assert_eq!(lost, envelope.iter().map(|w| w.to_string()).collect());
}

/// The words of the messages of the SDKs that 0.1.0 did not show, each kept on purpose (the list is in F171).
const KEPT: &[(&str, &str)] = &[
    // The role of a message, which LangChain names in `type`.
    ("LangChain, the state of a graph", "ai"),
    ("LangChain, the state of a graph", "human"),
    ("LangChain", "ai"),
    ("LangChain", "human"),
    ("LangChain", "system"),
    // The key of a chain that its caller chose (`history`).
    ("LangChain", "past"),
    // A part that is not the answer says so, and an end that is not the usual one.
    ("the AI SDK, the messages", "reasoning"),
    ("the GenAI conventions", "reasoning"),
    ("the GenAI conventions", "finish"),
    ("the GenAI conventions", "reason"),
    ("the GenAI conventions", "length"),
    // The result of a tool: it failed (`error-text`), and its keys.
    ("the AI SDK, the messages", "error"),
    ("Bedrock", "json"),
];

/// A search must not find every answer because of a name around it (`usage`, `cache`, `null`): the messages of the SDKs,
/// and the captured spans of four frameworks, have no word that 0.1.0 did not show, but the ones of `KEPT`.
#[test]
fn the_messages_of_the_sdks_have_no_new_word() {
    let mut new: BTreeSet<(String, String)> = BTreeSet::new();
    let mut check = |name: &str, text: &str, before: &str| {
        let before = words(before);
        new.extend(words(text).into_iter().filter(|w| !before.contains(w)).map(|w| (name.to_owned(), w)));
    };
    for (name, how, v) in shapes() {
        let mut before = String::new();
        old(&v, &mut before);
        check(name, &read(&json!(v.to_string()), how).0, &before);
    }
    let mut spans = 0;
    for (name, sample) in [
        ("Claude Code", include_str!("../../../tests/samples/otlp-claude-code.json")),
        ("LlamaIndex", include_str!("../../../tests/samples/otlp-llamaindex.json")),
        ("Mastra", include_str!("../../../tests/samples/otlp-mastra.json")),
        ("Pydantic AI", include_str!("../../../tests/samples/otlp-pydantic-ai.json")),
        ("LangChain", include_str!("../../../tests/samples/otlp-langchain.json")),
        ("OpenTelemetry", include_str!("../../../tests/samples/otlp-trace.json")),
    ] {
        let sent = if name == "OpenTelemetry" { vec![sample] } else { sample.lines().collect() };
        let requests = sent.iter().flat_map(|s| crate::otlp_json::read(s.as_bytes()).unwrap().req.resource_spans);
        for OtelSpan { name: span, kind, attributes, events, .. } in requests.flat_map(|r| r.scope_spans).flat_map(|s| s.spans) {
            spans += 1;
            let events: Vec<Value> = events.into_iter().map(|e| json!({"name": e.name, "attributes": obj(e.attributes)})).collect();
            let all = obj(attributes);
            let tool = span_kind(&all, &span, kind) == "tool_call";
            if tool && name == "LangChain" {
                continue; // the result of a tool is data, with every key
            }
            let mut rest = all.clone();
            let text = [input_text(&mut rest, &events, &span, tool).0, output_text(&mut rest, &events, &span, tool).0].join("\n");
            // What the two took: from the attributes, or from the events.
            let mut before = String::new();
            all.iter().filter(|(k, _)| !rest.contains_key(*k)).for_each(|(_, v)| old(v, &mut before));
            events.iter().for_each(|e| old(&e["attributes"], &mut before));
            if all.contains_key("gen_ai.system_instructions") {
                before.push_str("system"); // 0.1.0 wrote it too (`with_system`)
            }
            check(name, &text, &before);
        }
    }
    println!("{} shapes, {spans} captured spans", shapes().len());
    let kept = KEPT.iter().map(|(name, w)| (name.to_string(), w.to_string())).collect();
    assert_eq!(new, kept);
}
