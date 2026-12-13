//! The readable text of a prompt, an answer, or the arguments and the result of a tool, for `Span.input` and
//! `Span.output` (D675). Not JSON on purpose: text with real line breaks. (The core finds words after JSON escapes
//! too.)
//!
//! Two things come in the same attributes, and they are read in two ways:
//! - **Messages** (`[{"role":"user","parts":[{"type":"text","content":"Hi"}]}]`) become `user: Hi`. The keys of the
//!   format are not content: of a body (`content`, `parts`, ...) only the text is written.
//! - **Data** (the arguments and the result of a tool, an answer that is JSON, any other JSON): every key with its
//!   value, one line each, and a nested value indented under its key. Nothing is left out, not an empty value either.
//!
//! Which of the two is said by what is AROUND a value, never by the look of it: the attribute (`As`), or a message that
//! is known by its whole shape (a role and a content), at the top of the attribute or in an envelope there. Below that,
//! only the content of a message has parts. What is in a text is data, also when it looks like a message: a model can
//! answer `{"type": "tool_call", "id": "orchard"}`, and a tool can take `{"query": {"type": "text", "text": "x"}}`. Both
//! lost a value here once (F171).
//!
//! **Two different values of data have two different texts** (the test `different_data_has_a_different_text`): the lines
//! of a nested value and the further lines of a text are indented, a text in a list that would read as a key has a `|`
//! in front, and a key that would not read as one is written as JSON. Equal are only a text and the plain value that is
//! written the same (`"1"` and `1`), and a text that is JSON and that JSON.
//!
//! What is left out of a message (and of nothing else) is this closed list:
//! - with nothing lost: a `type` that the text shows by itself, `index`, the finish reason of an answer that ended as
//!   usual (`USUAL_END`), a value that is null, `{}` or `[]`, and the provider's name on a message event (the event
//!   stays on the span);
//! - the random `id` of a message, a tool call or a reasoning part (two equal runs must have equal texts), and
//!   `providerOptions` and `providerMetadata` (the settings and the signatures of a provider);
//! - the name of a group of values around a message: of `"usage": {"input_tokens": 12}` the text has `input_tokens: 12`.
//!   With the name, a search for `usage` or `cache` would find every answer;
//! - the object that an SDK puts around what was said: the key of a `Call`, and the class (`id`) of a message of
//!   LangChain. `{"generations": [[{"message": {"lc": 1, "kwargs": {"content": "Hi", "tool_calls": []}}}]]}` is `ai: Hi`;
//! - the `type` of the text parts that an MCP server gives as the result of a tool.
//!
//! The names of the last four go into `left_out`, and the span says them in `magpie.left_out`.
//!
//! Size: the text is at most a few times the JSON, however deep that is, so a small request does not become a large span
//! (D261). A value with more than `LEVELS` levels goes on as JSON on one line; when the indent is still too much,
//! `Text::of` makes the text again with `FEW` levels. And JSON inside a text inside JSON is opened `At::JSON` times, so
//! the stack has a limit too.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::parse_json;

/// What an attribute holds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum As {
    /// The messages of a model call: every object is a message, also with a role that we do not know, or with none.
    Messages,
    /// The content of one message: its parts.
    Content,
    /// Messages or data: messages only when the value as a whole is messages.
    Any,
    /// The input or the output of a call whose SDK puts an object around it; else as `Any`.
    Call,
    /// The arguments of a tool, a text, or the JSON answer of a model.
    Data,
    /// The result of a tool: data, or the texts of an MCP server.
    Result,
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

/// The levels of data that have their own lines; what is deeper is JSON on one line.
const LEVELS: usize = 8;
/// With so few levels no indent is too much: at most 6 spaces in front of a line of 2 bytes, which was 3 bytes of JSON.
const FEW: usize = 3;

/// A text, and the keys of its messages that are not in it although they had a value.
pub type Read = (String, BTreeSet<String>);

pub struct Text {
    out: String,
    /// The bytes of `out` that are indent.
    pad: usize,
    /// `LEVELS` or `FEW`.
    levels: usize,
    /// The indent got too much: `out` is not the text.
    over: bool,
    left_out: BTreeSet<String>,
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
const ENVELOPE: &[&str] = &["messages", "message", "input", "output", "prompt", "response", "choices", "candidates", "generations"];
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
            "reasoning" | "thinking" | "refusal" | "compaction" | "transcription" if has(ASIDE) || has(&[kind]) => Part::Aside,
            "function" if has(&["function"]) || (named() && has(ARGUMENTS)) => Part::Call,
            "tool_call" | "tool_use" | "tool-call" | "function_call" | "custom_tool_call" | "mcp_call" | "server_tool_call" | "server_tool_use" if named() || has(&["function"]) => Part::Call,
            "tool_call_response" | "tool_result" | "tool-result" | "function_call_output" | "custom_tool_call_output" | "server_tool_call_response" | "mcp_tool_result" if has(RESULT) => Part::Result,
            _ if inside && has(&[kind]) => Part::Named,
            _ => return None,
        };
        Some((part, kind))
    }

    /// A part with no type, by its key: the call of a tool and its result, of Gemini and of Bedrock.
    fn by_key(k: &str) -> Option<Part> {
        match k {
            "functionCall" | "toolUse" => Some(Part::Call),
            "functionResponse" | "toolResult" => Some(Part::Result),
            _ => None,
        }
    }
}

/// A list of parts, and nothing else.
fn all_parts(v: &Value) -> bool {
    matches!(v, Value::Array(a) if !a.is_empty() && a.iter().all(|v| matches!(v, Value::Object(m) if Part::of(m, true).is_some())))
}

/// The parts that OpenLLMetry writes as the JSON text of the content of a user or an assistant, and nothing else. (It
/// has the tool calls in attributes of their own.)
pub fn content_parts(v: &Value) -> bool {
    let part = |v: &Value| match v["type"].as_str() {
        Some("text" | "input_text" | "output_text") => v["text"].is_string(),
        Some("image" | "image_url" | "input_image" | "audio" | "input_audio" | "file" | "input_file") => true,
        _ => false,
    };
    v.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(part))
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

fn plain(v: &Value) -> bool {
    !(v.is_array() || v.is_object())
}

/// An object as LangChain writes it, `{"lc": 1, "type": "constructor", "id": ["langchain", "schema", "messages",
/// "HumanMessage"], "kwargs": {"content": "Hi"}}`: its class and its fields.
fn constructor(m: &Object) -> Option<(&str, &Object)> {
    let is = m.len() == 4 && m.get("lc")? == 1 && m.get("type")? == "constructor";
    let (class, kwargs) = (m.get("id")?.as_array()?.last()?.as_str()?, m.get("kwargs")?.as_object()?);
    is.then_some((class, kwargs))
}

/// The role of an object that is a message by its shape, and the object that holds its content. `known`: only a role
/// of `ROLES`.
fn message(m: &Object, known: bool) -> Option<(&str, &Object)> {
    if let Some((class, kwargs)) = constructor(m) {
        // In JavaScript only the class says the role.
        let of = |class: &str| LANGCHAIN.iter().find(|role| class.strip_suffix("Message").is_some_and(|c| c.eq_ignore_ascii_case(role)));
        return message(kwargs, known).or_else(|| Some((*of(class.trim_end_matches("Chunk")).filter(|_| kwargs.contains_key("content"))?, kwargs)));
    }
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

/// A message; one of the choices of an answer (`{"index": 0, "message": {..}, "finish_reason": "stop"}`, and with
/// `content` for Gemini); or a tool call as the Responses API of OpenAI gives it, which can be its whole answer.
fn is_message(v: &Value) -> bool {
    let Value::Object(m) = v else { return false };
    let text = |k: &str| m.get(k).is_some_and(Value::is_string);
    let choice = || ["index", "finish_reason", "finishReason"].iter().any(|k| m.contains_key(*k)) && (within(m, "message") || within(m, "content"));
    message(m, true).is_some() || choice() || (m.get("type").is_some_and(|t| t == "function_call") && text("call_id") && text("name") && text("arguments"))
}

/// The value of `k` is a message.
fn within(m: &Object, k: &str) -> bool {
    m.get(k).and_then(Value::as_object).is_some_and(|m| message(m, true).is_some())
}

/// Messages, and nothing else? An answer of the Responses API has reasoning between them.
fn all_messages(v: &Value) -> bool {
    one_or_lists(v, is_message, |v| is_message(v) || matches!(v, Value::Object(m) if Part::of(m, false).is_some()))
}

/// One value that `is`, or a list of `all` with one that `is`, or a list of such lists: LangChain sends those.
fn one_or_lists(v: &Value, is: impl Fn(&Value) -> bool, all: impl Fn(&Value) -> bool) -> bool {
    let list = |a: &[Value]| a.iter().any(&is) && a.iter().all(&all);
    match v {
        Value::Array(a) => list(a) || (!a.is_empty() && a.iter().all(|v| matches!(v, Value::Array(a) if list(a)))),
        v => is(v),
    }
}

/// Messages of LangChain, and nothing else: known by what only they have, so under any key of a chain.
fn from_langchain(v: &Value) -> bool {
    let is = |v: &Value| {
        let found = v.as_object().and_then(|m| Some((m, message(m, true)?.1)));
        found.is_some_and(|(m, body)| constructor(m).is_some() || (body.contains_key("additional_kwargs") && body.contains_key("response_metadata")))
    };
    one_or_lists(v, is, is)
}

/// What LangGraph takes as a message: `["user", "Hi"]`. Only in `messages`; somewhere else it is a list of two texts.
fn pair(v: &Value) -> Option<(&str, &Value)> {
    match v.as_array()?.as_slice() {
        [Value::String(role), said @ (Value::String(_) | Value::Array(_))] if ROLES.contains(&role.as_str()) => Some((role, said)),
        _ => None,
    }
}

/// An answer of a model in `generations` of LangChain, `{"type": "ChatGeneration", "text": "Hi", "message": {..}}`. The
/// one of a completion model has no message.
fn is_generation(v: &Value) -> bool {
    v.as_object().is_some_and(|m| m.get("text").is_some_and(Value::is_string) && (!m.contains_key("message") || within(m, "message")))
}

/// What an MCP server gives: the texts of `[{"type": "text", "text": "72 degrees"}]`, a list of parts that have nothing
/// else.
fn mcp_texts(v: &Value) -> Option<Vec<&Value>> {
    let text = |v| {
        let m = Value::as_object(v).filter(|m| m.len() == 2 && m.get("type").is_some_and(|t| t == "text"))?;
        m.get("text").filter(|t| t.is_string())
    };
    v.as_array().filter(|a| !a.is_empty())?.iter().map(text).collect()
}

/// The texts of the parts of a content, as LangChain makes one text of them.
fn joined(content: &Value) -> Option<String> {
    Some(content.as_array()?.iter().filter_map(|x| x.as_str().or(x["text"].as_str())).collect())
}

/// A content with more than one text, with them as one: a word can go over the end of a part (`In Mum`, `bai.`).
fn one_text(content: &Value) -> Option<Value> {
    let (texts, more): (Vec<&Value>, Vec<&Value>) = content.as_array()?.iter().partition(|x| x.is_string() || (x["type"] == "text" && x["text"].is_string()));
    let text: String = texts.iter().filter_map(|x| x.as_str().or(x["text"].as_str())).collect();
    if texts.len() < 2 || joined(content)? != text {
        return None;
    }
    Some(if more.is_empty() { text.into() } else { std::iter::once(Value::from(text)).chain(more.into_iter().cloned()).collect() })
}

/// A list that is written on one line, as JSON: plain values, and texts that are short and have no escapes there.
fn one_line(a: &[Value]) -> bool {
    a.iter().all(|v| match v {
        Value::String(s) => s.len() <= 60 && !s.contains(|c: char| c.is_control() || c == '"' || c == '\\') && !s.trim_start().starts_with(['{', '[']),
        v => plain(v),
    })
}

/// A key that its line would not give back: `a: b`, or one with a line break.
fn odd_key(k: &str) -> bool {
    k.is_empty() || k.contains(": ") || k.contains('\n') || k.starts_with([' ', '"', '{', '[']) || k.starts_with("- ") || k.starts_with("* ")
}

/// A text of a list that would read as an object or a list: `- city: Mumbai`.
fn reads_as_data(s: &str) -> bool {
    let line = s.split('\n').next().unwrap_or_default();
    line.contains(": ") || line.ends_with(':') || line.starts_with("- ") || line.starts_with("* ") || line == "|"
}

impl Text {
    /// The text that `write` makes.
    pub fn of(write: impl Fn(&mut Text)) -> Read {
        Text::with(LEVELS, &write).or_else(|| Text::with(FEW, &write)).expect("with few levels no indent is too much")
    }

    /// None: the indent got too much.
    fn with(levels: usize, write: &impl Fn(&mut Text)) -> Option<Read> {
        let mut t = Text { out: String::new(), pad: 0, levels, over: false, left_out: BTreeSet::new() };
        write(&mut t);
        if t.out.ends_with('\n') {
            t.out.pop();
        }
        (!t.over).then_some((t.out, t.left_out))
    }

    /// Adds `v` as lines. A value that is empty as a whole adds nothing, but `{}` and `[]` of a tool are its arguments
    /// or its result.
    pub fn add(&mut self, v: &Value, how: As) {
        let (v, at) = open(v, At { depth: 0, json: At::JSON });
        match how {
            As::Data | As::Result if blank(&v) && !plain(&v) => self.data(&v, at),
            _ if blank(&v) => {}
            As::Messages => self.messages(&v, at),
            As::Content => self.content(&v, at),
            As::Any => self.any(&v, at),
            As::Call => self.call(&v, at),
            As::Data => self.data(&v, at),
            As::Result => self.result(&v, at),
        }
    }

    /// Adds the attributes of an event that is one message. Its own role wins over `role`, which the name of the event
    /// gives.
    pub fn add_message(&mut self, v: &Value, role: Option<&str>) {
        if let Value::Object(m) = v {
            self.message(m, m.get("role").and_then(Value::as_str).filter(|r| !r.is_empty()).or(role), At { depth: 0, json: At::JSON });
        }
    }

    // Data. `v` is open already, and the key or the dash of its line is written.

    fn data(&mut self, v: &Value, at: At) {
        match v {
            Value::Object(m) if self.has_lines(v, at) => m.iter().for_each(|(k, x)| self.entry(k, x, at)),
            Value::Array(a) if self.has_lines(v, at) => a.iter().for_each(|x| self.item("- ", x, at)),
            Value::String(s) => self.text(s, at),
            v => self.text(&v.to_string(), at),
        }
    }

    /// Not on the line of its key.
    fn has_lines(&self, v: &Value, at: At) -> bool {
        at.depth < self.levels
            && match v {
                Value::Array(a) => !one_line(a),
                Value::Object(m) => !m.is_empty(),
                _ => false,
            }
    }

    /// `key: value`, or `key:` and the value indented under it.
    fn entry(&mut self, k: &str, x: &Value, at: At) {
        self.start(at);
        if odd_key(k) {
            self.out.push_str(&Value::from(k).to_string());
        } else {
            self.out.push_str(k);
        }
        let (x, at) = open(x, at.under());
        self.out.push_str(if self.has_lines(&x, at) { ":\n" } else { ": " });
        self.data(&x, at);
    }

    /// `- value` of a list, or `* text` of an MCP server.
    fn item(&mut self, mark: &str, x: &Value, at: At) {
        self.start(at);
        self.out.push_str(mark);
        let (x, at) = open(x, at.under());
        if x.as_str().is_some_and(reads_as_data) {
            self.out.push_str("|\n");
            self.indent(at);
        }
        self.data(&x, at);
    }

    /// A text with its line breaks. Its further lines are indented under its key; an empty one stays empty.
    fn text(&mut self, s: &str, at: At) {
        if at.depth == 0 {
            self.out.push_str(s);
            return self.out.push('\n');
        }
        for (i, line) in s.split('\n').enumerate() {
            if i > 0 && !line.is_empty() {
                self.indent(at);
            }
            self.out.push_str(line);
            self.out.push('\n');
        }
    }

    /// The indent of a new line. In a line (after `- `) nothing.
    fn start(&mut self, at: At) {
        if self.out.is_empty() || self.out.ends_with('\n') {
            self.indent(at);
        }
    }

    fn indent(&mut self, at: At) {
        let (pad, rest) = (2 * at.depth, self.out.len() - self.pad);
        if self.levels > FEW && self.pad + pad > rest + rest / 2 + 256 {
            self.over = true;
            return;
        }
        self.out.extend(std::iter::repeat_n(' ', pad));
        self.pad += pad;
    }

    /// The result of a tool. Of the parts of an MCP server only the texts are written: the one of a list as it is, each
    /// of more and those of `{"content": [..], "isError": false}` after a `*`. Only here, at the top of a result.
    fn result(&mut self, x: &Value, at: At) {
        let (x, at) = open(x, at);
        if let Some(texts) = mcp_texts(&x) {
            self.leave_out("type", &x);
            return match texts[..] {
                [text] => {
                    let (text, at) = open(text, at);
                    self.data(&text, at);
                }
                _ => texts.iter().for_each(|x| self.item("* ", x, at)),
            };
        }
        let answer = x.as_object().filter(|m| m.keys().all(|k| matches!(k.as_str(), "content" | "isError" | "structuredContent" | "_meta")));
        let Some((m, texts)) = answer.and_then(|m| Some((m, mcp_texts(m.get("content")?)?))) else { return self.data(&x, at) };
        self.leave_out("type", &x);
        for (k, x) in m {
            if k == "content" {
                self.start(at);
                self.out.push_str("content:\n");
                texts.iter().for_each(|x| self.item("* ", x, at.under()));
            } else {
                self.entry(k, x, at);
            }
        }
    }

    // Messages. They have no indent.

    /// The input or the output of a call in the object that its SDK puts around it: LangSmith's `{"output": "Hi"}` of a
    /// chain and `{"prompts": ["Hi"]}` of a completion model, and `{"prompt": "Hi", "system": ".."}` of the AI SDK.
    fn call(&mut self, v: &Value, at: At) {
        let around = |m: &Object, k: &str, x: &Value| match k {
            // `[]` and `{}` are what a step gave; null is nothing.
            "input" | "output" => m.len() == 1 && (x.is_string() || x.is_null() || !blank(x)),
            "prompts" => m.len() == 1 && matches!(x, Value::Array(a) if matches!(a[..], [Value::String(_)])),
            "prompt" => x.is_string() && m.keys().all(|k| k == "prompt" || k == "system"),
            _ => false,
        };
        let Some((m, (k, x))) = v.as_object().and_then(|m| Some((m, m.iter().find(|(k, x)| around(m, k, x))?))) else { return self.any(v, at) };
        self.leave_out(k, x);
        match x {
            x if blank(x) => {}
            Value::Array(a) if k == "prompts" => self.said(&a[0], false, at),
            // What is in a text is data.
            x if plain(x) => self.said(x, false, at),
            x => self.any(x, at),
        }
        m.iter().filter(|(other, _)| *other != k).for_each(|(k, x)| self.entry(k, x, at));
    }

    /// An attribute that can hold messages or data.
    fn any(&mut self, v: &Value, at: At) {
        if all_messages(v) {
            return self.messages(v, at);
        }
        match v {
            Value::Object(m) => self.envelope(m, at),
            v => self.data(v, at),
        }
    }

    /// An object that is no message: messages in an envelope, or data.
    fn envelope(&mut self, m: &Object, at: At) {
        if let Some((_, kwargs)) = constructor(m) {
            self.leave_out("id", &m["id"]);
            return self.envelope(kwargs, at);
        }
        // The prompt of a template of LangChain.
        if let (2, Some(text @ Value::String(_)), Some("StringPromptValue")) = (m.len(), m.get("text"), m.get("type").and_then(Value::as_str)) {
            self.leave_out("type", &m["type"]);
            return self.said(text, false, at);
        }
        // The answer of a model as its API gives it: OpenAI's two, and Gemini's. (Anthropic's is a message.)
        let response = m.get("object").is_some_and(|o| o == "response") && m.get("output").is_some_and(Value::is_array);
        let generations = m.get("generations").is_some_and(|x| one_or_lists(x, is_generation, is_generation));
        let said = |k: &str, x: &Value| match k {
            "output" if response => true,
            "generations" if generations => true,
            "messages" if one_or_lists(x, |v| pair(v).is_some(), |v| pair(v).is_some() || is_message(v)) => true,
            k => (ENVELOPE.contains(&k) && all_messages(x)) || from_langchain(x),
        };
        let answer = response || generations || ["choices", "candidates"].iter().any(|k| m.get(*k).is_some_and(all_messages));
        match m.iter().filter(|(k, x)| said(k, x)).count() {
            0 => m.iter().for_each(|(k, x)| self.entry(k, x, at)),
            n => {
                for (k, x) in m {
                    match k.as_str() {
                        k if said(k, x) => {
                            // Two keys with messages (`input` and `output`) are both written: their text does not say
                            // which is which. And a key of a chain (`history`) is.
                            if n > 1 || !ENVELOPE.contains(&k) {
                                self.out.push_str(k);
                                self.out.push_str(":\n");
                            }
                            if generations && k == "generations" {
                                self.generations(x, at);
                            } else {
                                self.messages(x, at);
                            }
                        }
                        "id" if response => self.leave_out("id", x),
                        "type" if generations && x == "LLMResult" => {}
                        k if answer => self.other(k, x, at),
                        k => self.entry(k, x, at),
                    }
                }
            }
        }
    }

    /// The answers of a model as LangChain gives them. The text of one is the content of its message.
    fn generations(&mut self, v: &Value, at: At) {
        let Value::Object(m) = v else { return v.as_array().into_iter().flatten().for_each(|x| self.generations(x, at)) };
        let content = m.get("message").and_then(Value::as_object).and_then(|m| message(m, true)?.1.get("content"));
        let in_message = |x: &Value| content.is_some_and(|c| c == x || joined(c).as_deref() == x.as_str());
        let one = m.get("text").filter(|x| in_message(x)).and(content).and_then(one_text);
        match (m.get("message"), one) {
            (Some(Value::Object(x)), Some(one)) => {
                let (role, said) = message(x, true).expect("its content");
                if constructor(x).is_some() {
                    self.leave_out("id", &x["id"]);
                }
                let mut said = said.clone();
                said.insert("content".into(), one);
                self.message(&said, Some(role), at);
            }
            (Some(x), _) => self.messages(x, at),
            (None, _) => self.said(&m["text"], false, at),
        }
        for (k, x) in m {
            match k.as_str() {
                "message" => {}
                "type" if x.as_str().is_some_and(|t| matches!(t, "Generation" | "ChatGeneration" | "GenerationChunk" | "ChatGenerationChunk")) => {}
                "text" if blank(x) || !m.contains_key("message") || in_message(x) => {}
                _ => self.other(k, x, at),
            }
        }
    }

    fn messages(&mut self, v: &Value, at: At) {
        match v {
            Value::Array(_) if pair(v).is_some() => {
                let (role, said) = pair(v).expect("a pair");
                self.message(&Map::from_iter([("content".to_owned(), said.clone())]), Some(role), at);
            }
            Value::Array(a) => {
                for x in a.iter().filter(|x| !blank(x)) {
                    let (x, at) = open(x, at);
                    self.messages(&x, at);
                }
            }
            Value::Object(m) => {
                if let Some((role, body)) = message(m, false) {
                    if constructor(m).is_some() {
                        self.leave_out("id", &m["id"]);
                    }
                    self.message(body, Some(role), at);
                } else if let Some((part, kind)) = Part::of(m, true) {
                    self.part(m, part, kind, at);
                } else if !m.contains_key("type") && SAID.iter().chain(&["message", "messages"]).any(|k| m.contains_key(*k)) {
                    self.message(m, None, at); // `{"text": "Hi", "files": []}` of Mastra, and a choice
                } else {
                    self.data(v, at);
                }
            }
            v => self.data(v, at),
        }
    }

    fn message(&mut self, m: &Object, role: Option<&str>, at: At) {
        if let Some(role) = role {
            self.out.push_str(role);
            self.out.push_str(": ");
        }
        let from = self.out.len();
        let mut end = None;
        // What it says first.
        for (k, x) in m.get_key_value("content").into_iter().chain(m.iter().filter(|(k, _)| *k != "content")) {
            match k.as_str() {
                "role" if x.is_string() => {}
                "type" if x.as_str().is_some_and(|t| t == "message" || Some(t) == role) => {}
                "id" => self.leave_out("id", x),
                "finish_reason" | "finishReason" => end = Some((k, x)),
                // A text is what somebody said, or the result of a tool, which can be an object too.
                "content" if matches!(role, Some("tool" | "function")) && !all_parts(x) => self.said(x, true, at),
                "content" | "text" if x.is_string() => self.said(x, false, at),
                "message" | "messages" | "content" if k != "content" || within(m, "content") => {
                    let (x, at) = open(x, at);
                    if !blank(&x) {
                        self.messages(&x, at);
                    }
                }
                // These can come as JSON text: a span has no objects in its attributes, and neither has an event.
                k if BODY.contains(&k) || k == "tool_calls" || k == "toolCalls" => self.parts(x, at),
                // One call in OpenAI's older shape: `{"name": .., "arguments": ".."}`.
                "function_call" => match &*open(x, at).0 {
                    Value::Object(call) => self.part(call, Part::Call, "function", at),
                    _ => self.other(k, x, at),
                },
                _ => self.other(k, x, at),
            }
        }
        if let Some((k, x)) = end.filter(|(_, x)| !(x.is_null() || x.as_str().is_some_and(|r| USUAL_END.iter().any(|u| u.eq_ignore_ascii_case(r))))) {
            self.entry(k, x, at);
        }
        // A message that says nothing still has its line.
        if self.out.len() == from && role.is_some() {
            self.out.truncate(from - 1);
            self.out.push('\n');
        }
    }

    /// A text of a message, with no key in front. JSON in it is data: it is what the user or the model wrote.
    fn said(&mut self, x: &Value, result: bool, at: At) {
        let (x, at) = open(x, at);
        if blank(&x) && plain(&x) {
            return;
        }
        if result {
            self.result(&x, at);
        } else {
            self.data(&x, at);
        }
    }

    fn parts(&mut self, x: &Value, at: At) {
        let (x, at) = open(x, at);
        if !blank(&x) {
            self.content(&x, at);
        }
    }

    /// The content of a message: its parts, or one of them. Another object is an answer that is not text: data.
    fn content(&mut self, v: &Value, at: At) {
        match v {
            Value::Array(a) => {
                for x in a.iter().filter(|x| !blank(x)) {
                    match x {
                        Value::Object(m) if Part::of(m, true).is_none() => self.other_part(m, at),
                        x => self.content(x, at),
                    }
                }
            }
            Value::Object(m) => match Part::of(m, true) {
                Some((part, kind)) => self.part(m, part, kind, at),
                None if m.len() == 1 => self.other_part(m, at), // `{"parts": [..]}` of Gemini
                None => self.data(v, at),
            },
            v => self.said(v, false, at),
        }
    }

    /// A part with no type, of Gemini or Bedrock (`{"text": "Hi"}`, `{"functionCall": {"name": .., "args": {..}}}`), or
    /// one of a kind that we do not know: data.
    fn other_part(&mut self, m: &Object, at: At) {
        let known = |k: &String| BODY.contains(&k.as_str()) || Part::by_key(k).is_some();
        let untyped = !m.contains_key("type") && m.keys().any(known);
        for (k, x) in m {
            match (Part::by_key(k), x) {
                (Some(part), Value::Object(x)) if untyped => self.part(x, part, k, at),
                _ if untyped && BODY.contains(&k.as_str()) => self.body(k, x, at),
                _ if untyped => self.other(k, x, at),
                _ if x.is_string() || !blank(x) => self.entry(k, x, at),
                _ => {}
            }
        }
    }

    /// What a part says, with no key in front: a text, or a list of parts. An object is data.
    fn body(&mut self, k: &str, x: &Value, at: At) {
        if x.is_array() || matches!(k, "parts" | "blocks") {
            self.parts(x, at);
        } else {
            self.said(x, false, at);
        }
    }

    fn part(&mut self, m: &Object, part: Part, kind: &str, at: At) {
        for (k, x) in m {
            match (part, k.as_str()) {
                (_, "type" | "block_type") => {}
                (Part::Call | Part::Result, "id") => self.leave_out("id", x),
                (Part::Aside, "id") if kind == "reasoning" => self.leave_out("id", x),
                (Part::Text, k @ ("text" | "content")) => self.body(k, x, at),
                (Part::Aside, k) if ASIDE.contains(&k) || k == kind => {
                    let from = self.out.len();
                    self.out.push_str(kind);
                    self.out.push_str(": ");
                    let empty = self.out.len();
                    self.body(k, x, at);
                    if self.out.len() == empty {
                        self.out.truncate(from); // it says nothing (the reasoning that OpenAI keeps for itself)
                    }
                }
                (Part::Call, "function") if x.is_object() => self.part(x.as_object().expect("an object"), Part::Call, "function", at),
                (Part::Call, k) if ARGUMENTS.contains(&k) => self.said(x, false, at),
                (Part::Result, "output") if kind == "tool-result" => self.ai_sdk_result(x, at),
                (Part::Result, k) if RESULT.contains(&k) => self.said(x, true, at),
                (Part::Named, k) if k == kind => self.entry(k, x, at),
                (_, k) => self.other(k, x, at),
            }
        }
    }

    /// The AI SDK puts the result of a tool in `{"type": "json", "value": ..}`.
    fn ai_sdk_result(&mut self, x: &Value, at: At) {
        let m = x.as_object().filter(|m| m.contains_key("value") && m.keys().all(|k| matches!(k.as_str(), "type" | "value" | "providerOptions")));
        match m.and_then(|m| Some((m, m.get("type")?.as_str()?))) {
            Some((m, kind @ ("text" | "json" | "content" | "error-text" | "error-json"))) => {
                self.leave_out("type", &m["type"]);
                self.leave_out("providerOptions", m.get("providerOptions").unwrap_or(&Value::Null));
                if kind.starts_with("error") {
                    // `* error: ..`: the tool failed. No key of data is written so (`odd_key`).
                    self.start(at);
                    self.out.push_str("* ");
                    self.entry("error", &m["value"], at);
                } else {
                    self.said(&m["value"], true, at);
                }
            }
            _ => self.said(x, true, at),
        }
    }

    /// A key of a message, a part or an answer that is not what it says.
    fn other(&mut self, k: &str, x: &Value, at: At) {
        match k {
            "index" if x.is_number() => {}
            "providerOptions" | "providerMetadata" => self.leave_out(k, x),
            "gen_ai.system" | "gen_ai.provider.name" => {}
            _ => self.around(k, x, at),
        }
    }

    /// What is around a message: a line for each value that is set, without the names of the groups (`usage`).
    fn around(&mut self, k: &str, x: &Value, at: At) {
        let (open, inner) = open(x, at);
        match &*open {
            v if plain(v) && !v.is_null() => self.entry(k, x, at),
            v if blank(v) => {}
            v => {
                self.leave_out(k, v);
                // JSON in a text is data, as everywhere.
                if x.is_string() {
                    self.data(v, inner);
                } else {
                    self.group(v, at);
                }
            }
        }
    }

    fn group(&mut self, v: &Value, at: At) {
        match v {
            Value::Object(m) => m.iter().for_each(|(k, x)| self.around(k, x, at)),
            Value::Array(a) if !one_line(a) => a.iter().for_each(|x| self.group(x, at)),
            v if blank(v) => {}
            v => self.said(v, false, at),
        }
    }

    fn leave_out(&mut self, k: &str, x: &Value) {
        if !blank(x) && !self.left_out.contains(k) {
            self.left_out.insert(k.to_owned());
        }
    }
}

#[cfg(test)]
mod tests;
