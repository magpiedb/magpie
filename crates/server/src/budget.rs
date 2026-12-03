//! What decoding one OTLP request costs, from its bytes, before it is decoded (D269). A message with no field is
//! 2 bytes of protobuf (3 of JSON) and a struct of tens to hundreds of bytes once decoded: one body of 16 MiB of
//! empty spans took the server to 2.27 GB (F78). So the request is counted first, with no allocation: the decode is
//! refused when it would cost more than the ingest budget (`--ingest-memory-mb`), and a request that fits takes its
//! cost from that budget until its work ends (`Admission::memory`).
//!
//! Protobuf: the schema of `ExportTraceServiceRequest` is walked field by field. Each message that goes into a list
//! (`Vec`) counts twice its Rust size (a `Vec` that grows by doubling holds up to twice what it uses); a message in a
//! field of one is inside its parent's size. A string or bytes field is never read as a message; an unknown field is
//! skipped by its wire type. The bytes of the body count once more, for the texts copied out of it. JSON (`json`):
//! every value and key, times the `AnyValue` objects around it, and every object as the largest OTLP struct; an
//! upper bound of the decode (D272, `tests/budget_alloc.rs`). An estimate of the decoder's memory, not a measure.

use std::mem::size_of;

use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{AnyValue, EntityRef, KeyValue};
use opentelemetry_proto::tonic::trace::v1::span::{Event, Link};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};

/// The spans of a request (protobuf only: 0 for JSON), the bytes its decode takes (an estimate), and its longest
/// list (`items`, D271): the most items of one list in one message (attributes, events, links, values, resources,
/// scopes, entity ids; a JSON array; the words of a `words` text). The spans of a scope are not a list here: they
/// have their own cap (`--max-spans-per-request`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    pub spans: u64,
    pub bytes: u64,
    pub items: u64,
}

/// A message of the trace request, by the place it has in the schema.
#[derive(Clone, Copy, PartialEq)]
enum Msg {
    Request,
    ResourceSpans,
    Resource,
    ScopeSpans,
    Scope,
    Span,
    Event,
    Link,
    Status,
    KeyValue,
    AnyValue,
    ArrayValue,
    KeyValueList,
    EntityRef,
    /// A string of a list (`EntityRef` ids): its `String` is in the list; its text is not read.
    Text,
}

impl Msg {
    /// The message in `field` of this one, and its size when the field is a list.
    fn child(self, field: u32) -> Option<(Msg, Option<usize>)> {
        Some(match (self, field) {
            (Msg::Request, 1) => (Msg::ResourceSpans, Some(size_of::<ResourceSpans>())),
            (Msg::ResourceSpans, 1) => (Msg::Resource, None),
            (Msg::ResourceSpans, 2) => (Msg::ScopeSpans, Some(size_of::<ScopeSpans>())),
            (Msg::Resource, 1) | (Msg::Scope, 3) | (Msg::Span, 9) | (Msg::Event, 3) | (Msg::Link, 4) | (Msg::KeyValueList, 1) => (Msg::KeyValue, Some(size_of::<KeyValue>())),
            (Msg::Resource, 3) => (Msg::EntityRef, Some(size_of::<EntityRef>())),
            (Msg::EntityRef, 3 | 4) => (Msg::Text, Some(size_of::<String>())),
            (Msg::ScopeSpans, 1) => (Msg::Scope, None),
            (Msg::ScopeSpans, 2) => (Msg::Span, Some(size_of::<Span>())),
            (Msg::Span, 11) => (Msg::Event, Some(size_of::<Event>())),
            (Msg::Span, 13) => (Msg::Link, Some(size_of::<Link>())),
            (Msg::Span, 15) => (Msg::Status, None),
            (Msg::KeyValue, 2) => (Msg::AnyValue, None),
            (Msg::AnyValue, 5) => (Msg::ArrayValue, None),
            (Msg::AnyValue, 6) => (Msg::KeyValueList, None),
            (Msg::ArrayValue, 1) => (Msg::AnyValue, Some(size_of::<AnyValue>())),
            _ => return None,
        })
    }
}

/// The cost of an OTLP/protobuf request. Err: not a request that the decoder would take (it refuses it too).
pub fn protobuf(buf: &[u8]) -> Result<Cost, &'static str> {
    let mut cost = Cost { spans: 0, bytes: (size_of::<ExportTraceServiceRequest>() as u64).saturating_add(buf.len() as u64), items: 0 };
    walk(buf, Msg::Request, 0, &mut cost)?;
    Ok(cost)
}

/// prost refuses a message nested deeper than 100 levels (its recursion limit) before it makes it: what is deeper is
/// not counted, and prost gives its own error, as before this count.
const MAX_DEPTH: u32 = 101;

fn walk(mut buf: &[u8], msg: Msg, depth: u32, cost: &mut Cost) -> Result<(), &'static str> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    // The items of each list of this message (every list is in a field below 16), but the spans of a scope.
    let mut items = [0u64; 16];
    // The fields of this message that hold one message, seen so far (D273): prost merges a second copy into the
    // first, so the lists of the copies would join past the count of each.
    let mut single = 0u32;
    while !buf.is_empty() {
        let key = varint(&mut buf)?;
        let (field, wire) = ((key >> 3) as u32, key & 7);
        match wire {
            0 => drop(varint(&mut buf)?),
            1 => buf = buf.get(8..).ok_or("cut short")?,
            5 => buf = buf.get(4..).ok_or("cut short")?,
            2 => {
                let len = usize::try_from(varint(&mut buf)?).map_err(|_| "cut short")?;
                let inner = buf.get(..len).ok_or("cut short")?;
                buf = &buf[len..];
                if let Some((child, each)) = msg.child(field) {
                    if let Some(size) = each {
                        cost.bytes = cost.bytes.saturating_add(2 * size as u64);
                        if let Some(n) = items.get_mut(field as usize).filter(|_| !(msg == Msg::ScopeSpans && field == 2)) {
                            *n += 1;
                            cost.items = cost.items.max(*n);
                        }
                    }
                    if each.is_none() {
                        if single & (1 << field) != 0 {
                            return Err("a field that holds one message comes twice (no OTLP encoder sends that)");
                        }
                        single |= 1 << field;
                    }
                    if child == Msg::Span {
                        cost.spans += 1;
                    }
                    if child != Msg::Text {
                        walk(inner, child, depth + 1, cost)?;
                    }
                }
            }
            _ => return Err("a wire type that OTLP does not use"),
        }
    }
    Ok(())
}

fn varint(buf: &mut &[u8]) -> Result<u64, &'static str> {
    let mut n = 0u64;
    for i in 0..10 {
        let (&b, rest) = buf.split_first().ok_or("cut short")?;
        *buf = rest;
        n |= u64::from(b & 0x7f) << (7 * i);
        if b < 0x80 {
            return Ok(n);
        }
    }
    Err("a number of more than 10 bytes")
}

/// What one JSON object costs at most once decoded: twice the largest OTLP struct.
pub fn json_object() -> u64 {
    2 * [size_of::<ResourceSpans>(), size_of::<ScopeSpans>(), size_of::<Span>(), size_of::<Event>(), size_of::<Link>(), size_of::<KeyValue>(), size_of::<EntityRef>()]
        .into_iter()
        .max()
        .unwrap_or(0) as u64
}

/// What a key of a JSON text is to `json`. serde reads a key with an escape in it (`"valu\u0065"`) as its plain text,
/// which this scan does not make: such a key counts as every key that adds a cost (`value`, `values`, `words`), and
/// as none that takes one off (the spans).
#[derive(Clone, Copy, PartialEq)]
enum Key {
    Other,
    ResourceSpans,
    ScopeSpans,
    Spans,
    Value,
    Values,
    Words,
    Escaped,
}

impl Key {
    fn of(raw: &[u8]) -> Key {
        match raw {
            b"resourceSpans" => Key::ResourceSpans,
            b"scopeSpans" => Key::ScopeSpans,
            b"spans" => Key::Spans,
            b"value" => Key::Value,
            b"values" => Key::Values,
            b"words" => Key::Words,
            r if r.contains(&b'\\') => Key::Escaped,
            _ => Key::Other,
        }
    }
}

/// One open object or array of a JSON text.
#[derive(Clone, Copy)]
struct Level {
    array: bool,
    /// The key it is the value of.
    key: Key,
    /// An array: its items so far, whether the current one has begun, whether it is the spans of a scope.
    items: u64,
    open: bool,
    spans: bool,
    /// The OTLP `AnyValue` objects it is in, itself too.
    any: u64,
}

/// What one value or key of a JSON text costs in a decoder's tree: serde's `Content` and `serde_json::Value` are 32
/// bytes, and a `Vec` that grows by doubling holds up to twice what it uses.
const NODE: u64 = 64;

/// The cost of a JSON body (D272): every value and every key `NODE` bytes, every text its bytes; each of them again
/// for every OTLP `AnyValue` it is in (`otlp`: serde reads `AnyValue` through a `flatten` field, which copies the
/// whole object, and an `AnyValue` in an `arrayValue` copies it once more); `per_object` for each object (the
/// struct it becomes); the bytes of the body twice. An `AnyValue` is the object of a `"value"` key, or an item of a
/// `"values"` array (also a `kvlistValue`'s, which only counts more). The count is an upper bound of the decode
/// (`tests/budget_alloc.rs` measures it).
///
/// And its longest list (D271): the items of an array, or (not `otlp`) the parts of a `"words"` text. In an OTLP
/// body the one array not counted is `resourceSpans[].scopeSpans[].spans` (the spans have their own cap); any other
/// `"spans"` key counts (D273). Levels deeper than 128 are not looked at: the reader of JSON refuses them.
pub fn json(buf: &[u8], per_object: u64, otlp: bool) -> Cost {
    const DEPTH: usize = 128;
    let top = Level { array: false, key: Key::Other, items: 0, open: false, spans: false, any: 0 };
    let mut levels = [top; DEPTH];
    let (mut depth, mut objects, mut items, mut bytes) = (0usize, 0u64, 0u64, 0u64);
    let (mut last, mut value_of) = (Key::Other, Key::Other); // the last text read; the key of the value that comes now
    let mut i = 0;
    while i < buf.len() {
        let b = buf[i];
        let parent = depth.checked_sub(1).filter(|d| *d < DEPTH);
        if !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b']' | b'}') {
            // A value or a key starts here. In an array it is one more item.
            if let Some(d) = parent {
                let l = &mut levels[d];
                if l.array && !l.open {
                    (l.items, l.open) = (l.items + 1, true);
                    if !l.spans {
                        items = items.max(l.items);
                    }
                }
            }
            let (outer, in_values) = parent.map_or((0, false), |d| (levels[d].any, levels[d].array && matches!(levels[d].key, Key::Values | Key::Escaped)));
            let any = outer + u64::from(otlp && b == b'{' && (matches!(value_of, Key::Value | Key::Escaped) || in_values));
            let times = 1 + any;
            bytes = bytes.saturating_add(NODE * times);
            match b {
                b'"' => {
                    let start = i + 1;
                    i += 1;
                    while i < buf.len() && buf[i] != b'"' {
                        i += if buf[i] == b'\\' { 2 } else { 1 };
                    }
                    let text = &buf[start..i.min(buf.len())];
                    bytes = bytes.saturating_add((text.len() as u64).saturating_mul(times));
                    if !otlp && matches!(value_of, Key::Words | Key::Escaped) {
                        items = items.max(words(text));
                    }
                    (last, value_of) = (Key::of(text), Key::Other);
                }
                b'{' | b'[' => {
                    objects += u64::from(b == b'{');
                    let is_spans = otlp && b == b'[' && value_of == Key::Spans && depth == 5 && {
                        let (r, s) = (levels[1], levels[3]);
                        !levels[0].array && r.array && r.key == Key::ResourceSpans && !levels[2].array && s.array && s.key == Key::ScopeSpans && !levels[4].array
                    };
                    if depth < DEPTH {
                        levels[depth] = Level { array: b == b'[', key: value_of, items: 0, open: false, spans: is_spans, any };
                    }
                    depth += 1;
                    value_of = Key::Other;
                }
                _ => {
                    // A number, `true`, `false` or `null`: one value, to its end.
                    while i + 1 < buf.len() && !matches!(buf[i + 1], b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b']' | b'}' | b'"' | b'{' | b'[') {
                        i += 1;
                    }
                    value_of = Key::Other;
                }
            }
        } else {
            match b {
                b':' => (value_of, last) = (last, Key::Other),
                b'}' | b']' => (depth, value_of) = (depth.saturating_sub(1), Key::Other),
                b',' => {
                    if let Some(d) = parent {
                        levels[d].open = false;
                    }
                    value_of = Key::Other;
                }
                _ => {}
            }
        }
        i += 1;
    }
    let bytes = bytes.saturating_add(objects.saturating_mul(per_object)).saturating_add(2 * buf.len() as u64);
    Cost { spans: 0, bytes, items }
}

/// The parts of a `words` text as JSON writes it: a part ends at a space or at an escape (`\n`, `\u3000`). Never
/// fewer than the engine's `split_whitespace` of the text read; more when an escape is not a space.
fn words(raw: &[u8]) -> u64 {
    let (mut n, mut in_part) = (0u64, false);
    let text = String::from_utf8_lossy(raw);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
            in_part = false;
        } else if c.is_whitespace() {
            in_part = false;
        } else if !in_part {
            (n, in_part) = (n + 1, true);
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use opentelemetry_proto::tonic::common::v1::{any_value, ArrayValue, KeyValueList};
    use opentelemetry_proto::tonic::trace::v1::Status;
    use prost::Message;

    use super::*;

    /// The walk finds every message that the decoder makes, in every list: the count equals one made from the decoded
    /// request with the same rule.
    #[test]
    fn the_walk_counts_what_the_decoder_makes() {
        let kv = |v: Option<any_value::Value>| KeyValue { key: "k".into(), value: Some(AnyValue { value: v }), ..Default::default() };
        let nested = kv(Some(any_value::Value::ArrayValue(ArrayValue { values: vec![AnyValue { value: Some(any_value::Value::KvlistValue(KeyValueList { values: vec![kv(None), kv(None)] })) }; 3] })));
        let span = Span {
            attributes: vec![nested.clone(), kv(Some(any_value::Value::StringValue("x".into())))],
            events: vec![Event { attributes: vec![kv(None)], ..Default::default() }; 2],
            links: vec![Link { attributes: vec![kv(None); 3], ..Default::default() }],
            status: Some(Status::default()),
            ..Default::default()
        };
        let mut req = ExportTraceServiceRequest { resource_spans: vec![ResourceSpans::default(); 2] };
        req.resource_spans[0].resource = Some(opentelemetry_proto::tonic::resource::v1::Resource {
            attributes: vec![nested],
            entity_refs: vec![EntityRef { id_keys: vec!["a".into(), "b".into()], ..Default::default() }],
            ..Default::default()
        });
        req.resource_spans[0].scope_spans = vec![ScopeSpans { spans: vec![span; 4], ..Default::default() }];
        let bytes = req.encode_to_vec();
        let cost = protobuf(&bytes).unwrap();

        // The same rule on the decoded request.
        let kvs = |v: &[KeyValue]| -> u64 { v.iter().map(|k| 2 * size_of::<KeyValue>() as u64 + k.value.as_ref().map_or(0, any)).sum() };
        fn any(a: &AnyValue) -> u64 {
            match &a.value {
                Some(any_value::Value::ArrayValue(arr)) => arr.values.iter().map(|v| 2 * size_of::<AnyValue>() as u64 + any(v)).sum(),
                Some(any_value::Value::KvlistValue(l)) => l.values.iter().map(|k| 2 * size_of::<KeyValue>() as u64 + k.value.as_ref().map_or(0, any)).sum(),
                _ => 0,
            }
        }
        let mut want = (size_of::<ExportTraceServiceRequest>() + bytes.len()) as u64;
        for rs in &req.resource_spans {
            want += 2 * size_of::<ResourceSpans>() as u64;
            if let Some(r) = &rs.resource {
                want += kvs(&r.attributes) + r.entity_refs.iter().map(|e| 2 * (size_of::<EntityRef>() + (e.id_keys.len() + e.description_keys.len()) * size_of::<String>()) as u64).sum::<u64>();
            }
            for ss in &rs.scope_spans {
                want += 2 * size_of::<ScopeSpans>() as u64;
                for s in &ss.spans {
                    want += 2 * size_of::<Span>() as u64 + kvs(&s.attributes);
                    want += s.events.iter().map(|e| 2 * size_of::<Event>() as u64 + kvs(&e.attributes)).sum::<u64>();
                    want += s.links.iter().map(|l| 2 * size_of::<Link>() as u64 + kvs(&l.attributes)).sum::<u64>();
                }
            }
        }
        // The longest list: the 3 values of the array in the attribute (the 4 spans of the scope are not a list here).
        assert_eq!(cost, Cost { spans: 4, bytes: want, items: 3 });
        assert!(protobuf(&bytes[..bytes.len() - 1]).is_err(), "a cut body");
        // A field of one message twice (D273): prost would join the lists of the copies. Two different fields of a
        // oneof are not that (prost keeps the last).
        let field = |tag: u8, inner: &[u8]| [&[tag << 3 | 2, inner.len() as u8][..], inner].concat();
        let req = |any: Vec<u8>| field(1, &field(2, &field(2, &field(9, &[field(1, b"k"), field(2, &any)].concat()))));
        let array = field(5, &field(1, &[]));
        assert!(protobuf(&req(array.clone())).is_ok());
        assert_eq!(protobuf(&req([array.clone(), array.clone()].concat())).err(), Some("a field that holds one message comes twice (no OTLP encoder sends that)"));
        assert!(protobuf(&req([array, field(6, &[])].concat())).is_ok(), "array_value, then kvlist_value");
        // The empty spans of F78: 2 bytes each, counted before any decode.
        let empty = ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans: vec![Span::default(); 1000], ..Default::default() }], ..Default::default() }] };
        let cost = protobuf(&empty.encode_to_vec()).unwrap();
        assert_eq!(cost.spans, 1000);
        assert!(cost.bytes >= 1000 * 2 * size_of::<Span>() as u64);
    }

    #[test]
    fn json_counts_objects_outside_strings() {
        // Every value and key is a node; a text its bytes; an object `per_object`; the body twice.
        let b = br#"{"a": "{{\"}", "b": [{}, {}]}"#;
        // nodes: the object, "a", its text, "b", the array, 2 objects = 7; texts: a, {{\"}, b = 1 + 5 + 1
        assert_eq!(json(b, 100, false), Cost { spans: 0, bytes: 7 * NODE + 7 + 300 + 2 * b.len() as u64, items: 2 });
        // A number is one node, however long.
        assert_eq!(json(b"12345", 0, false).bytes, NODE + 10);
        // In OTLP, each AnyValue around a node counts it again: "value" objects and items of "values".
        let flat = json(br#"{"value": {"x": 0}}"#, 0, true).bytes;
        let nested = json(br#"{"value": {"arrayValue": {"values": [{"x": 0}]}}}"#, 0, true).bytes;
        assert!(nested > flat && flat > json(br#"{"other": {"x": 0}}"#, 0, true).bytes);
        // An escaped key counts as "value" (its text is 5 bytes longer; the body is 5 bytes longer twice).
        assert_eq!(json(br#"{"valu\u0065": {"x": 0}}"#, 0, true).bytes - 15, json(br#"{"value": {"x": 0}}"#, 0, true).bytes);
        // Items of each array; nested ones apart; the words of a `words` text (not OTLP), escapes as gaps.
        let items = |s: &str| json(s.as_bytes(), 0, false).items;
        assert_eq!(items(r#"[1, "a,b", [2, 3, 4], {"x": [5]}, null]"#), 5);
        assert_eq!(items(r#"{"a": [[1, 2, 3, 4], []]}"#), 4);
        assert_eq!(items(r#"{"key": "spans", "value": [1, 2, 3]}"#), 3);
        assert_eq!(items(r#"{"text": {"words": "a b  c\nd\u3000e"}}"#), 5);
        assert_eq!(items(r#"{"text": {"wor\u0064s": "a b c"}}"#), 3, "an escaped key counts as words");
        assert_eq!(items(r#"{"text": {"phrase": "a b c d e f"}}"#), 0);
        // The spans: only resourceSpans[].scopeSpans[].spans of an OTLP body is not counted (D273).
        let otlp = |s: &str| json(s.as_bytes(), 0, true).items;
        assert_eq!(otlp(r#"{"resourceSpans": [{"scopeSpans": [{"spans": [1, 2, 3, 4]}]}]}"#), 1);
        assert_eq!(otlp(r#"{"resourceSpans": [{"scopeSpans": [{"spans": [{"attributes": [{"key": "k", "value": {"spans": [1, 2, 3]}}]}]}]}]}"#), 3);
        assert_eq!(otlp(r#"{"spans": [1, 2, 3, 4]}"#), 4);
        assert_eq!(items(r#"{"resourceSpans": [{"scopeSpans": [{"spans": [1, 2, 3, 4]}]}]}"#), 4, "only OTLP skips them");
    }
}
