//! The readable text of a prompt, an answer, or the arguments and the result of a tool, for `Span.input` and
//! `Span.output` (D-RC-4). Not JSON on purpose: text with real line breaks. (The core finds words after JSON escapes
//! too.)
//!
//! Two things come in the same attributes, and they are read in two ways:
//! - **Messages** (`[{"role":"user","parts":[{"type":"text","content":"Hi"}]}]`) become `user: Hi`. The keys of the
//!   format are not content: of a body (`content`, `parts`, ...) only the text is written.
//! - **Data** (the arguments and the result of a tool, any other JSON): every key with its value, one line each, and a
//!   nested value indented under its key. Nothing is left out, not an empty value either.
//!
//! A value is a message by its whole shape (a role AND a body; a `type` that we know AND the keys of that type), never
//! by one key: `{"id": "orchard", "value": "Mumbai"}` was once taken for a message, and the customer was gone (F-RC-1).
//! The arguments and the result of a tool are data always, also inside a message.
//!
//! What is left out of a message (and of nothing else) is this closed list:
//! - with nothing lost: a `type` that the text shows by itself, `index`, the finish reason of an answer that ended as
//!   usual (`USUAL_END`), a value that is null, `{}` or `[]`, and the provider's name on a message event (the event
//!   stays on the span);
//! - the random `id` of a message, a tool call or a reasoning part (two equal runs must have equal texts), and
//!   `providerOptions` and `providerMetadata` (the settings and the signatures of a provider). Their names go into
//!   `Text::left_out`, and the span says them in `magpie.left_out`.
//!
//! Size: the text is at most a few times the JSON, however deep that is. The indent of all lines together is never more
//! than the rest of the text (`Text::start`), so a small request does not become a large span (D261). And JSON inside a
//! text inside JSON is opened `At::JSON` times, so the stack has a limit too.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::parse_json;

/// How a value is read.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum As {
    /// The messages of a model call: every object is a message, also with a role that we do not know, or with none.
    Messages,
    /// The content of a message: its parts.
    Content,
    /// Messages or data: their shape says it.
    Any,
    /// The arguments or the result of a tool.
    Data,
}

/// Where a value is.
#[derive(Clone, Copy)]
struct At {
    /// The levels of indent.
    depth: usize,
    /// How many more times a text that is JSON is opened. After that it stays a text.
    json: usize,
}

impl At {
    const JSON: usize = 6;

    fn under(self) -> At {
        At { depth: self.depth + 1, ..self }
    }
}

#[derive(Default)]
pub struct Text {
    out: String,
    /// The bytes of `out` that are indent.
    pad: usize,
    left_out: BTreeSet<&'static str>,
}

type Object = Map<String, Value>;

/// The keys of a message whose value is what it says.
const BODY: &[&str] = &["content", "parts", "text", "blocks"];
/// A message has a role and one of these.
const SAID: &[&str] = &["content", "parts", "text", "blocks", "tool_calls", "toolCalls", "function_call", "refusal"];
/// The roles that make an object a message where data can be too.
const ROLES: &[&str] = &["system", "developer", "user", "human", "assistant", "ai", "model", "tool", "function"];
/// LangChain names the role of a message in `type` (`{"type": "human", "content": "Hi"}`).
const LANGCHAIN: &[&str] = &["human", "ai", "system", "tool", "function", "developer", "HumanMessageChunk", "AIMessageChunk"];
/// Keys around messages: `{"messages": [..], "thread_id": "t"}`. Not written when their value is messages.
const ENVELOPE: &[&str] = &["messages", "message", "input", "output", "prompt", "response", "choices"];
/// An answer that ended as it should. Any other reason (`length`, `content_filter`, ...) is written.
const USUAL_END: &[&str] = &["", "stop", "stop_sequence", "end_turn", "tool_call", "tool_calls", "tool-calls", "tool_use", "function_call"];

/// A part of a message.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Text,
    /// Not the answer itself, and the text says so: `reasoning: ...`.
    Aside,
    Call,
    Result,
    /// `{"type": "uri", "uri": ..}`: a key has the name of the type.
    Named,
}

const ASIDE: &[&str] = &["content", "text", "summary"];
const ARGUMENTS: &[&str] = &["arguments", "args", "input", "toolInput", "server_tool_call"];
const RESULT: &[&str] = &["response", "result", "output", "content", "server_tool_call_response"];

impl Part {
    /// By `type` (`block_type` of LlamaIndex) and the keys of that type. `inside`: in the content of a message.
    fn of(m: &Object, inside: bool) -> Option<(Part, &str)> {
        let has = |keys: &[&str]| keys.iter().any(|k| m.get(*k).is_some_and(|v| !v.is_null()));
        let Some(kind) = m.get("type").or_else(|| m.get("block_type")) else {
            // A tool call of the AI SDK (in its list of them) and of Mastra has no `type`.
            return (has(&["toolCallId"]) && has(&["toolName"]) && has(ARGUMENTS)).then_some((Part::Call, "tool-call"));
        };
        let kind = kind.as_str()?;
        let named = || has(&["name", "toolName", "tool_name"]);
        let part = match kind {
            "text" | "input_text" | "output_text" | "summary_text" if has(&["text", "content"]) => Part::Text,
            "reasoning" | "thinking" | "refusal" | "compaction" | "transcription" if has(ASIDE) => Part::Aside,
            "function" if has(&["function"]) || (named() && has(ARGUMENTS)) => Part::Call,
            "tool_call" | "tool_use" | "tool-call" | "function_call" | "custom_tool_call" | "mcp_call" | "server_tool_call" | "server_tool_use" if named() || has(&["function"]) => Part::Call,
            "tool_call_response" | "tool_result" | "tool-result" | "function_call_output" | "custom_tool_call_output" | "server_tool_call_response" | "mcp_tool_result" if has(RESULT) => Part::Result,
            _ if inside && has(&[kind]) => Part::Named,
            _ => return None,
        };
        Some((part, kind))
    }
}

/// A text that is a JSON object or list is that object or list: SDKs send messages and arguments so.
fn open(v: &Value, at: At) -> (Cow<'_, Value>, At) {
    match v {
        Value::String(s) if at.json > 0 => match parse_json(s) {
            Some(v) => (Cow::Owned(v), At { json: at.json - 1, ..at }),
            None => (Cow::Borrowed(v), at),
        },
        _ => (Cow::Borrowed(v), at),
    }
}

/// Nothing to write in a message: null, `""`, `{}`, `[]`.
fn blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

/// The role of an object that is a message by its shape, and the object that holds its content. `known`: only a role
/// of `ROLES`.
fn message(m: &Object, known: bool) -> Option<(&str, &Object)> {
    if let Some(role) = m.get("role").and_then(Value::as_str) {
        let is = !role.is_empty() && (!known || ROLES.contains(&role)) && SAID.iter().any(|k| m.contains_key(*k));
        return is.then_some((role, m));
    }
    let role = m.get("type").and_then(Value::as_str).filter(|t| LANGCHAIN.contains(t))?;
    match m.get("data") {
        Some(Value::Object(data)) if m.len() == 2 && data.contains_key("content") => Some((role, data)),
        _ => m.contains_key("content").then_some((role, m)),
    }
}

/// One of the choices of an answer: `{"index": 0, "message": {..}, "finish_reason": "stop"}`.
fn choice(m: &Object) -> bool {
    ["index", "finish_reason", "finishReason"].iter().any(|k| m.contains_key(*k)) && m.get("message").and_then(Value::as_object).is_some_and(|m| message(m, true).is_some())
}

fn is_message(v: &Value) -> bool {
    matches!(v, Value::Object(m) if message(m, true).is_some() || choice(m))
}

fn is_part(v: &Value) -> bool {
    matches!(v, Value::Object(m) if Part::of(m, false).is_some())
}

/// Messages, and nothing else? An answer of OpenAI's Responses API has reasoning and tool calls between them, and
/// LangChain sends a list of lists.
fn all_messages(a: &[Value]) -> bool {
    let list = |a: &[Value]| a.iter().any(is_message) && a.iter().all(|v| is_message(v) || is_part(v));
    list(a) || (!a.is_empty() && a.iter().all(|v| matches!(v, Value::Array(a) if list(a))))
}

fn messages(v: &Value) -> bool {
    is_message(v) || matches!(v, Value::Array(a) if all_messages(a))
}

/// The text of `{"type": "text", "text": "72 degrees"}` with no other key: what an MCP server gives a tool.
fn only_text(v: &Value) -> Option<&Value> {
    let m = v.as_object().filter(|m| m.len() == 2 && m.get("type").and_then(Value::as_str) == Some("text"))?;
    m.get("text").or_else(|| m.get("content")).filter(|t| t.is_string())
}

fn plain(v: &Value) -> bool {
    !(v.is_array() || v.is_object())
}

/// A list that is written on one line, as JSON: plain values, and texts that are short and have no escapes there.
fn one_line(a: &[Value]) -> bool {
    a.iter().all(|v| match v {
        Value::String(s) => s.len() <= 60 && !s.contains(|c: char| c.is_control() || c == '"' || c == '\\') && !s.trim_start().starts_with(['{', '[']),
        v => plain(v),
    })
}

impl Text {
    /// Adds `v` as lines. A value that is empty as a whole adds nothing, but `{}` and `[]` of a tool are its arguments
    /// or its result.
    pub fn add(&mut self, v: &Value, how: As) {
        let (v, at) = open(v, At { depth: 0, json: At::JSON });
        if !blank(&v) || (how == As::Data && !plain(&v)) {
            self.value(&v, how, at);
        }
    }

    /// Adds the attributes of an event that is one message. Its own role wins over `role`, which the name of the event
    /// gives.
    pub fn add_message(&mut self, v: &Value, role: Option<&str>) {
        if let Value::Object(m) = v {
            self.message(m, m.get("role").and_then(Value::as_str).filter(|r| !r.is_empty()).or(role), At { depth: 0, json: At::JSON });
        }
    }

    /// The text, and the keys of messages that are not in it although they had a value.
    pub fn end(mut self) -> (String, BTreeSet<&'static str>) {
        self.out.truncate(self.out.trim_end().len());
        (self.out, self.left_out)
    }

    /// The indent of a new line. In a line (after `key: ` or `- `) nothing.
    fn start(&mut self, at: At) {
        if !(self.out.is_empty() || self.out.ends_with('\n')) {
            return;
        }
        let pad = 2 * at.depth.min(8);
        if self.pad + pad <= self.out.len() - self.pad + 256 {
            self.out.extend(std::iter::repeat_n(' ', pad));
            self.pad += pad;
        }
    }

    fn line(&mut self, s: &str, at: At) {
        self.start(at);
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// `v` is open already.
    fn value(&mut self, v: &Value, how: As, at: At) {
        match v {
            Value::String(s) => self.line(s, at),
            Value::Array(a) if !a.is_empty() => self.list(a, how, at),
            Value::Object(m) if !m.is_empty() => self.object(m, how, at),
            v => self.line(&v.to_string(), at),
        }
    }

    fn list(&mut self, a: &[Value], how: As, at: At) {
        // One after the other: messages, parts, the texts of an MCP answer, and a list of plain values that is all.
        // Other data has a dash for each item.
        let in_a_row = match how {
            As::Messages | As::Content => true,
            As::Any => a.iter().all(is_part) || all_messages(a),
            As::Data => false,
        } || a.iter().all(|v| only_text(v).is_some())
            || (at.depth == 0 && a.iter().all(plain));
        for v in a {
            if !in_a_row {
                self.start(at);
                self.out.push_str("- ");
            } else if blank(v) && matches!(how, As::Messages | As::Content) {
                continue;
            }
            let (v, at) = open(if in_a_row { only_text(v).unwrap_or(v) } else { v }, at);
            match &*v {
                Value::Array(a) if !in_a_row && one_line(a) => self.line(&v.to_string(), at),
                v => self.value(v, how, if in_a_row { at } else { at.under() }),
            }
        }
    }

    fn object(&mut self, m: &Object, how: As, at: At) {
        if how == As::Data {
            return m.iter().for_each(|(k, x)| self.entry(k, x, As::Data, at));
        }
        if let Some((role, m)) = message(m, how != As::Messages) {
            return self.message(m, Some(role), at);
        }
        if let Some((part, kind)) = Part::of(m, how != As::Any) {
            return self.part(m, part, kind, at);
        }
        // `{"text": "Hi"}` is a part of a message with no type (Gemini, Bedrock).
        let part = how == As::Content && m.len() == 1 && BODY.iter().any(|k| m.contains_key(*k));
        if part || choice(m) || (how == As::Messages && !m.contains_key("type")) {
            return self.message(m, m.get("role").and_then(Value::as_str), at);
        }
        // Two keys with messages (`input` and `output`) are both written: their text does not say which is which.
        let mut around = m.iter().filter(|(k, _)| ENVELOPE.contains(&k.as_str())).map(|(k, x)| (k, open(x, at))).filter(|(_, (x, _))| messages(x));
        let around = around.next().filter(|_| around.next().is_none());
        for (k, x) in m {
            match &around {
                Some((key, (x, at))) if *key == k => self.value(x, As::Any, *at),
                _ => self.entry(k, x, As::Any, at),
            }
        }
    }

    /// `key: value`, or `key:` and the value indented under it.
    fn entry(&mut self, k: &str, x: &Value, how: As, at: At) {
        self.start(at);
        self.out.push_str(k);
        let (mut x, mut at) = open(x, at);
        // `content: 72 degrees` for the one text of an MCP answer.
        let text = match &*x {
            Value::Array(a) if a.len() == 1 => only_text(&a[0]).cloned(),
            x => only_text(x).cloned(),
        };
        if let Some(text) = text {
            let (text, inner) = open(&text, at);
            (x, at) = (Cow::Owned(text.into_owned()), inner);
        }
        match &*x {
            Value::Array(a) if one_line(a) => {
                self.out.push_str(": ");
                self.line(&x.to_string(), at);
            }
            x if plain(x) || blank(x) => {
                self.out.push_str(": ");
                self.value(x, how, at);
            }
            x => {
                self.out.push_str(":\n");
                self.value(x, how, at.under());
            }
        }
    }

    fn message(&mut self, m: &Object, role: Option<&str>, at: At) {
        self.start(at);
        let from = self.out.len();
        if let Some(role) = role {
            self.out.push_str(role);
            self.out.push_str(": ");
        }
        let mut end = None;
        for (k, x) in m {
            match k.as_str() {
                "role" if x.is_string() => {}
                "type" if x.as_str().is_some_and(|t| t == "message" || Some(t) == role) => {}
                "id" => self.leave_out("id", x),
                "finish_reason" | "finishReason" => end = Some((k, x)),
                "tool_calls" | "toolCalls" => self.body(x, As::Content, at),
                // One call in OpenAI's older shape: `{"name": .., "arguments": ".."}`.
                "function_call" => match &*open(x, at).0 {
                    Value::Object(call) => self.part(call, Part::Call, "function", at),
                    _ => self.other(k, x, at),
                },
                "message" | "messages" => self.body(x, As::Messages, at),
                // The result of a tool as JSON text.
                "content" if x.is_string() && matches!(role, Some("tool" | "function")) => self.body(x, As::Data, at),
                k if BODY.contains(&k) => self.body(x, As::Content, at),
                _ => self.other(k, x, at),
            }
        }
        if let Some((k, x)) = end.filter(|(_, x)| !(x.is_null() || x.as_str().is_some_and(|r| USUAL_END.iter().any(|u| u.eq_ignore_ascii_case(r))))) {
            self.entry(k, x, As::Any, at);
        }
        // A message that says nothing still ends its line.
        if self.out.len() > from && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn part(&mut self, m: &Object, part: Part, kind: &str, at: At) {
        if part == Part::Aside && ASIDE.iter().all(|k| m.get(*k).is_none_or(blank)) {
            self.entry(kind, &Value::String(String::new()), As::Any, at);
        }
        for (k, x) in m {
            match (part, k.as_str()) {
                (_, "type" | "block_type") => {}
                (Part::Call | Part::Result, "id") => self.leave_out("id", x),
                (Part::Aside, "id") if kind == "reasoning" => self.leave_out("id", x),
                (Part::Text, "text" | "content") => self.body(x, As::Content, at),
                (Part::Aside, k) if ASIDE.contains(&k) => {
                    if !blank(x) {
                        self.entry(kind, x, As::Any, at);
                    }
                }
                (Part::Call, "function") => match x {
                    Value::Object(x) => self.part(x, Part::Call, "function", at),
                    x => self.other(k, x, at),
                },
                (Part::Call, k) if ARGUMENTS.contains(&k) => {
                    let (x, at) = open(x, at);
                    if !blank(&x) {
                        self.value(&x, As::Data, at);
                    }
                }
                (Part::Result, k) if RESULT.contains(&k) => self.result(x, at),
                (_, k) => self.other(k, x, at),
            }
        }
    }

    /// The result of a tool inside a message. The AI SDK puts it in `{"type": "json", "value": ..}`.
    fn result(&mut self, x: &Value, at: At) {
        let typed = x.as_object().filter(|m| m.contains_key("value") && m.keys().all(|k| matches!(k.as_str(), "type" | "value" | "providerOptions")));
        match typed.and_then(|m| Some((m, m.get("type")?.as_str()?))) {
            Some((m, kind @ ("text" | "json" | "content" | "error-text" | "error-json"))) => {
                if kind.starts_with("error") {
                    self.entry("type", &m["type"], As::Data, at);
                }
                if let Some(x) = m.get("providerOptions") {
                    self.leave_out("providerOptions", x);
                }
                self.body(&m["value"], As::Data, at);
            }
            _ => self.body(x, As::Data, at),
        }
    }

    /// What a message or a part of it says: with no key in front.
    fn body(&mut self, x: &Value, how: As, at: At) {
        let (v, at) = open(x, at);
        // An answer that is JSON text is data, if it is not the list of parts as JSON text.
        let parts = |a: &[Value]| a.iter().any(|v| matches!(v, Value::Object(m) if message(m, true).is_some() || Part::of(m, true).is_some()));
        let how = match (how, x, &*v) {
            (As::Content, Value::String(_), Value::Object(_)) => As::Any,
            (As::Content, Value::String(_), Value::Array(a)) if !parts(a) => As::Any,
            _ => how,
        };
        if !blank(&v) || (how == As::Data && !plain(&v)) {
            self.value(&v, how, at);
        }
    }

    /// A key of a message or a part that is not its body.
    fn other(&mut self, k: &str, x: &Value, at: At) {
        match k {
            "index" if x.is_number() => {}
            "providerOptions" => self.leave_out("providerOptions", x),
            "providerMetadata" => self.leave_out("providerMetadata", x),
            "gen_ai.system" | "gen_ai.provider.name" => {}
            _ if blank(x) && !x.is_string() => {}
            _ => self.entry(k, x, As::Any, at),
        }
    }

    fn leave_out(&mut self, k: &'static str, x: &Value) {
        if !blank(x) {
            self.left_out.insert(k);
        }
    }
}
