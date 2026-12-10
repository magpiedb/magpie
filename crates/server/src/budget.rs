//! What decoding one OTLP request costs, from its bytes, before it is decoded (D269). A message with no field is
//! 2 bytes of protobuf (3 of JSON) and a struct of tens to hundreds of bytes once decoded: one body of 16 MiB of
//! empty spans took the server to 2.27 GB (F78). So the request is counted first, with no allocation: the decode is
//! refused when it would cost more than the ingest budget (`--ingest-memory-mb`), and a request that fits takes its
//! cost from that budget until its work ends (`Admission::memory`).
//!
//! Protobuf: the schema of `ExportTraceServiceRequest` is walked field by field. Each message that goes into a list
//! (`Vec`) counts twice its Rust size (a `Vec` that grows by doubling holds up to twice what it uses), and the first
//! of each list twice more (a `Vec` of one item has room for 4; D276); a message in a field of one is inside its
//! parent's size. A string or bytes field is never read as a message; an unknown field is skipped by its wire type.
//! The bytes of the body count once more, for the texts copied out of it. JSON (`otlp_json`, `json`): every value and
//! key, times the `AnyValue` objects around it, and every object the struct it becomes (D275, D276). Both are meant to
//! be above the decode: `tests/budget_alloc.rs` measures the real decode of every body shape we know (the reviews'
//! bodies, ordinary batches, lists of one item), as JSON and as protobuf, and none is above its count (the protobuf
//! decode comes to 0.96 to 0.99 of its count in its worst shapes). It counts the sizes the program asks for, not the
//! allocator's rounding. An estimate of the decoder's memory, not a proof.

use std::mem::size_of;

use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{AnyValue, EntityRef, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::trace::v1::span::{Event, Link};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};

/// The spans of a request (the spans of its scopes), the bytes its decode takes (an estimate), and its longest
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
    /// The logs request (`ExportLogsServiceRequest`, ANU-97): the GenAI events of a log export are decoded too.
    LogsRequest,
    ResourceLogs,
    ScopeLogs,
    LogRecord,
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
            (Msg::LogsRequest, 1) => (Msg::ResourceLogs, Some(size_of::<ResourceLogs>())),
            (Msg::ResourceLogs, 1) => (Msg::Resource, None),
            (Msg::ResourceLogs, 2) => (Msg::ScopeLogs, Some(size_of::<ScopeLogs>())),
            (Msg::ScopeLogs, 1) => (Msg::Scope, None),
            (Msg::ScopeLogs, 2) => (Msg::LogRecord, Some(size_of::<LogRecord>())),
            (Msg::LogRecord, 5) => (Msg::AnyValue, None),
            (Msg::LogRecord, 6) => (Msg::KeyValue, Some(size_of::<KeyValue>())),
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

/// The cost of an OTLP/protobuf logs request (ANU-97): `spans` is its log records (each becomes at most one span
/// or one score), with the cap of the spans. Err: not a request that the decoder would take.
pub fn protobuf_logs(buf: &[u8]) -> Result<Cost, &'static str> {
    let mut cost = Cost { spans: 0, bytes: (size_of::<ExportLogsServiceRequest>() as u64).saturating_add(buf.len() as u64), items: 0 };
    walk(buf, Msg::LogsRequest, 0, &mut cost)?;
    Ok(with_mapping(cost))
}

/// The cost of an OTLP/JSON logs request (ANU-97): `otlp_json`, its log records as its spans, and their mapping.
pub fn otlp_json_logs(buf: &[u8]) -> Result<Cost, &'static str> {
    scan(buf, None).map(with_mapping)
}

/// What one log record can take once mapped, beyond its decode: a Magpie span of its own (ids, times, a map of
/// attributes with `magpie.mapping` and the scope, its events as JSON, input and output text). Each GenAI record of
/// its own span made a peak of about 3,300 bytes with its decode (`tests/budget_alloc.rs`, 100,000 records); the
/// attributes and texts of a record are in the decode count already.
pub const LOG_RECORD_MAPPED: u64 = 4096;

/// The count of a logs request: its decode, then the mapping of each record (`logs::map`, `logs::spans`), all held
/// under the place of the request (`signals::store_logs`). A large resource copied into each span is capped by
/// `genai::check` (`--max-mapped-bytes`), as for traces.
fn with_mapping(mut cost: Cost) -> Cost {
    cost.bytes = cost.bytes.saturating_add(cost.spans.saturating_mul(LOG_RECORD_MAPPED));
    cost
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
    // The list fields of this message seen so far: a `Vec` that holds one item has room for 4 (`RawVec` starts at 4
    // for items of 1 to 1,024 bytes), so the first item of a list counts 4 times its size, the others twice.
    let mut lists = 0u32;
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
                        let first = lists & (1 << field) == 0;
                        lists |= 1 << field;
                        cost.bytes = cost.bytes.saturating_add(if first { 4 } else { 2 } * size as u64);
                        if let Some(n) = items.get_mut(field as usize).filter(|_| !(matches!(msg, Msg::ScopeSpans | Msg::ScopeLogs) && field == 2)) {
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
                    if matches!(child, Msg::Span | Msg::LogRecord) {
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

/// What one OTLP/JSON object costs at most once decoded: twice the largest OTLP struct.
const LARGEST: u64 = 2 * size_of::<Span>() as u64;
const _: () = {
    // The structs of a logs request too (ANU-97): their keys are priced as the largest in `otlp_object`.
    let s = [
        size_of::<ResourceSpans>(),
        size_of::<ScopeSpans>(),
        size_of::<Event>(),
        size_of::<Link>(),
        size_of::<KeyValue>(),
        size_of::<AnyValue>(),
        size_of::<EntityRef>(),
        size_of::<ResourceLogs>(),
        size_of::<ScopeLogs>(),
        size_of::<LogRecord>(),
    ];
    let mut i = 0;
    while i < s.len() {
        assert!(2 * s[i] as u64 <= LARGEST);
        i += 1;
    }
};

/// What a key of a JSON text is to the count. serde reads a key with an escape in it (`"valu\u0065"`) as its plain
/// text, which this scan does not make: such a key counts as every key that adds a cost (`value`, `values`, `words`,
/// the spans), and as none that takes one off (the list cap of the spans, an object of no cost).
#[derive(Clone, Copy, PartialEq)]
enum Key {
    Other,
    ResourceSpans,
    ScopeSpans,
    Spans,
    // The same places in a logs request (ANU-97): its log records are counted as its spans.
    ResourceLogs,
    ScopeLogs,
    LogRecords,
    Events,
    Links,
    Attributes,
    EntityRefs,
    Value,
    Values,
    /// A field that holds its struct in its parent: `resource`, `scope`, `status`, `arrayValue`, `kvlistValue`.
    Inline,
    Words,
    Escaped,
}

impl Key {
    fn of(raw: &[u8]) -> Key {
        match raw {
            b"resourceSpans" => Key::ResourceSpans,
            b"scopeSpans" => Key::ScopeSpans,
            b"spans" => Key::Spans,
            b"resourceLogs" => Key::ResourceLogs,
            b"scopeLogs" => Key::ScopeLogs,
            b"logRecords" => Key::LogRecords,
            b"events" => Key::Events,
            b"links" => Key::Links,
            b"attributes" => Key::Attributes,
            b"entityRefs" => Key::EntityRefs,
            b"value" => Key::Value,
            b"values" => Key::Values,
            b"resource" | b"scope" | b"status" | b"arrayValue" | b"kvlistValue" => Key::Inline,
            b"words" => Key::Words,
            r if r.contains(&b'\\') => Key::Escaped,
            _ => Key::Other,
        }
    }
}

/// What an OTLP/JSON object becomes once decoded (D275), from the key of its list (`item`) or of its field: the
/// struct of that list, twice (a `Vec` that grows by doubling holds up to twice what it uses; `scan` counts the
/// first item of a list twice more, D276); nothing for a struct
/// that its parent holds in itself (`value`, `resource`, `scope`, `status`, `arrayValue`, `kvlistValue`); any other
/// key as the largest struct.
fn otlp_object(key: Key, item: bool) -> u64 {
    let two = |n: usize| 2 * n as u64;
    match (key, item) {
        (Key::ResourceSpans, true) => two(size_of::<ResourceSpans>()),
        (Key::ScopeSpans, true) => two(size_of::<ScopeSpans>()),
        (Key::Spans, true) => two(size_of::<Span>()),
        (Key::ResourceLogs, true) => two(size_of::<ResourceLogs>()),
        (Key::ScopeLogs, true) => two(size_of::<ScopeLogs>()),
        (Key::LogRecords, true) => two(size_of::<LogRecord>()),
        (Key::Events, true) => two(size_of::<Event>()),
        (Key::Links, true) => two(size_of::<Link>()),
        // An attribute is a KeyValue; an item of `values` an AnyValue (arrayValue) or a KeyValue (kvlistValue).
        (Key::Attributes | Key::Values, true) => two(size_of::<KeyValue>().max(size_of::<AnyValue>())),
        (Key::EntityRefs, true) => two(size_of::<EntityRef>()),
        (Key::Value | Key::Inline, false) => 0,
        _ => LARGEST,
    }
}

/// One open object or array of a JSON text.
#[derive(Clone, Copy)]
struct Level {
    array: bool,
    /// The key it is the value of.
    key: Key,
    /// An array: its items so far, whether the current one has begun.
    items: u64,
    open: bool,
    /// An array: its items are the spans of a scope (`spans`); the list cap leaves it out (`free`).
    spans: bool,
    free: bool,
    /// The OTLP `AnyValue` objects it is in, itself too.
    any: u64,
}

/// What one value or key of a JSON text costs in a decoder's tree: serde's `Content` and `serde_json::Value` are 32
/// bytes, and a `Vec` that grows by doubling holds up to twice what it uses.
const NODE: u64 = 64;

/// The cost of an OTLP/JSON body (D272, D275), or why it is refused before its decode: an array directly in an array
/// (serde reads a struct also from an array of its fields, and no OTLP encoder writes one; a span as `[]` was 2
/// bytes, a third of `{}`). Its objects cost what they become (`otlp_object`); its spans are the items of
/// `resourceSpans[].scopeSpans[].spans`, counted before the decode as for protobuf.
pub fn otlp_json(buf: &[u8]) -> Result<Cost, &'static str> {
    scan(buf, None)
}

/// The cost of a JSON body of the API (scores, queries): `per_object` for each object.
pub fn json(buf: &[u8], per_object: u64) -> Cost {
    scan(buf, Some(per_object)).unwrap_or_else(|_| unreachable!("only OTLP refuses"))
}

/// Every value and every key `NODE` bytes, every text its bytes; each of them again for every OTLP `AnyValue` it is
/// in (the serde code of `opentelemetry-proto` read `AnyValue` through a `flatten` field, which copied the whole
/// object, and an `AnyValue` in an `arrayValue` once more; the server's own reader, `otlp_json.rs` (D-ur-2), makes no
/// such copy, so this count is more careful than it needs to be, and stays so: it must be above every reader); each object its price (`per_object`, or in OTLP `otlp_object`, the first item
/// of a list twice: a `Vec` of one item has room for 4); the bytes of
/// the body twice. An `AnyValue` is the object of a `"value"` key, or an item of a `"values"` array (also a
/// `kvlistValue`'s, which only counts more). Meant to be above the decode: `tests/budget_alloc.rs` measures the real
/// decode of every body shape we know, and none is above its count.
///
/// And its longest list (D271): the items of an array, or (not OTLP) the parts of a `"words"` text. In an OTLP body
/// the one array not counted is `resourceSpans[].scopeSpans[].spans` (the spans have their own cap); any other
/// `"spans"` key counts (D273). Levels deeper than 128 are not looked at: the reader of JSON refuses them.
fn scan(buf: &[u8], per_object: Option<u64>) -> Result<Cost, &'static str> {
    const DEPTH: usize = 128;
    let otlp = per_object.is_none();
    let top = Level { array: false, key: Key::Other, items: 0, open: false, spans: false, free: false, any: 0 };
    let mut levels = [top; DEPTH];
    let (mut depth, mut spans, mut items, mut bytes) = (0usize, 0u64, 0u64, 0u64);
    let (mut last, mut value_of) = (Key::Other, Key::Other); // the last text read; the key of the value that comes now
    let mut i = 0;
    while i < buf.len() {
        let b = buf[i];
        let parent = depth.checked_sub(1).filter(|d| *d < DEPTH);
        if !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b']' | b'}') {
            // A value or a key starts here. In an array it is one more item.
            let in_array = parent.is_some_and(|d| levels[d].array);
            if let Some(d) = parent.filter(|_| in_array) {
                let l = &mut levels[d];
                if !l.open {
                    (l.items, l.open) = (l.items + 1, true);
                    spans += u64::from(l.spans);
                    if !l.free {
                        items = items.max(l.items);
                    }
                }
            }
            if otlp && b == b'[' && in_array {
                return Err("an array directly in an array (OTLP/JSON has none)");
            }
            let (outer, list) = parent.map_or((0, Key::Other), |d| (levels[d].any, if in_array { levels[d].key } else { Key::Other }));
            let any = outer + u64::from(otlp && b == b'{' && (matches!(value_of, Key::Value | Key::Escaped) || matches!(list, Key::Values | Key::Escaped)));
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
                    if b == b'{' {
                        // The first item of a list counts twice more: a `Vec` that holds one item has room for 4.
                        let first = in_array && parent.is_some_and(|d| levels[d].items == 1);
                        let price = per_object.unwrap_or_else(|| if in_array { otlp_object(list, true) * if first { 2 } else { 1 } } else { otlp_object(value_of, false) });
                        bytes = bytes.saturating_add(price);
                    }
                    // The spans of a scope: the array at resourceSpans[].scopeSpans[].spans (an escaped key counts
                    // its spans, and leaves them in the list cap).
                    let (mut is_spans, mut free) = (false, false);
                    if otlp && b == b'[' && depth == 5 && !levels[0].array && levels[1].array && !levels[2].array && levels[3].array && !levels[4].array {
                        // Or the log records of a logs request: resourceLogs[].scopeLogs[].logRecords (ANU-97).
                        let keys = [value_of, levels[1].key, levels[3].key];
                        for want in [[Key::Spans, Key::ResourceSpans, Key::ScopeSpans], [Key::LogRecords, Key::ResourceLogs, Key::ScopeLogs]] {
                            free |= keys == want;
                            is_spans |= keys.iter().zip(want).all(|(k, w)| *k == w || *k == Key::Escaped);
                        }
                    }
                    if depth < DEPTH {
                        levels[depth] = Level { array: b == b'[', key: value_of, items: 0, open: false, spans: is_spans, free, any };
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
    Ok(Cost { spans, bytes: bytes.saturating_add(2 * buf.len() as u64), items })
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

        // The same rule on the decoded request: each list twice its items, and its first item twice more.
        fn list<T>(v: &[T]) -> u64 {
            if v.is_empty() { 0 } else { (2 * v.len() as u64 + 2) * size_of::<T>() as u64 }
        }
        fn kvs(v: &[KeyValue]) -> u64 {
            list(v) + v.iter().map(|k| k.value.as_ref().map_or(0, any)).sum::<u64>()
        }
        fn any(a: &AnyValue) -> u64 {
            match &a.value {
                Some(any_value::Value::ArrayValue(arr)) => list(&arr.values) + arr.values.iter().map(any).sum::<u64>(),
                Some(any_value::Value::KvlistValue(l)) => kvs(&l.values),
                _ => 0,
            }
        }
        let mut want = (size_of::<ExportTraceServiceRequest>() + bytes.len()) as u64 + list(&req.resource_spans);
        for rs in &req.resource_spans {
            if let Some(r) = &rs.resource {
                want += kvs(&r.attributes) + list(&r.entity_refs) + r.entity_refs.iter().map(|e| list(&e.id_keys) + list(&e.description_keys)).sum::<u64>();
            }
            want += list(&rs.scope_spans);
            for ss in &rs.scope_spans {
                want += list(&ss.spans);
                for s in &ss.spans {
                    want += kvs(&s.attributes) + list(&s.events) + list(&s.links);
                    want += s.events.iter().map(|e| kvs(&e.attributes)).sum::<u64>();
                    want += s.links.iter().map(|l| kvs(&l.attributes)).sum::<u64>();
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
        assert_eq!(json(b, 100), Cost { spans: 0, bytes: 7 * NODE + 7 + 300 + 2 * b.len() as u64, items: 2 });
        // A number is one node, however long.
        assert_eq!(json(b"12345", 0).bytes, NODE + 10);
        // In OTLP, each AnyValue around a node counts it again: "value" objects and items of "values". An object costs
        // what it becomes (D275): the root and an unknown key the largest struct, an AnyValue nothing (it is in its
        // KeyValue), an attribute a KeyValue twice.
        let otlp = |s: &str| otlp_json(s.as_bytes()).unwrap();
        let flat = r#"{"value": {"x": 0}}"#;
        assert_eq!(otlp(flat).bytes, LARGEST + 2 * NODE + 3 * 2 * NODE + 5 + 2 * 1 + 2 * flat.len() as u64);
        let other = r#"{"other": {"x": 0}}"#;
        assert_eq!(otlp(other).bytes, 2 * LARGEST + 5 * NODE + 5 + 1 + 2 * other.len() as u64);
        assert!(otlp(r#"{"value": {"arrayValue": {"values": [{"x": 0}]}}}"#).bytes > otlp(flat).bytes);
        let attrs = |n: usize| otlp(&format!(r#"{{"attributes": [{}]}}"#, vec!["{}"; n].join(","))).bytes;
        assert_eq!(attrs(2) - attrs(1), NODE + 2 * size_of::<KeyValue>() as u64 + 2 * 3);
        let events = |n: usize| otlp(&format!(r#"{{"events": [{}]}}"#, vec!["{}"; n].join(","))).bytes;
        assert_eq!(events(2) - events(1), NODE + 2 * size_of::<Event>() as u64 + 2 * 3);
        // An escaped key counts as "value" (its text is 5 bytes longer; the body is 5 bytes longer twice), and its
        // object as the largest struct.
        assert_eq!(otlp(r#"{"valu\u0065": {"x": 0}}"#).bytes - 15 - LARGEST, otlp(flat).bytes);
        // An array directly in an array is refused (D275): the array form of a struct. Not in a text, not in the API.
        for refused in [r#"[[]]"#, r#"{"resourceSpans": [[]]}"#, r#"{"resourceSpans": [{"scopeSpans": [{"spans": [[], []]}]}]}"#, r#"{"attributes": [["k", {"intValue": "1"}]]}"#, r#"{"value": {"arrayValue": {"values": [[[]]]}}}"#] {
            assert_eq!(otlp_json(refused.as_bytes()).err(), Some("an array directly in an array (OTLP/JSON has none)"), "{refused}");
        }
        assert!(otlp_json(br#"{"name": "[[x]]", "ids": ["a", "b"], "a": [{"b": []}]}"#).is_ok());
        assert_eq!(json(b"[[1, 2]]", 0).items, 2);
        // The spans of every scope, before the decode; an escaped key counts them too (and leaves them in the list cap).
        let two = r#"{"resourceSpans": [{"scopeSpans": [{"spans": [{}, {}, {}]}, {"spans": [{}]}]}, {"scopeSpans": [{"spans": [{"name": "s"}]}]}]}"#;
        assert_eq!((otlp(two).spans, otlp(two).items), (5, 2));
        let escaped = r#"{"resourceSpans": [{"scopeSpans": [{"spa\u006es": [{}, {}, {}]}]}]}"#;
        assert_eq!((otlp(escaped).spans, otlp(escaped).items), (3, 3));
        assert_eq!(otlp(r#"{"spans": [{}, {}]}"#).spans, 0, "not the spans of a scope");
        // Items of each array; nested ones apart; the words of a `words` text (not OTLP), escapes as gaps.
        let items = |s: &str| json(s.as_bytes(), 0).items;
        assert_eq!(items(r#"[1, "a,b", [2, 3, 4], {"x": [5]}, null]"#), 5);
        assert_eq!(items(r#"{"a": [[1, 2, 3, 4], []]}"#), 4);
        assert_eq!(items(r#"{"key": "spans", "value": [1, 2, 3]}"#), 3);
        assert_eq!(items(r#"{"text": {"words": "a b  c\nd\u3000e"}}"#), 5);
        assert_eq!(items(r#"{"text": {"wor\u0064s": "a b c"}}"#), 3, "an escaped key counts as words");
        assert_eq!(items(r#"{"text": {"phrase": "a b c d e f"}}"#), 0);
        // The spans: only resourceSpans[].scopeSpans[].spans of an OTLP body is not counted (D273).
        let otlp = |s: &str| otlp_json(s.as_bytes()).unwrap().items;
        assert_eq!(otlp(r#"{"resourceSpans": [{"scopeSpans": [{"spans": [1, 2, 3, 4]}]}]}"#), 1);
        assert_eq!(otlp(r#"{"resourceSpans": [{"scopeSpans": [{"spans": [{"attributes": [{"key": "k", "value": {"spans": [1, 2, 3]}}]}]}]}]}"#), 3);
        assert_eq!(otlp(r#"{"spans": [1, 2, 3, 4]}"#), 4);
        assert_eq!(items(r#"{"resourceSpans": [{"scopeSpans": [{"spans": [1, 2, 3, 4]}]}]}"#), 4, "only OTLP skips them");
    }
}
