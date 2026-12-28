//! JSON values of spans and filters (`attributes`, `events`), read the same way in every build.
//!
//! `serde_json` reads a JSON object into its `Value` in another way when one of its features is on: with
//! `raw_value`, an object whose first key is `$serde_json::private::RawValue` becomes the JSON that the value
//! under that key holds (`{"a": {"$serde_json::private::RawValue": "1"}}` is read as `{"a": 1}`), or is an error.
//! Cargo turns a feature on for every crate of a build when one crate asks for it: `magpie-server` has `raw_value`
//! through axum, and any application that uses this crate can have it. The store writes such an object into its
//! write log, its export lines and its stored events as it is, so it must read it back as it is: a span that was
//! accepted came back changed after a replay of the log, and a span with the key in `events` was read with no
//! events at all (F62).
//!
//! So no `Value` of a span or a filter is read with the reader of `Value` itself. `Plain` builds the value from
//! what the JSON holds, and a key is a key.

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

/// The deepest a JSON value of a span may be nested (`attributes`, `events`).
///
/// A list or an object is one level, and what is in it is one level deeper. A span with a deeper value is refused when
/// it comes in, before the write log (`Error::InvalidSpan`). The limit of a filter is `MAX_FILTER_DEPTH`.
///
/// A value that Rust code builds can be deeper than the stack is. The store answers it with the same error, not with a
/// stack overflow. A caller that keeps such a value still owns it, and must take it apart: its own drop calls itself
/// for each level.
// Why a rule, and why this number: the reader of JSON (`serde_json`) stops at 128 levels, and every place that holds a
// span puts levels of its own around it (a record of the write log: four around `attributes`; a line of an export; an
// answer of the server).
//
// A span that was just under 128 was accepted, its write was answered, and the store could not read its own log after a
// crash. 64 is far under every reader, and far over what a trace holds.
//
// The levels are counted on the value itself, with a loop, before anything that calls itself for each level touches it,
// and before every other reason to return (a store that is read-only or has failed, a span that is invalid in another
// way). A span that the store took over and refuses is let go level by level.
pub const MAX_JSON_DEPTH: usize = 64;

/// The deepest a filter may be nested, the SAME for a query and for a delete.
///
/// These are one level deeper than the filter they are in:
///
/// - each `and`, `or` and `not`
/// - each span condition of a trace filter (`root`, `any_span`)
///
/// A list or an object in a value of `attributes` counts on from there. A deeper filter is refused
/// (`Error::InvalidQuery`). A filter of a real query has 2 to 5 levels.
// `query::check_levels` counts them. Why this number: a delete by filter is a record of the write log, and one level of
// a filter can be two levels of JSON (an `and` is a list and an object).
//
// With 32, no record that the store writes is deeper than 100 levels of JSON (wal.rs, test
// `no_record_of_this_build_is_deeper_than_100_levels`: the deepest is measured there), far under the 128 where the
// reader of JSON stops. (With 64, a delete by 64 levels of `and` was a record of 133 levels: the store took the delete
// and could not read its own log.)
pub const MAX_FILTER_DEPTH: usize = 32;

/// Is the value nested deeper than `max` levels? With a list of its own, not by calls of itself: a value that a
/// caller of the library made in memory can be deeper than the stack is.
pub(crate) fn deeper_than(v: &Value, max: usize) -> bool {
    let mut todo = vec![(v, 1usize)];
    while let Some((v, level)) = todo.pop() {
        let inside = |c: &&Value| c.is_array() || c.is_object();
        match v {
            Value::Array(list) if level <= max => todo.extend(list.iter().filter(inside).map(|c| (c, level + 1))),
            Value::Object(object) if level <= max => todo.extend(object.values().filter(inside).map(|c| (c, level + 1))),
            Value::Array(_) | Value::Object(_) => return true,
            _ => {}
        }
    }
    false
}

/// The reader of `serde_json` stops at this level of a text: it reads 127 levels, and the 128th `[` or `{` is the
/// error "recursion limit exceeded" (`remaining_depth` and `check_recursion!` in `de.rs` of 1.0.154).
pub(crate) const READER_DEPTH: usize = 128;

/// A text of a caller up to this many levels is read on the caller's thread: at most 16 levels of the type that
/// needs the most stack per level (`not` of a trace filter: more than 16 and at most 24 KiB a level in a debug
/// build, F62) take at most 384 KiB there. A deeper text is read on a thread of its own (`TEXT_STACK`).
const INLINE_DEPTH: usize = 16;

/// The stack of the thread that reads a deeper text. The reader stops at 128 levels, and 127 levels of `not`
/// took at most 3 MiB in a debug build (F62); the same number as the thread that reads the write log at `open`.
const TEXT_STACK: usize = 16 << 20;

/// How deep the lists and objects of a JSON text are in each other, and where the first `[` or `{` is that is at
/// `READER_DEPTH` (line from 1, column in bytes from 1). A loop over
/// the bytes: a text in quotes is passed over, with its escapes. For every part of a text that the reader takes,
/// this is the depth that the reader reaches, so the reader never goes deeper than this count.
pub(crate) fn text_depth(text: &[u8]) -> (usize, Option<(usize, usize)>) {
    let (mut depth, mut deepest, mut in_text, mut escaped) = (0usize, 0usize, false, false);
    let (mut line, mut line_start, mut too_deep) = (1usize, 0usize, None);
    for (i, &b) in text.iter().enumerate() {
        match b {
            _ if escaped => escaped = false,
            b'\\' if in_text => escaped = true,
            b'"' => in_text = !in_text,
            b'\n' => (line, line_start) = (line + 1, i + 1),
            b'[' | b'{' if !in_text => {
                depth += 1;
                deepest = deepest.max(depth);
                if depth >= READER_DEPTH && too_deep.is_none() {
                    too_deep = Some((line, i + 1 - line_start));
                }
            }
            b']' | b'}' if !in_text => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    (deepest, too_deep)
}

/// Reads a JSON text that comes from outside the process (a request of the server, a call of a package, a line
/// of an import) into a typed value with the reader of `serde_json`, and never needs more stack of the caller's
/// thread than `INLINE_DEPTH` levels take. The reader calls itself for each level of the text, and 127 levels of
/// `not` of a trace filter needed more than 2 MiB in a debug build: a tokio thread of `magpie-server` and of the
/// Node package has 2 MiB, and a stack overflow ends the process (F65). So the levels are counted first, with a
/// loop: a text that the reader would stop in is the error of the reader at once, and a text deeper than
/// `INLINE_DEPTH` is read on a thread of its own with `TEXT_STACK`. A lone half of a UTF-16 surrogate pair is read
/// as U+FFFD (`lone_surrogates`).
pub(crate) fn read<T: serde::de::DeserializeOwned + Send>(text: &[u8]) -> serde_json::Result<T> {
    read_counted(text).map(|(v, _)| v)
}

/// `read`, and the count of lone halves of UTF-16 surrogate pairs that were read as U+FFFD.
pub(crate) fn read_counted<T: serde::de::DeserializeOwned + Send>(text: &[u8]) -> serde_json::Result<(T, u64)> {
    use serde::de::Error;
    let (text, replaced) = lone_surrogates(text);
    let text: &[u8] = &text;
    let value = match text_depth(text) {
        (_, Some((line, column))) => Err(serde_json::Error::custom(format!("recursion limit exceeded at line {line} column {column}"))),
        (depth, None) if depth <= INLINE_DEPTH => serde_json::from_slice(text),
        _ => std::thread::scope(|s| match std::thread::Builder::new().name("magpie-json".into()).stack_size(TEXT_STACK).spawn_scoped(s, || serde_json::from_slice(text)) {
            Ok(reader) => reader.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(e) => Err(serde_json::Error::custom(format!("cannot start a thread to read a JSON text: {e}"))),
        }),
    };
    value.map(|v| (v, replaced))
}

/// A JSON text with each lone half of a UTF-16 surrogate pair in its strings written as `\uFFFD`, and their count
/// (D-ur-1, user review F1). JSON allows any `\uXXXX` escape (RFC 8259 section 7), and `JSON.stringify` and Python's
/// `json.dumps` write a text cut inside an emoji (`"...\ud83d"`) so. Rust has no `String` for it, so the reader of
/// `serde_json` refuses the WHOLE text ("unexpected end of hex escape"): one cut prompt lost a batch of 21 spans of
/// the OpenTelemetry JS SDK. U+FFFD is what an encoder to UTF-8 makes of such a half (`TextEncoder`, so the JS SDK's
/// protobuf exporter sends it), and what `String::from_utf16_lossy` gives. A pair (a high half and then a low
/// half) stays as it is. The escape and `\uFFFD` have the same length: a line and a column of a later error do not
/// move. A text with no lone half is not copied.
pub(crate) fn lone_surrogates(text: &[u8]) -> (std::borrow::Cow<'_, [u8]>, u64) {
    let unit = |at: usize| -> Option<u16> {
        let h = text.get(at..at + 4)?;
        h.iter().all(u8::is_ascii_hexdigit).then(|| h.iter().fold(0u16, |n, d| n << 4 | (*d as char).to_digit(16).unwrap_or(0) as u16))
    };
    let escape = |at: usize| (text.get(at) == Some(&b'\\') && text.get(at + 1) == Some(&b'u')).then(|| unit(at + 2)).flatten();
    let (mut out, mut replaced, mut in_text, mut i): (Option<Vec<u8>>, u64, bool, usize) = (None, 0, false, 0);
    while i < text.len() {
        match text[i] {
            b'"' => in_text = !in_text,
            b'\\' if in_text => {
                match escape(i) {
                    // A high half with a low half right after it: one character.
                    Some(0xD800..=0xDBFF) if matches!(escape(i + 6), Some(0xDC00..=0xDFFF)) => i += 6,
                    Some(0xD800..=0xDFFF) => {
                        out.get_or_insert_with(|| text.to_vec())[i + 2..i + 6].copy_from_slice(b"FFFD");
                        replaced += 1;
                    }
                    _ => {}
                }
                // Past the escape: `\u` and 4 digits, or `\` and the one character it escapes.
                i += if escape(i).is_some() { 5 } else { 1 };
            }
            _ => {}
        }
        i += 1;
    }
    (out.map_or(std::borrow::Cow::Borrowed(text), std::borrow::Cow::Owned), replaced)
}

/// Lets a JSON value go level by level, with a work list. The value's own drop calls itself for each level, so the
/// drop of a value 200,000 levels deep ends the process (a stack overflow). For a value that the store took over
/// and refuses (`Store::add`): the error must reach the caller.
pub(crate) fn drop_flat(v: Value) {
    let mut todo = vec![v];
    while let Some(v) = todo.pop() {
        match v {
            Value::Array(list) => todo.extend(list),
            Value::Object(object) => todo.extend(object.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// Reads any JSON value into a `Value`. Every key of an object is a plain key.
pub(crate) struct Plain;

impl<'de> DeserializeSeed<'de> for Plain {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(Plain)
    }
}

impl<'de> Visitor<'de> for Plain {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number)) // as `Value` reads a number that is not finite
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Plain.deserialize(d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut list = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(v) = seq.next_element_seed(Plain)? {
            list.push(v);
        }
        Ok(Value::Array(list))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            object.insert(key, map.next_value_seed(Plain)?);
        }
        Ok(Value::Object(object))
    }
}

/// For a field `Option<Value>`: `null` and a missing field are None. With
/// `#[serde(default, deserialize_with = "crate::json::optional")]`.
pub(crate) fn optional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    struct Opt;
    impl<'de> Visitor<'de> for Opt {
        type Value = Option<Value>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON value or null")
        }
        fn visit_none<E>(self) -> Result<Option<Value>, E> {
            Ok(None)
        }
        fn visit_unit<E>(self) -> Result<Option<Value>, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Option<Value>, D::Error> {
            Plain.deserialize(d).map(Some)
        }
    }
    d.deserialize_option(Opt)
}

/// A JSON text as a `Value`: the whole text must be one value. A lone half of a UTF-16 surrogate pair is U+FFFD
/// (`lone_surrogates`).
pub(crate) fn from_str(text: &str) -> serde_json::Result<Value> {
    let (text, _) = lone_surrogates(text.as_bytes());
    let mut de = serde_json::Deserializer::from_slice(&text);
    let value = Plain.deserialize(&mut de)?;
    de.end()?;
    Ok(value)
}

/// One span as the write log holds it: floats that need an exact round trip, the largest integers, and the keys
/// that a feature of `serde_json` reads in its own way.
pub(crate) const PROBE: &str = r#"{"traceId":"t","spanId":"s","parentSpanId":null,"name":"","kind":"k","model":null,"userId":null,"sessionId":null,"service":null,"environment":null,"tags":[],"startedAt":1,"endedAt":null,"inputTokens":0,"outputTokens":0,"cost":0.30000000000000004,"status":"unset","error":null,"input":"in","output":"","attributes":{"$serde_json::private::Number":"12.50","n":{"$serde_json::private::RawValue":"1","big":18446744073709551615,"f":1.0000000000000002,"l":[null,true,"q \" \n"],"neg":-9223372036854775808}},"events":[{"$serde_json::private::RawValue":5,"z":5e-324}]}"#;

/// Does this build read a span of the write log and write it again with the same bytes? Asked once in a process,
/// by every `Store::open`. It does not when the build has a feature of `serde_json` that changes how a number or
/// an object is read and that `Plain` does not cover (`arbitrary_precision`), or when `float_roundtrip` is gone:
/// then an accepted span would come back changed from the log, with no word. The store does not open instead.
pub(crate) fn check_build() -> crate::Result<()> {
    static SAME: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let same = *SAME.get_or_init(|| serde_json::from_str::<crate::Span>(PROBE).ok().and_then(|s| serde_json::to_string(&s).ok()).as_deref() == Some(PROBE));
    if same {
        return Ok(());
    }
    Err(crate::Error::Io(std::io::Error::other(
        "this build of magpiedb does not read a span of its write log back as it wrote it: `serde_json` has a feature in this build that changes how JSON is read (such as arbitrary_precision), or float_roundtrip is off, or a value of a span is read with the reader of `serde_json::Value`. No store opens, so that no accepted span changes",
    )))
}

/// A text that `write_span` writes: given to serde as bytes, which nothing else in a span is, so that `Compact` writes it.
pub(crate) struct Text<'a>(&'a str);

impl serde::Serialize for Text<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0.as_bytes())
    }
}

/// The plain layout of `serde_json` (no spaces), and bytes as a JSON text. `serde_json` looks at each byte of a text on
/// its own, and that was the largest part of making a record of the write log; here eight at a time (D649).
struct Compact;

impl serde_json::ser::Formatter for Compact {
    fn write_byte_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W, bytes: &[u8]) -> std::io::Result<()> {
        use serde_json::ser::CharEscape::*;
        w.write_all(b"\"")?;
        let (mut from, mut at) = (0, 0);
        while let Some(i) = first_escaped(&bytes[at..]) {
            at += i;
            if from < at {
                w.write_all(&bytes[from..at])?;
            }
            let escape = match bytes[at] {
                b'"' => Quote,
                b'\\' => ReverseSolidus,
                8 => Backspace,
                9 => Tab,
                10 => LineFeed,
                12 => FormFeed,
                13 => CarriageReturn,
                b => AsciiControl(b),
            };
            self.write_char_escape(w, escape)?;
            at += 1;
            from = at;
        }
        if from < bytes.len() {
            w.write_all(&bytes[from..])?;
        }
        w.write_all(b"\"")
    }
}

/// The first byte that JSON writes in another way in a text: under 0x20, a quote, a backslash.
fn first_escaped(bytes: &[u8]) -> Option<usize> {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    const TOPS: u64 = ONES << 7;
    let (blocks, rest) = bytes.as_chunks::<8>();
    for (i, b) in blocks.iter().enumerate() {
        let x = u64::from_le_bytes(*b);
        // The top bit of each byte that is less than `n`. A borrow can set it too high only above a byte where it is
        // right, and the lowest one is all that is asked.
        let less = |x: u64, n: u64| x.wrapping_sub(ONES * n) & !x & TOPS;
        let found = less(x, 0x20) | less(x ^ (ONES * b'"' as u64), 1) | less(x ^ (ONES * b'\\' as u64), 1);
        if found != 0 {
            return Some(i * 8 + found.trailing_zeros() as usize / 8);
        }
    }
    let at = rest.iter().position(|&b| b < 0x20 || b == b'"' || b == b'\\')?;
    Some(blocks.len() * 8 + at)
}

/// Writes a span as `serde_json::to_writer` does, byte for byte (the tests say so), in a fraction of the time when its
/// texts are long.
pub(crate) fn write_span(w: impl std::io::Write, span: &crate::Span) -> serde_json::Result<()> {
    write_span_with(w, span, [&span.input, &span.output])
}

/// `write_span` with other texts in the place of its input and its output.
pub(crate) fn write_span_with(w: impl std::io::Write, span: &crate::Span, [input, output]: [&str; 2]) -> serde_json::Result<()> {
    /// `Span` with the same names in the same order. A field that is new there does not compile here until it is added.
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Line<'a> {
        trace_id: &'a str,
        span_id: &'a str,
        parent_span_id: &'a Option<String>,
        name: &'a str,
        kind: &'a str,
        model: &'a Option<String>,
        user_id: &'a Option<String>,
        session_id: &'a Option<String>,
        service: &'a Option<String>,
        environment: &'a Option<String>,
        tags: &'a [String],
        started_at: i64,
        ended_at: Option<i64>,
        input_tokens: u64,
        output_tokens: u64,
        cost: Option<f64>,
        status: crate::Status,
        error: Option<Text<'a>>,
        input: Text<'a>,
        output: Text<'a>,
        attributes: &'a Option<Value>,
        events: &'a Option<Value>,
        #[serde(skip_serializing_if = "crate::span::is_zero")]
        cache_read_tokens: u64,
        #[serde(skip_serializing_if = "crate::span::is_zero")]
        cache_write_tokens: u64,
        #[serde(skip_serializing_if = "crate::span::is_zero")]
        reasoning_tokens: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        time_to_first_token_ms: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        input_cost: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        output_cost: Option<f64>,
        #[serde(skip_serializing_if = "crate::span::is_false")]
        cost_computed: bool,
    }
    #[rustfmt::skip]
    let crate::Span {
        trace_id, span_id, parent_span_id, name, kind, model, user_id, session_id, service, environment, tags, started_at,
        ended_at, input_tokens, output_tokens, cost, status, error, input: _, output: _, attributes, events, cache_read_tokens,
        cache_write_tokens, reasoning_tokens, time_to_first_token_ms, input_cost, output_cost, cost_computed,
    } = span;
    #[rustfmt::skip]
    let line = Line {
        trace_id, span_id, parent_span_id, name, kind, model, user_id, session_id, service, environment, tags,
        started_at: *started_at, ended_at: *ended_at, input_tokens: *input_tokens, output_tokens: *output_tokens, cost: *cost,
        status: *status, error: error.as_deref().map(Text), input: Text(input), output: Text(output), attributes, events,
        cache_read_tokens: *cache_read_tokens, cache_write_tokens: *cache_write_tokens, reasoning_tokens: *reasoning_tokens,
        time_to_first_token_ms: *time_to_first_token_ms, input_cost: *input_cost, output_cost: *output_cost,
        cost_computed: *cost_computed,
    };
    serde::Serialize::serialize(&line, &mut serde_json::Serializer::with_formatter(w, Compact))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `write_span` gives the bytes of `serde_json` for every field, set and not set, and for texts with every byte
    /// that JSON escapes at every place of a block of eight, next to characters of two to four bytes.
    #[test]
    fn a_span_is_written_as_serde_json_writes_it() {
        let same = |s: &crate::Span| {
            let mut out = Vec::new();
            write_span(&mut out, s).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), serde_json::to_string(s).unwrap());
        };
        let mut s = crate::Span::new("t \"1\"", "s\\1", "k\n", -7);
        same(&s);
        let full = r#"{"traceId":"t","spanId":"s","parentSpanId":"p\u0007","name":"n","kind":"k","model":"m","userId":"u","sessionId":"x","service":"y","environment":"z","tags":["a","\""],"startedAt":1,"endedAt":2,"inputTokens":3,"outputTokens":4,"cost":0.5,"status":"error","error":"e\\","input":"i\n","output":"o\t","attributes":{"a":["\u0001"]},"events":[{"b":1.5}],"cacheReadTokens":5,"cacheWriteTokens":6,"reasoningTokens":7,"timeToFirstTokenMs":8,"inputCost":0.25,"outputCost":0.125,"costComputed":true}"#;
        let all: crate::Span = serde_json::from_str(full).unwrap();
        assert_eq!(serde_json::to_string(&all).unwrap(), full, "every field is set");
        same(&all);
        let signs: Vec<char> = (0..0x24).map(|b| b as u8 as char).chain(['[', '\\', ']', '\u{7f}', '\u{80}', '\u{a0}', 'é', '日', '😀', '\u{2028}', 'ÿ']).collect();
        for c in &signs {
            for before in (0..17).chain([55, 56, 57, 63, 64, 65, 71, 127, 128, 129, 1100]) {
                for after in [0, 1, 7, 8, 9, 31, 32, 33, 70] {
                    s.input = format!("{}{c}{}", "a".repeat(before), "é".repeat(after));
                    same(&s);
                }
            }
        }
        let mut x = 5u64;
        for n in 0..2000 {
            let mut text = || -> String {
                (0..if n % 10 == 0 { 3000 + x % 3000 } else { x % 60 }).map(|_| {
                    x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
                    let i = (x >> 33) as usize;
                    if i % 4 == 0 { signs[i / 4 % signs.len()] } else { 'w' }
                }).collect()
            };
            (s.input, s.output, s.error) = (text(), text(), Some(text()));
            same(&s);
            x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            x ^= x >> 33;
        }
    }

    /// A list or an object is one level; a number, a text, `true`, `null` is none.
    #[test]
    fn the_depth_of_a_value() {
        let deep = |n: usize| (0..n).fold(Value::from(0), |v, _| Value::Array(vec![v]));
        for (text, levels) in [("0", 0), (r#""x""#, 0), ("null", 0), ("[]", 1), ("{}", 1), ("[1,2]", 1), (r#"{"a":1}"#, 1), (r#"{"a":[1,{"b":[]}],"c":{}}"#, 4), (r#"[[1],[[2]],3]"#, 3)] {
            let v = from_str(text).unwrap();
            for max in 0..6 {
                assert_eq!(deeper_than(&v, max), levels > max, "{text}, max {max}");
            }
        }
        assert!(!deeper_than(&deep(64), MAX_JSON_DEPTH) && deeper_than(&deep(65), MAX_JSON_DEPTH));
        // A value far deeper than the stack would take: an answer, no crash. (Built and taken apart level by
        // level: the value's own drop calls itself for each level.)
        let mut very = deep(200_000);
        assert!(deeper_than(&very, MAX_JSON_DEPTH));
        while let Value::Array(mut list) = very {
            very = list.pop().unwrap();
        }
    }

    #[test]
    fn this_build_reads_back_what_it_writes() {
        check_build().unwrap();
        // The probe has what it says: it would not see a build that reads the key or a float in another way else.
        let s: crate::Span = serde_json::from_str(PROBE).unwrap();
        let (a, e) = (s.attributes.unwrap(), s.events.unwrap());
        assert_eq!((a["n"]["$serde_json::private::RawValue"].as_str(), a["n"]["f"].as_f64(), a["n"]["big"].as_u64(), s.cost), (Some("1"), Some(1.0000000000000002), Some(u64::MAX), Some(0.1 + 0.2)));
        assert_eq!((e[0]["$serde_json::private::RawValue"].as_u64(), e[0]["z"].as_f64()), (Some(5), Some(5e-324)));
    }

    /// Texts of every kind of value, and the keys that a feature of `serde_json` reads in its own way: the value
    /// that `Plain` reads, written again, is the text; and for a text with none of these keys it is the value that
    /// `serde_json` reads.
    #[test]
    fn a_key_is_a_key() {
        let plain = [
            r#"{"a":[1,-2,0.1,[true,false,null,{"x":{"y":"z"}}],"t"],"big":18446744073709551615,"neg":-9223372036854775808,"f":0.30000000000000004,"tiny":5e-324,"third":1.0000000000000002,"e":"q \" b \\ \n \u2028 \u0000 é 🙂","o":{},"l":[]}"#,
            "null", "true", "3", "-0.0", "1e300", r#""text""#, "[]", "{}", "[[[[1]]]]",
        ];
        for text in plain {
            let v = from_str(text).unwrap();
            assert_eq!(v, serde_json::from_str::<Value>(text).unwrap(), "{text}");
            assert_eq!(from_str(&serde_json::to_string(&v).unwrap()).unwrap(), v, "{text}");
        }
        let reserved = [
            r#"{"$serde_json::private::RawValue":"1"}"#,
            r#"{"nested":{"$serde_json::private::RawValue":"{\"a\":[1,2]}","n":1.5}}"#,
            r#"[{"$serde_json::private::RawValue":5,"z":true},{"$serde_json::private::RawValue":"not JSON {"}]"#,
            r#"{"$serde_json::private::Number":"12.50","k":{"$serde_json::private::Number":"7"}}"#,
        ];
        for text in reserved {
            let v = from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(serde_json::to_string(&v).unwrap(), text, "the value read is not the value of the text");
        }
        assert_eq!(from_str(reserved[0]).unwrap()["$serde_json::private::RawValue"], Value::String("1".into()));
        // One value, whole.
        for bad in ["", "1 2", "{", r#"{"a":1}x"#, "[1,]"] {
            assert!(from_str(bad).is_err(), "{bad:?}");
        }
        // The field form: `null` and no field are None.
        #[derive(serde::Deserialize)]
        struct F {
            #[serde(default, deserialize_with = "optional")]
            v: Option<Value>,
        }
        let field = |text: &str| serde_json::from_str::<F>(text).unwrap().v;
        assert_eq!((field("{}"), field(r#"{"v":null}"#)), (None, None));
        assert_eq!(field(r#"{"v":{"$serde_json::private::RawValue":"1"}}"#), Some(from_str(reserved[0]).unwrap()));
        assert_eq!(field(r#"{"v":0}"#), Some(Value::from(0)));
        // The values of a filter on attributes, in both forms of its JSON (a delete by filter is a record of the
        // write log, and is read again at a replay).
        let want = from_str(reserved[0]).unwrap();
        for text in [r#"{"attributes":{"a.b":{"$serde_json::private::RawValue":"1"},"c":2}}"#, r#"{"attributes":[["a.b",{"$serde_json::private::RawValue":"1"}],["c",2]]}"#] {
            let f: crate::Filter = serde_json::from_str(text).unwrap();
            assert_eq!(f.attributes, [("a.b".to_string(), want.clone()), ("c".to_string(), Value::from(2))], "{text}");
        }
        for bad in [r#"{"attributes":"a"}"#, r#"{"attributes":[["a"]]}"#, r#"{"attributes":[[1,2]]}"#, r#"{"attributes":[["a",1,2]]}"#] {
            let e = serde_json::from_str::<crate::Filter>(bad).unwrap_err().to_string();
            assert!(e.contains("attributes must be an object or an array of [path, value] pairs"), "{bad}: {e}");
        }
    }

    /// The spans of a `write` call of a package (Node, Python): the JSON text of a list, straight into spans. The
    /// values are the values of the text, also in a build where `serde_json::Value` reads a reserved key in its own
    /// way (this test is such a build). The Node package read the list into `Value`s first: an attribute
    /// `{"nested": {"$serde_json::private::RawValue": "1"}}` was `{"nested": 1}` before the store saw the span.
    #[test]
    fn the_items_of_a_package_call_are_read_straight_into_spans() {
        use crate::internals::items;
        let text = r#"[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"attributes":{"nested":{"$serde_json::private::RawValue":"1"}},"events":[{"$serde_json::private::RawValue":5,"z":1}]},{"traceId":"t","spanId":"s2","kind":"k","startedAt":2}]"#;
        let got = items::<crate::Span>(text, "span").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(serde_json::to_string(&got[0].attributes).unwrap(), r#"{"nested":{"$serde_json::private::RawValue":"1"}}"#, "the attributes changed before the store saw the span");
        assert_eq!(serde_json::to_string(&got[0].events).unwrap(), r#"[{"$serde_json::private::RawValue":5,"z":1}]"#);
        assert_eq!(items::<crate::Score>(r#"[{"traceId":"t","name":"q","value":0.5,"at":1}]"#, "score").unwrap().len(), 1);
        assert_eq!(items::<crate::Span>("[]", "span").unwrap().len(), 0);
        // The errors name the item, or say that the argument is no list. A score whose value is an object is refused.
        let e = |text: &str| items::<crate::Span>(text, "span").unwrap_err();
        assert!(e(r#"[{"traceId":"t","spanId":"s","kind":"k","startedAt":1},{"traceId":"t","spanId":"x","kind":"k","startedAt":1,"bogus":1}]"#).starts_with("span 1: unknown field `bogus`"));
        assert!(e(r#"[{"traceId":"t","spanId":"x","kind":"k"}]"#).starts_with("span 0: missing field `startedAt`"));
        assert!(e(r#"[{"traceId":"t","spanId":"x","kind":"k","startedAt":1.5}]"#).starts_with("span 0: invalid type"));
        assert!(e(r#""spans""#).starts_with("expected an array of span objects"));
        assert!(e("null").starts_with("expected an array of span objects"));
        assert!(e("[1").starts_with("expected an array of span objects"), "{}", e("[1"));
        // A key two times in one span: refused (a typed read takes a field once).
        assert!(e(r#"[{"traceId":"t","spanId":"x","kind":"k","startedAt":1,"kind":"k2"}]"#).contains("duplicate field `kind`"));
        let score = items::<crate::Score>(r#"[{"traceId":"t","name":"q","value":{"$serde_json::private::RawValue":"0.5"},"at":1}]"#, "score").unwrap_err();
        assert!(score.starts_with("score 0: invalid type: map"), "{score}");
    }

    /// A text cut inside an emoji (user review F1): `JSON.stringify` and Python's `json.dumps` write the half of a
    /// UTF-16 surrogate pair that is left as an escape (`"\ud83d"`). Such a text is JSON (RFC 8259 section 7 allows
    /// any `\uXXXX`), but it has no Rust `String`: the reader of `serde_json` refused the WHOLE text, so one cut
    /// prompt lost a batch of spans. Each lone half is read as U+FFFD, the character that a protobuf encoder of
    /// the same text sends (the JS SDK's `TextEncoder` does that). A pair stays one character.
    #[test]
    fn a_lone_surrogate_is_read_as_the_replacement_character() {
        let one = |text: &str| read::<String>(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(one(r#""cut \ud83d""#), "cut \u{FFFD}");
        assert_eq!(one(r#""\ude00 low first""#), "\u{FFFD} low first");
        assert_eq!(one(r#""\ud83d\ud83d\ude00""#), "\u{FFFD}\u{1F600}", "a high half, then a whole pair");
        assert_eq!(one(r#""\ud83dA\uD83D\u0041""#), "\u{FFFD}A\u{FFFD}A", "a high half before a character that is no low half");
        assert_eq!(one(r#""\ud83d\ude00 \uD83D\uDE00""#), "\u{1F600} \u{1F600}", "pairs are kept");
        assert_eq!(one(r#""\\ud83d""#), "\\ud83d", "an escaped backslash: the text after it is no escape");
        assert_eq!(one(r#""\"\ud800""#), "\"\u{FFFD}");
        // In a key, in a list, in a span of a package call, in the plain reader.
        let m = read::<std::collections::BTreeMap<String, Vec<String>>>(br#"{"k\udbff": ["\udfff", "ok"]}"#).unwrap();
        assert_eq!(m["k\u{FFFD}"], ["\u{FFFD}", "ok"]);
        let spans = crate::internals::items::<crate::Span>(r#"[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"input":"bad \ud800 text"}]"#, "span").unwrap();
        assert_eq!(spans[0].input, "bad \u{FFFD} text");
        assert_eq!(from_str(r#"{"content": "cut \ud83d"}"#).unwrap()["content"], "cut \u{FFFD}");
        // The rest of the JSON rules stay: a bad escape is still an error, with its place.
        assert!(read::<String>(br#""\uZZZZ""#).unwrap_err().to_string().contains("column"));
        assert!(read::<String>(br#""\ud83d"#).is_err(), "a text with no end");
    }

    /// The tests of this crate run in a build where `serde_json` reads the key in its own way (the feature
    /// `raw_value`, by `[dev-dependencies]`): so they see what `magpie-server` sees. If this fails, the feature is
    /// gone from the test build, and the tests of this file and `json_values_survive_recovery` prove less.
    #[test]
    fn the_tests_run_with_the_feature_that_changes_the_reader() {
        let v: Value = serde_json::from_str(r#"{"$serde_json::private::RawValue":"1"}"#).unwrap();
        assert_eq!(v, Value::from(1), "`serde_json::Value` reads the key as a plain key in this build: is `raw_value` still a dev-dependency feature?");
    }
}
